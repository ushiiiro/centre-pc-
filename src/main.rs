#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
use desktop_app::audio_mixer::AudioMixer;
#[cfg(windows)]
use desktop_app::desktop_panel::{app_icon, DesktopPanel};
#[cfg(windows)]
use desktop_app::game_overlay::{GameOverlay, OverlaySwitches, Telemetry};
use desktop_app::reticle_editor::ReticleEditor;
#[cfg(windows)]
use desktop_app::screen_control::ScreenControl;
use desktop_app::theme;
use eframe::{run_native, App, Frame, NativeOptions, Result};
use egui::{
    pos2, vec2, Align2, CentralPanel, Frame as PanelFrame, Margin, Rect, Sense, SidePanel, Stroke,
    Ui, WidgetInfo, WidgetType,
};
use std::sync::Arc;
use std::time::Duration;

mod metrics;
mod performance_chart;
#[cfg(windows)]
mod update;
use metrics::{MemoryUsage, Metrics, MetricsHistory};
use performance_chart::PerformanceChart;

struct MyApp {
    #[cfg(windows)]
    update_check: Option<std::sync::mpsc::Receiver<std::path::PathBuf>>,
    #[cfg(windows)]
    update_setup: Arc<std::sync::Mutex<Option<std::path::PathBuf>>>,
    current_tab: &'static str,
    #[cfg(windows)]
    settings: OverlaySwitches,
    metrics: Arc<tokio::sync::RwLock<MetricsHistory>>,
    last_metrics: Metrics,
    chart: PerformanceChart,
    reticle_editor: ReticleEditor,
    #[cfg(windows)]
    game_overlay: GameOverlay,
    #[cfg(windows)]
    screen_control: ScreenControl,
    #[cfg(windows)]
    audio_mixer: AudioMixer,
    #[cfg(windows)]
    desktop_panel: DesktopPanel,
}

fn percentage<T: std::fmt::Display>(level: Option<T>) -> String {
    level.map_or_else(
        || "Indisponible".to_string(),
        |level| format!("{level:.0} %"),
    )
}

fn memory_usage(level: Option<MemoryUsage>) -> String {
    level.map_or_else(
        || "Indisponible".to_string(),
        |usage| {
            const BYTES_PER_GIB: f64 = 1_073_741_824.0;
            format!(
                "{:.1} / {:.1} Gio",
                usage.used_bytes as f64 / BYTES_PER_GIB,
                usage.total_bytes as f64 / BYTES_PER_GIB
            )
        },
    )
}

