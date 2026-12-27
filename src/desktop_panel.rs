//! Coordinates the native notification icon and the temporary egui viewports.

use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::time::Duration;

use egui::{Context, IconData, Ui, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateRoundRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromPoint, SetWindowRgn, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::audio_mixer::AudioMixer;
use crate::game_overlay::OverlaySwitches;
use crate::reticle_editor::save_settings;
use crate::screen_control::{QuickScreens, ScreenControl};
use crate::speaker_click::{PopupEvent, SpeakerClick};
use crate::theme;
use crate::tray::{self, Tray, TrayAction};

const ROOT_TITLE: &str = "Centre PC";
const QUICK_MAX_HEIGHT: f32 = 532.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PopupKind {
    Quick,
    Mixer,
}

impl PopupKind {
    fn title(self) -> &'static str {
        match self {
            Self::Quick => "Centre PC · Réglages rapides",
            Self::Mixer => "Centre PC · Mélangeur audio",
        }
    }

    fn size(self) -> egui::Vec2 {
        match self {
            Self::Quick => egui::vec2(460.0, 280.0),
            Self::Mixer => egui::vec2(460.0, 430.0),
        }
    }
}

// Outside presses exclude the intercepted speaker gesture. A single speaker event
// therefore has one transition regardless of when Windows changes focus.
fn speaker_popup(open: Option<PopupKind>) -> Option<PopupKind> {
    (open != Some(PopupKind::Mixer)).then_some(PopupKind::Mixer)
}

#[derive(Deserialize, Serialize)]
#[serde(default)]
struct Preferences {
    windows_speaker: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            windows_speaker: true,
        }
    }
}

pub struct DesktopPanel {
    tray: Result<Tray, String>,
    speaker: Result<SpeakerClick, String>,
    preferences: Preferences,
    storage: Option<PathBuf>,
    storage_error: Option<String>,
    popup: Option<Popup>,
    quick: QuickPanel,
    quitting: bool,
    main_visible: bool,
    startup_pending: bool,
    start_with_windows: bool,
    startup_error: Option<String>,
}

#[derive(Default)]
struct QuickPanel {
    screens_open: bool,
    sections: QuickScreens,
    scroll: f32,
}

struct Popup {
    kind: PopupKind,
    anchor: RECT,
    hwnd: HWND,
    height: f32,
    confirm_quit: bool,
}

enum PopupAction {
    Dismiss,
    OpenMain,
    Quit,
}

pub fn app_icon() -> IconData {
    tray::app_icon()
}

impl DesktopPanel {
    pub fn new(ctx: &Context) -> Self {
        let storage = std::env::var_os("LOCALAPPDATA").map(|base| {
            PathBuf::from(base)
                .join("Centre PC")
                .join("notification.json")
        });
        let preferences: Preferences = storage
            .as_ref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let speaker = SpeakerClick::new(ctx.clone(), preferences.windows_speaker);
        Self {
            tray: Tray::new(ctx.clone()),
            speaker,
            preferences,
            storage,
            storage_error: None,
            popup: None,
            quick: QuickPanel::default(),
            quitting: false,
            main_visible: true,
            startup_pending: std::env::args_os().any(|arg| arg == "--startup"),
            start_with_windows: startup_enabled(),
            startup_error: None,
        }
    }

    pub fn update(&mut self, ctx: &Context) {
        if self.quitting {
            return;
        }
        if self.startup_pending {
            if self.tray.as_ref().is_ok_and(Tray::active)
                && own_window(ROOT_TITLE)
                    .is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd) }.as_bool())
            {
                self.startup_pending = false;
                self.hide_main(ctx);
            } else if self.tray.is_ok() {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        if self.tray.as_ref().is_ok_and(Tray::active)
            && ctx.input(|input| input.viewport().close_requested())
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.dismiss_popup();
            self.hide_main(ctx);
        }

        while let Some(action) = self.tray.as_ref().ok().and_then(Tray::try_action) {
            match action {
                TrayAction::OpenMain => self.open_main(ctx),
                TrayAction::OpenQuick(anchor) => self.open_popup(PopupKind::Quick, anchor),
                TrayAction::OpenMixer(anchor) => self.open_popup(PopupKind::Mixer, anchor),
            }
        }
        while let Some(event) = self.speaker.as_ref().ok().and_then(SpeakerClick::try_event) {
            match event {
                PopupEvent::Speaker(target) if self.preferences.windows_speaker => {
                    match speaker_popup(self.popup.as_ref().map(|popup| popup.kind)) {
                        Some(kind) => self.open_popup(kind, target.rect),
                        None => self.dismiss_popup(),
                    }
                }
                PopupEvent::Outside(hwnd)
                    if self.popup.as_ref().is_some_and(|p| p.hwnd == hwnd) =>
                {
                    self.dismiss_popup();
                }
                _ => {}
            }
        }
    }

    fn hide_main(&mut self, ctx: &Context) {
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        if let Some(hwnd) = own_window(ROOT_TITLE) {
            // Hide before the next paint, which omits the main panel.
            unsafe { ShowWindow(hwnd, SW_HIDE) };
        }
        let was_visible = std::mem::replace(&mut self.main_visible, false);
        self.sync_hidden_repaint();
        if was_visible {
            // Let Windows reclaim inactive pages once; keep normal paging for the overlay.
            let _ = unsafe { EmptyWorkingSet(GetCurrentProcess()) };
        }
    }

    fn open_main(&mut self, ctx: &Context) {
        self.dismiss_popup();
        self.main_visible = true;
        if let Ok(tray) = &self.tray {
            tray.hidden_root(None, false);
        }
        if let Some(hwnd) = own_window(ROOT_TITLE) {
            let mut cursor = POINT::default();
            if unsafe { GetPhysicalCursorPos(&mut cursor) }.is_ok() {
                let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
                    let mut dpi = 96;
                    let mut dpi_y = 96;
                    let _ = unsafe {
                        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y)
                    };
                    let rect = quarter_window(info.rcWork, dpi as f32 / 96.0);
                    unsafe {
                        ShowWindow(hwnd, SW_RESTORE);
                        let _ = SetWindowPos(
                            hwnd,
                            HWND(0),
                            rect.left,
                            rect.top,
                            rect.right - rect.left,
                            rect.bottom - rect.top,
                            SWP_NOZORDER | SWP_SHOWWINDOW,
                        );
                        SetForegroundWindow(hwnd);
                    }
                    return;
                }
            }
        }
        for command in [
            ViewportCommand::Visible(true),
            ViewportCommand::Minimized(false),
            ViewportCommand::Maximized(false),
            ViewportCommand::Focus,
        ] {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, command);
        }
    }

    pub fn main_visible(&self) -> bool {
        self.main_visible
    }

    pub fn quit(&mut self, ctx: &Context) {
        self.quitting = true;
        self.dismiss_popup();
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
        if let Some(root) = own_window(ROOT_TITLE) {
            // Give eframe its normal WM_CLOSE even when the main window is hidden.
            let _ = unsafe { PostMessageW(root, WM_CLOSE, WPARAM(0), LPARAM(0)) };
            let _ = unsafe { PostMessageW(root, WM_PAINT, WPARAM(0), LPARAM(0)) };
        }
        // The tray owns the hidden-window wake timer until App is dropped.
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    fn open_popup(&mut self, kind: PopupKind, anchor: RECT) {
        self.dismiss_popup();
        self.popup = Some(Popup {
            kind,
            anchor,
            hwnd: HWND(0),
            height: 0.0,
            confirm_quit: false,
        });
        if kind == PopupKind::Mixer {
            self.sync_hidden_repaint();
        }
    }

    fn dismiss_popup(&mut self) {
        if let Ok(service) = &self.speaker {
            service.watch_popup(HWND(0));
        }
        if let Some(popup) = self.popup.take() {
            if popup.hwnd.0 != 0 {
                unsafe { ShowWindow(popup.hwnd, SW_HIDE) };
            }
            if popup.kind == PopupKind::Mixer {
                self.sync_hidden_repaint();
            }
        }
    }

    fn sync_hidden_repaint(&self) {
        if !self.main_visible {
            if let Ok(tray) = &self.tray {
                let live_mixer = self
                    .popup
                    .as_ref()
                    .is_some_and(|p| p.kind == PopupKind::Mixer);
                tray.hidden_root(own_window(ROOT_TITLE), live_mixer);
            }
        }
    }

    pub fn show(
        &mut self,
        ctx: &Context,
        audio: &mut AudioMixer,
        screens: &mut ScreenControl,
        overlay: &mut OverlaySwitches,
    ) {
        let Some(popup) = &mut self.popup else { return };
        let id = ViewportId::from_hash_of(popup.kind.title());
        let builder = ViewportBuilder::default()
            .with_title(popup.kind.title())
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top()
            .with_visible(false)
            .with_inner_size(popup.kind.size());
        let enter = popup.hwnd.0 == 0;
        let action = ctx.show_viewport_immediate(id, builder, |ctx, class| {
            let confirm_quit = popup.confirm_quit;
            let render = |ui: &mut Ui| match popup.kind {
                PopupKind::Quick if confirm_quit => {
                    let response = ui.vertical(|ui| {
                        ui.add(egui::Label::new(egui::RichText::new("Quitter Centre PC ?").size(20.0).strong()));
                        ui.label("Les mesures, la superposition en jeu et le mélangeur seront arrêtés jusqu’à la prochaine ouverture.");
                    });
                    (response.response.rect.height(), 0.0)
                }
                PopupKind::Quick => self.quick.show(ui, screens, overlay, enter),
                PopupKind::Mixer => {
                    ui.label(egui::RichText::new("Mélangeur audio").size(20.0).strong());
                    audio.show(ui);
                    (0.0, 0.0)
                }
            };
            if class == ViewportClass::Embedded {
                let mut open = true;
                egui::Window::new(popup.kind.title())
                    .open(&mut open)
                    .show(ctx, render);
                return (!open).then_some(PopupAction::Dismiss);
            }
            if ctx.input(|input| {
                input.viewport().close_requested() || input.key_pressed(egui::Key::Escape)
            }) {
                if popup.confirm_quit && !ctx.input(|input| input.viewport().close_requested()) {
                    popup.confirm_quit = false;
                    return None;
                }
                return Some(PopupAction::Dismiss);
            }
            let (action, footer_height) = if popup.kind == PopupKind::Quick {
                let footer = egui::TopBottomPanel::bottom("quick-actions")
                    .frame(
                        egui::Frame::side_top_panel(&ctx.style())
                            .fill(ctx.style().visuals.window_fill())
                            .inner_margin(egui::Margin::symmetric(20.0, 10.0)),
                    )
                    .show(ctx, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if confirm_quit {
                                if theme::primary_button(ui, "Quitter Centre PC").clicked() {
                                    return Some(PopupAction::Quit);
                                }
                                if ui.button("Annuler").clicked() {
                                    popup.confirm_quit = false;
                                }
                            } else {
                                if theme::primary_button(ui, "Ouvrir Centre PC").clicked() {
                                    return Some(PopupAction::OpenMain);
                                }
                                if ui.button("Quitter").clicked() {
                                    popup.confirm_quit = true;
                                }
                                if ui.button("Fermer").clicked() {
                                    return Some(PopupAction::Dismiss);
                                }
                            }
                            None
                        })
                        .inner
                    });
                (footer.inner, footer.response.rect.height())
            } else {
                (None, 0.0)
            };
            let frame = egui::Frame::central_panel(&ctx.style())
                .fill(ctx.style().visuals.window_fill())
                .inner_margin(egui::Margin::symmetric(20.0, 16.0));
            let padding = frame.inner_margin.sum().y;
            let (controls, displays) = egui::CentralPanel::default()
                .frame(frame)
                .show(ctx, render)
                .inner;
            let mut size = popup.kind.size();
            if popup.kind == PopupKind::Quick {
                size.y = quick_panel_height(controls + padding, displays, footer_height);
            }
            if enter || popup.height != size.y {
                let hwnd = if enter {
                    own_window(popup.kind.title())
                } else {
                    Some(popup.hwnd)
                };
                if let Some(hwnd) = hwnd
                    .filter(|hwnd| place_popup(*hwnd, popup.anchor, size, ctx.zoom_factor(), enter))
                {
                    popup.hwnd = hwnd;
                    popup.height = size.y;
                    if enter {
                        if let Ok(service) = &self.speaker {
                            service.watch_popup(hwnd);
                        }
                    }
                }
            }
            ctx.request_repaint_after(Duration::from_millis(350));
            action
        });
        match action {
            Some(PopupAction::Dismiss) => self.dismiss_popup(),
            Some(PopupAction::OpenMain) => self.open_main(ctx),
            Some(PopupAction::Quit) => self.quit(ctx),
            None => {}
        }
    }

    pub fn show_settings(&mut self, ui: &mut Ui) {
        theme::compact_card(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut enabled = self.start_with_windows;
            if theme::toggle(ui, &mut enabled, "Démarrer avec Windows").changed() {
                match set_startup(enabled) {
                    Ok(()) => {
                        self.start_with_windows = enabled;
                        self.startup_error = None;
                    }
                    Err(error) => self.startup_error = Some(error.to_string()),
                }
            }
            ui.weak("Centre PC se lance en arrière-plan quand tu ouvres ta session.");
            if let Some(error) = &self.startup_error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        });
        theme::compact_card(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if theme::toggle(
                ui,
                &mut self.preferences.windows_speaker,
                "Ouvrir le mélangeur avec l’icône de volume",
            )
            .changed()
            {
                if let Ok(service) = &self.speaker {
                    service.enable_interception(self.preferences.windows_speaker);
                }
                self.storage_error = self
                    .storage
                    .as_ref()
                    .and_then(|path| save_settings(path, &self.preferences).err())
                    .map(|error| error.to_string());
            }
            ui.weak("Utilise l’icône de volume près de l’horloge pour ouvrir le mélangeur de Centre PC.");
            if let Err(error) = &self.tray {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if self.preferences.windows_speaker {
                match &self.speaker {
                    Ok(service) if service.detected() => {
                        ui.weak("Icône de volume détectée");
                    }
                    Ok(_) => {
                        ui.weak("Windows n’expose pas de bouton de volume séparé pour le moment.");
                        ui.ctx().request_repaint_after(Duration::from_secs(1));
                    }
                    Err(error) => {
                        ui.colored_label(ui.visuals().error_fg_color, error);
                    }
                }
            }
            if let Some(error) = &self.storage_error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            ui.weak("Win + A ouvre les paramètres rapides Windows.");
        });
        theme::compact_card(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong("Apparence");
            ui.weak("Centre PC suit le thème de Windows.");
        });
        theme::compact_card(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.strong("À propos de Centre PC");
            ui.weak(concat!("Version ", env!("CARGO_PKG_VERSION")));
        });
    }
}