fn show_navigation(ui: &mut Ui, current_tab: &mut &'static str) {
    const PAGES: [(&str, &[&[(f32, f32)]]); 7] = [
        (
            "Accueil",
            &[&[
                (2., 9.),
                (10., 2.),
                (18., 9.),
                (16., 9.),
                (16., 17.),
                (12., 17.),
                (12., 12.),
                (8., 12.),
                (8., 17.),
                (4., 17.),
                (4., 9.),
                (2., 9.),
            ]],
        ),
        (
            "Audio",
            &[
                &[
                    (2., 8.),
                    (5., 8.),
                    (10., 4.),
                    (10., 16.),
                    (5., 12.),
                    (2., 12.),
                    (2., 8.),
                ],
                &[(13., 7.), (15., 9.), (15., 11.), (13., 13.)],
                &[(15., 4.), (18., 7.), (19., 10.), (18., 13.), (15., 16.)],
            ],
        ),
        (
            "Overlay",
            &[
                &[(2., 4.), (18., 4.), (18., 16.), (2., 16.), (2., 4.)],
                &[(5., 7.), (11., 7.), (11., 11.), (5., 11.), (5., 7.)],
            ],
        ),
        (
            "Réticule",
            &[
                &[(10., 2.), (10., 7.)],
                &[(10., 13.), (10., 18.)],
                &[(2., 10.), (7., 10.)],
                &[(13., 10.), (18., 10.)],
                &[
                    (7.5, 7.5),
                    (12.5, 7.5),
                    (12.5, 12.5),
                    (7.5, 12.5),
                    (7.5, 7.5),
                ],
            ],
        ),
        (
            "Écrans",
            &[
                &[(2., 3.), (18., 3.), (18., 14.), (2., 14.), (2., 3.)],
                &[(10., 14.), (10., 18.)],
                &[(6., 18.), (14., 18.)],
            ],
        ),
        (
            "Profils",
            &[
                &[(4., 3.), (16., 3.), (16., 17.), (4., 17.), (4., 3.)],
                &[(7., 7.), (13., 7.)],
                &[(7., 10.), (13., 10.)],
                &[(7., 13.), (11., 13.)],
            ],
        ),
        (
            "Réglages",
            &[
                &[(2., 6.), (8., 6.)],
                &[(12., 6.), (18., 6.)],
                &[(2., 14.), (6., 14.)],
                &[(10., 14.), (18., 14.)],
                &[(8., 4.), (12., 4.), (12., 8.), (8., 8.), (8., 4.)],
                &[(6., 12.), (10., 12.), (10., 16.), (6., 16.), (6., 12.)],
            ],
        ),
    ];
    ui.spacing_mut().item_spacing.y = 4.0;
    for (label, paths) in PAGES {
        let selected = *current_tab == label;
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
        response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, selected, label));
        if response.clicked() {
            *current_tab = label;
        }

        let painter = ui.painter();
        let accent = ui.visuals().hyperlink_color;
        let text = ui.visuals().text_color();
        if selected || response.hovered() {
            painter.rect_filled(rect, 5.0, ui.visuals().selection.bg_fill);
        }
        if selected {
            let marker =
                Rect::from_center_size(pos2(rect.left() + 1.5, rect.center().y), vec2(3.0, 18.0));
            painter.rect_filled(marker, 1.5, accent);
        }
        if response.has_focus() {
            painter.rect_stroke(rect.shrink(1.0), 5.0, Stroke::new(2.0_f32, accent));
        }
        let icon = pos2(rect.left() + 14.0, rect.center().y - 10.0);
        for path in paths {
            painter.add(egui::Shape::line(
                path.iter().map(|&(x, y)| icon + vec2(x, y)).collect(),
                Stroke::new(1.5_f32, text),
            ));
        }
        let font = if selected {
            theme::semibold_font(14.0)
        } else {
            egui::FontId::proportional(14.0)
        };
        painter.text(
            pos2(rect.left() + 46.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font,
            text,
        );
    }
    ui.add_space(12.0);
    ui.label(
        egui::RichText::new(concat!("Version ", env!("CARGO_PKG_VERSION")))
            .color(theme::secondary(ui)),
    );
}

fn show_meter(ui: &mut Ui, label: &str, value: String, fraction: Option<f32>, primary: bool) {
    ui.horizontal(|ui| {
        ui.label(theme::section_title(label));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(value)
        });
    });
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 7.0), Sense::hover());
    ui.painter().rect_filled(bar, 3.5, theme::track(ui));
    if let Some(fraction) = fraction.filter(|fraction| *fraction > 0.0) {
        let fill = Rect::from_min_size(
            bar.min,
            vec2(bar.width() * fraction.clamp(0.0, 1.0), bar.height()),
        );
        let color = if primary {
            ui.visuals().hyperlink_color
        } else {
            theme::muted_fill(ui)
        };
        ui.painter().rect_filled(fill, 3.5, color);
    }
}

fn show_live_metrics(ui: &mut Ui, metrics: &Metrics) {
    fn memory_fraction(usage: Option<MemoryUsage>) -> Option<f32> {
        let usage = usage?;
        (usage.total_bytes != 0)
            .then(|| (usage.used_bytes as f64 / usage.total_bytes as f64) as f32)
    }

    theme::card(ui.style()).show(ui, |ui| {
        ui.columns(2, |columns| {
            let cpu = metrics.cpu_usage;
            let gpu = metrics.gpu_usage;
            show_meter(
                &mut columns[0],
                "Processeur",
                percentage(cpu),
                cpu.map(|value| value / 100.0),
                true,
            );
            show_meter(
                &mut columns[1],
                "Carte graphique",
                percentage(gpu),
                gpu.map(|value| value as f32 / 100.0),
                false,
            );
            columns[0].add_space(6.0);
            columns[1].add_space(6.0);
            show_meter(
                &mut columns[0],
                "Mémoire vive",
                memory_usage(metrics.ram),
                memory_fraction(metrics.ram),
                false,
            );
            show_meter(
                &mut columns[1],
                "Mémoire graphique",
                memory_usage(metrics.vram),
                memory_fraction(metrics.vram),
                false,
            );
        });
    });
}

fn show_temperatures(ui: &mut egui::Ui, metrics: &Metrics) {
    fn temperature(value: Option<f32>) -> String {
        value.map_or_else(|| "Indisponible".into(), |value| format!("{value:.1} °C"))
    }

    ui.label(theme::section_title("Températures"));
    egui::Grid::new("temperatures-cpu-gpu")
        .striped(true)
        .show(ui, |ui| {
            for column in ["Sonde", "Actuelle", "Minimum", "Maximum"] {
                ui.strong(column);
            }
            ui.end_row();
            for (sensor, values) in [
                (
                    "CPU",
                    [
                        metrics.cpu_temperature,
                        metrics.cpu_temperature_min,
                        metrics.cpu_temperature_max,
                    ],
                ),
                (
                    "GPU",
                    [
                        metrics.gpu_temperature,
                        metrics.gpu_temperature_min,
                        metrics.gpu_temperature_max,
                    ]
                    .map(|value| value.map(|degrees| degrees as f32)),
                ),
            ] {
                ui.label(sensor);
                for value in values {
                    ui.label(temperature(value));
                }
                ui.end_row();
            }
        });
    ui.small("Minimum et maximum depuis l’ouverture de Centre PC.");
}

impl App for MyApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut Frame) {
        theme::apply(
            ctx,
            frame.info().system_theme.unwrap_or(eframe::Theme::Dark) == eframe::Theme::Dark,
        );
        #[cfg(windows)]
        if let Some(setup) = self
            .update_check
            .as_ref()
            .and_then(|check| check.try_recv().ok())
        {
            self.update_check = None;
            *self.update_setup.lock().unwrap() = Some(setup);
            self.desktop_panel.quit(ctx);
            return;
        }
        #[cfg(windows)]
        self.desktop_panel.update(ctx);

        if let Some(latest) = self
            .metrics
            .try_read()
            .ok()
            .and_then(|history| history.back().map(|(_, metrics)| *metrics))
        {
            self.last_metrics = latest;
        }

        #[cfg(windows)]
        let telemetry = Telemetry {
            cpu: self.last_metrics.cpu_usage,
            gpu: self.last_metrics.gpu_usage,
            cpu_temperature: self.last_metrics.cpu_temperature,
            gpu_temperature: self.last_metrics.gpu_temperature,
            ram: self
                .last_metrics
                .ram
                .map(|usage| (usage.used_bytes, usage.total_bytes)),
            vram: self
                .last_metrics
                .vram
                .map(|usage| (usage.used_bytes, usage.total_bytes)),
        };

        #[cfg(windows)]
        let show_main = self.desktop_panel.main_visible();
        #[cfg(not(windows))]
        let show_main = true;