const STARTUP_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const STARTUP_NAME: &str = "Centre PC";

fn startup_registry() -> std::process::Command {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut command =
        std::process::Command::new(PathBuf::from(system_root).join("System32").join("reg.exe"));
    command.creation_flags(0x0800_0000);
    command
}

fn startup_enabled() -> bool {
    startup_registry()
        .args(["query", STARTUP_KEY, "/v", STARTUP_NAME])
        .output()
        .is_ok_and(|output| output.status.success())
}

fn set_startup(enabled: bool) -> std::io::Result<()> {
    let mut registry = startup_registry();
    if enabled {
        let mut command = std::ffi::OsString::from("\"");
        command.push(std::env::current_exe()?.as_os_str());
        command.push("\" --startup");
        registry
            .args(["add", STARTUP_KEY, "/v", STARTUP_NAME, "/t", "REG_SZ", "/d"])
            .arg(command)
            .arg("/f");
    } else {
        registry.args(["delete", STARTUP_KEY, "/v", STARTUP_NAME, "/f"]);
    }
    if registry.output()?.status.success() || (!enabled && !startup_enabled()) {
        Ok(())
    } else {
        Err(std::io::Error::other(
            "Impossible de modifier le démarrage Windows.",
        ))
    }
}

impl QuickPanel {
    fn show(
        &mut self,
        ui: &mut Ui,
        screens: &mut ScreenControl,
        overlay: &mut OverlaySwitches,
        reopening: bool,
    ) -> (f32, f32) {
        let controls = ui
            .vertical(|ui| {
                ui.label(egui::RichText::new("Réglages rapides").size(20.0).strong());
                theme::compact_card(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    theme::toggle(ui, &mut overlay.overlay, "Superposition en jeu");
                    ui.separator();
                    theme::toggle(ui, &mut overlay.performance, "Performances");
                    ui.separator();
                    theme::toggle(ui, &mut overlay.reticle, "Réticule");
                });
                let label = if self.screens_open {
                    "- Écrans"
                } else {
                    "+ Écrans"
                };
                if ui.selectable_label(self.screens_open, label).clicked() {
                    self.screens_open = !self.screens_open;
                }
            })
            .response
            .rect
            .height();
        if !self.screens_open {
            return (controls, 0.0);
        }