        if show_main {
            SidePanel::left("side_panel")
                .resizable(false)
                .exact_width(200.0)
                .show_separator_line(false)
                .frame(
                    PanelFrame::side_top_panel(&ctx.style()).inner_margin(Margin {
                        left: 12.0,
                        right: 8.0,
                        top: 24.0,
                        bottom: 12.0,
                    }),
                )
                .show(ctx, |ui| show_navigation(ui, &mut self.current_tab));

            CentralPanel::default()
                .frame(
                    PanelFrame::central_panel(&ctx.style()).inner_margin(Margin {
                        left: 20.0,
                        right: 28.0,
                        top: 24.0,
                        bottom: 24.0,
                    }),
                )
                .show(ctx, |ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    if self.current_tab != "Accueil" {
                        ui.heading(self.current_tab);
                    }
                    match self.current_tab {
                        "Accueil" => {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                show_live_metrics(ui, &self.last_metrics);
                                theme::card(ui.style()).show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(theme::section_title("Les 60 dernières secondes"));
                                    #[cfg(windows)]
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "Images par seconde en jeu · {}",
                                            self.game_overlay.fps().map_or_else(
                                                || "Indisponible".to_string(),
                                                |fps| format!("{fps:.0}")
                                            )
                                        ))
                                        .color(theme::secondary(ui)),
                                    );
                                    if let Ok(history) = self.metrics.try_read() {
                                        self.chart.show(ui, &history);
                                    }
                                });
                                theme::card(ui.style()).show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    show_temperatures(ui, &self.last_metrics);
                                });
                            });
                            ctx.request_repaint_after(Duration::from_millis(750));
                        }
                        "Audio" => {
                            #[cfg(windows)]
                            self.audio_mixer.show(ui);
                        }
                        "Overlay" => {
                            #[cfg(windows)]
                            {
                                theme::compact_card(ui.style()).show(ui, |ui| {
                                    theme::toggle(
                                        ui,
                                        &mut self.settings.overlay,
                                        "Superposition en jeu",
                                    );
                                    ui.separator();
                                    theme::toggle(
                                        ui,
                                        &mut self.settings.performance,
                                        "Afficher les performances",
                                    );
                                });
                                self.game_overlay.show(ui, &telemetry);
                            }
                        }
                        "Réticule" => {
                            #[cfg(windows)]
                            theme::compact_card(ui.style()).show(ui, |ui| {
                                theme::toggle(
                                    ui,
                                    &mut self.settings.reticle,
                                    "Afficher le réticule",
                                );
                                ui.label(
                                    egui::RichText::new(
                                        "La fenêtre du jeu se choisit sur la page Overlay.",
                                    )
                                    .color(theme::secondary(ui)),
                                );
                            });
                            self.reticle_editor.show(ui);
                        }
                        "Écrans" => {
                            #[cfg(windows)]
                            self.screen_control.show_screens(ui);
                        }
                        "Profils" => {
                            #[cfg(windows)]
                            self.screen_control.show_profiles(ui);
                        }
                        "Réglages" => {
                            #[cfg(windows)]
                            egui::ScrollArea::vertical()
                                .show(ui, |ui| self.desktop_panel.show_settings(ui));
                        }
                        _ => {}
                    }
                });
        }
        #[cfg(windows)]
        {
            self.desktop_panel.show(
                ctx,
                &mut self.audio_mixer,
                &mut self.screen_control,
                &mut self.settings,
            );
            let (hud, reticle) = self.settings.active_layers();
            self.game_overlay.update(
                ctx,
                hud,
                reticle,
                self.reticle_editor.settings(),
                &telemetry,
                show_main,
            );
        }
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        // Placeholder for saving state
    }
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let native_options = NativeOptions {
        follow_system_theme: true,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([940.0, 720.0])
            .with_min_inner_size([760.0, 560.0]),
        ..NativeOptions::default()
    };
    #[cfg(windows)]
    let native_options = NativeOptions {
        viewport: native_options.viewport.with_icon(app_icon()),
        ..native_options
    };

    // Create shared metrics state
    let metrics = Arc::new(tokio::sync::RwLock::new(MetricsHistory::default()));

    // Start the metrics updater task
    let metrics_clone = metrics.clone();
    tokio::spawn(async move {
        metrics::start_metrics_updater(metrics_clone).await;
    });

    #[cfg(windows)]
    let update_setup = Arc::new(std::sync::Mutex::new(None));
    #[cfg(windows)]
    let app_setup = Arc::clone(&update_setup);
    let result = run_native(
        "Centre PC",
        native_options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(
                &cc.egui_ctx,
                cc.integration_info
                    .system_theme
                    .unwrap_or(eframe::Theme::Dark)
                    == eframe::Theme::Dark,
            );
            Box::new(MyApp {
                #[cfg(windows)]
                update_check: (!cfg!(debug_assertions)
                    && !std::env::args_os().any(|arg| arg == "--after-update"))
                .then(|| update::start(cc.egui_ctx.clone())),
                #[cfg(windows)]
                update_setup: app_setup,
                current_tab: "Accueil",
                #[cfg(windows)]
                settings: OverlaySwitches::default(),
                metrics: metrics.clone(),
                last_metrics: Metrics::default(),
                chart: PerformanceChart::default(),
                reticle_editor: ReticleEditor::default(),
                #[cfg(windows)]
                game_overlay: GameOverlay::default(),
                #[cfg(windows)]
                screen_control: ScreenControl::new(cc.egui_ctx.clone()),
                #[cfg(windows)]
                audio_mixer: AudioMixer::default(),
                #[cfg(windows)]
                desktop_panel: DesktopPanel::new(&cc.egui_ctx),
            })
        }),
    );
    #[cfg(windows)]
    if let Some(setup) = update_setup.lock().unwrap().take() {
        update::install(&setup);
    }
    result
}