        let mut scroll = egui::ScrollArea::vertical().id_source("quick-screens");
        if reopening {
            scroll = scroll.vertical_scroll_offset(self.scroll);
        }
        let area = scroll.show(ui, |ui| {
            theme::compact_card(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                screens.show_quick(ui, &mut self.sections);
            });
        });
        self.scroll = area.state.offset.y;
        (controls, area.content_size.y + ui.spacing().item_spacing.y)
    }
}

fn own_window(title: &str) -> Option<HWND> {
    struct Search<'a> {
        title: &'a [u16],
        window: Option<HWND>,
    }
    unsafe extern "system" fn find(hwnd: HWND, data: LPARAM) -> BOOL {
        let search = &mut *(data.0 as *mut Search<'_>);
        let mut title = [0; 128];
        let count = GetWindowTextW(hwnd, &mut title) as usize;
        if title.get(..count) == Some(search.title) {
            search.window = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    let title: Vec<_> = title.encode_utf16().collect();
    let mut search = Search {
        title: &title,
        window: None,
    };
    unsafe {
        EnumThreadWindows(
            GetCurrentThreadId(),
            Some(find),
            LPARAM(&mut search as *mut _ as isize),
        )
    };
    search.window
}

fn quick_panel_height(controls: f32, displays: f32, footer: f32) -> f32 {
    (controls + displays + footer).ceil().min(QUICK_MAX_HEIGHT)
}

fn quarter_window(area: RECT, scale: f32) -> RECT {
    let available_width = area.right - area.left;
    let available_height = area.bottom - area.top;
    let width = (available_width / 2)
        .max((760.0 * scale).ceil() as i32)
        .min(available_width);
    let height = (available_height / 2)
        .max((560.0 * scale).ceil() as i32)
        .min(available_height);
    let left = area.left + (area.right - area.left - width) / 2;
    let top = area.top + (area.bottom - area.top - height) / 2;
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

fn place_popup(hwnd: HWND, anchor: RECT, size: egui::Vec2, zoom: f32, enter: bool) -> bool {
    let point = POINT {
        x: anchor.left + (anchor.right - anchor.left) / 2,
        y: anchor.top + (anchor.bottom - anchor.top) / 2,
    };
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return false;
    }
    let (mut x_dpi, mut y_dpi) = (96, 96);
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x_dpi, &mut y_dpi) };
    let rect = popup_rect(info.rcWork, anchor, size, zoom * x_dpi as f32 / 96.0);
    unsafe {
        let mut flags = SWP_NOACTIVATE;
        if enter {
            // egui 0.24 cannot request a Windows tool window through ViewportBuilder.
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            let style = (style & !WS_EX_APPWINDOW.0) | WS_EX_TOOLWINDOW.0;
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style as isize);
            flags |= SWP_FRAMECHANGED | SWP_SHOWWINDOW;
        }
        if SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            flags,
        )
        .is_err()
        {
            return false;
        }
        let diameter = (16.0 * zoom * x_dpi as f32 / 96.0).round() as i32;
        let region = CreateRoundRectRgn(
            0,
            0,
            rect.right - rect.left,
            rect.bottom - rect.top,
            diameter,
            diameter,
        );
        if region.0 != 0 && SetWindowRgn(hwnd, region, true) == 0 {
            let _ = DeleteObject(region);
        }
        if enter {
            SetForegroundWindow(hwnd);
        }
    }
    true
}

fn popup_rect(area: RECT, anchor: RECT, size: egui::Vec2, scale: f32) -> RECT {
    let width = ((size.x * scale).round() as i32).clamp(1, (area.right - area.left).max(1));
    let height = ((size.y * scale).round() as i32).clamp(1, (area.bottom - area.top).max(1));
    let center = anchor.left + (anchor.right - anchor.left) / 2;
    let left = (center - width / 2).clamp(area.left, (area.right - width).max(area.left));
    let top = (anchor.top - height - (6.0 * scale).round() as i32)
        .clamp(area.top, (area.bottom - height).max(area.top));
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_window_is_centered_in_a_quarter_of_the_monitor() {
        let area = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1040,
        };
        assert_eq!(
            quarter_window(area, 1.0),
            RECT {
                left: -1440,
                top: 240,
                right: -480,
                bottom: 800
            }
        );
    }

    #[test]
    fn quick_panel_fits_collapsed_controls_and_limits_expanded_content() {
        assert_eq!(quick_panel_height(128.0, 0.0, 26.0), 154.0);
        assert_eq!(quick_panel_height(128.0, 73.0, 26.0), 227.0);
        assert_eq!(quick_panel_height(128.0, 620.0, 26.0), 532.0);
    }

    #[test]
    fn a_speaker_click_toggles_the_same_popup() {
        assert_eq!(
            speaker_popup(Some(PopupKind::Quick)),
            Some(PopupKind::Mixer)
        );
        assert_eq!(speaker_popup(Some(PopupKind::Mixer)), None);
        assert_eq!(speaker_popup(None), Some(PopupKind::Mixer));
    }

    #[test]
    fn mixer_is_anchored_above_the_speaker_on_a_scaled_secondary_monitor() {
        let area = RECT {
            left: -1600,
            top: -40,
            right: 0,
            bottom: 900,
        };
        let anchor = RECT {
            left: -120,
            top: 908,
            right: -80,
            bottom: 944,
        };
        let rect = popup_rect(area, anchor, PopupKind::Mixer.size(), 1.5);
        assert_eq!(
            rect,
            RECT {
                left: -690,
                top: 254,
                right: 0,
                bottom: 899
            }
        );
    }
}
