use egui::{
    pos2, vec2, Align2, Button, Color32, Context, FontDefinitions, FontFamily, FontId, Frame,
    Margin, Rect, Response, RichText, Sense, Stroke, Style, TextStyle, Ui, Visuals, WidgetInfo,
    WidgetType,
};
use std::sync::Arc;

const SEMIBOLD: &str = "Segoe UI Semibold";

const fn rgb(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

fn colors(dark: bool, light: u32, night: u32) -> Color32 {
    rgb(if dark { night } else { light })
}

pub fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let mut semibold = fonts.families[&FontFamily::Proportional].clone();
    if let Some(root) = std::env::var_os("SystemRoot") {
        let directory = std::path::PathBuf::from(root).join("Fonts");
        for (name, file, family) in [
            (
                "Segoe UI",
                "segoeui.ttf",
                fonts.families.get_mut(&FontFamily::Proportional).unwrap(),
            ),
            (SEMIBOLD, "seguisb.ttf", &mut semibold),
        ] {
            if let Ok(bytes) = std::fs::read(directory.join(file)) {
                fonts
                    .font_data
                    .insert(name.into(), egui::FontData::from_owned(bytes));
                family.insert(0, name.into());
            }
        }
    }
    fonts
        .families
        .insert(FontFamily::Name(Arc::from(SEMIBOLD)), semibold);
    ctx.set_fonts(fonts);

    let mut style = (*ctx.style()).clone();
    style
        .text_styles
        .insert(TextStyle::Heading, semibold_font(28.0));
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(14.0));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(14.0));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(14.0));
    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.interact_size.y = 36.0;
    style.spacing.window_margin = Margin::same(24.0);
    ctx.set_style(style);
}

pub fn apply(ctx: &Context, dark: bool) {
    let canvas = colors(dark, 0xf3f3f3, 0x202020);
    if ctx.style().visuals.panel_fill == canvas {
        return;
    }
    let surface = colors(dark, 0xfbfbfb, 0x2b2b2b);
    let border = colors(dark, 0xe2e2e2, 0x3a3a3a);
    let control = colors(dark, 0xffffff, 0x383838);
    let control_border = colors(dark, 0x8a8a8a, 0x9a9a9a);
    let menu = colors(dark, 0xe7e7e7, 0x333333);
    let text = colors(dark, 0x1b1b1b, 0xffffff);
    let secondary = colors(dark, 0x5d5d5d, 0xcccccc);
    let accent = colors(dark, 0x005fb8, 0x60cdff);

    let mut visuals = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    visuals.panel_fill = canvas;
    visuals.window_fill = surface;
    visuals.window_stroke = Stroke::new(1.0_f32, border);
    visuals.window_rounding = 8.0.into();
    visuals.menu_rounding = 4.0.into();
    visuals.window_shadow = egui::epaint::Shadow::NONE;
    visuals.popup_shadow = egui::epaint::Shadow::NONE;
    visuals.faint_bg_color = menu;
    visuals.extreme_bg_color = control;
    visuals.hyperlink_color = accent;
    visuals.warn_fg_color = colors(dark, 0x8a5100, 0xffc83d);
    visuals.selection.bg_fill = menu;
    visuals.selection.stroke = Stroke::new(1.0_f32, accent);
    visuals.text_cursor.color = accent;
    visuals.slider_trailing_fill = true;

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = surface;
    widgets.noninteractive.weak_bg_fill = surface;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border);
    widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, secondary);
    widgets.noninteractive.rounding = 8.0.into();
    for (widget, fill, outline) in [
        (&mut widgets.inactive, control, control_border),
        (&mut widgets.hovered, menu, control_border),
        (&mut widgets.active, menu, accent),
        (&mut widgets.open, menu, accent),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0_f32, outline);
        widget.fg_stroke = Stroke::new(1.0_f32, text);
        widget.rounding = 4.0.into();
        widget.expansion = 0.0;
    }
    visuals.override_text_color = Some(text);
    ctx.set_visuals(visuals);
}

pub fn semibold_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(Arc::from(SEMIBOLD)))
}

pub fn section_title(text: &str) -> RichText {
    RichText::new(text).font(semibold_font(14.0))
}

pub fn secondary(ui: &Ui) -> Color32 {
    colors(ui.visuals().dark_mode, 0x5d5d5d, 0xcccccc)
}

pub fn track(ui: &Ui) -> Color32 {
    colors(ui.visuals().dark_mode, 0xdcdcdc, 0x454545)
}

pub fn muted_fill(ui: &Ui) -> Color32 {
    colors(ui.visuals().dark_mode, 0x767676, 0xa6a6a6)
}

pub fn card(style: &Style) -> Frame {
    Frame::window(style).inner_margin(Margin::symmetric(24.0, 16.0))
}

pub fn compact_card(style: &Style) -> Frame {
    card(style).inner_margin(Margin::symmetric(20.0, 10.0))
}

pub fn primary_button(ui: &mut Ui, label: &str) -> Response {
    let bg = ui.visuals().hyperlink_color;
    let fg = colors(ui.visuals().dark_mode, 0xffffff, 0x003350);
    let response = ui.add(
        Button::new(section_title(label).color(fg))
            .fill(bg)
            .stroke(Stroke::NONE)
            .min_size(vec2(0.0, 40.0)),
    );
    if response.has_focus() {
        ui.painter()
            .rect_stroke(response.rect.expand(3.0), 5.0, Stroke::new(1.0_f32, bg));
    }
    response
}

pub fn toggle(ui: &mut Ui, enabled: &mut bool, label: &str) -> Response {
    let width = if label.is_empty() {
        44.0
    } else {
        ui.available_width()
    };
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, 44.0), Sense::click());
    if response.clicked() {
        *enabled = !*enabled;
        response.mark_changed();
    }
    response.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, *enabled, label));

    let accent = ui.visuals().hyperlink_color;
    let outline = ui.visuals().widgets.inactive.bg_stroke;
    let switch =
        Rect::from_center_size(pos2(rect.right() - 22.0, rect.center().y), vec2(44.0, 24.0));
    let (background, knob, x) = if *enabled {
        (
            accent,
            colors(ui.visuals().dark_mode, 0xffffff, 0x003350),
            switch.right() - 12.0,
        )
    } else {
        (Color32::TRANSPARENT, muted_fill(ui), switch.left() + 12.0)
    };
    let painter = ui.painter();
    painter.rect(
        switch,
        12.0,
        background,
        if *enabled { Stroke::NONE } else { outline },
    );
    painter.circle_filled(pos2(x, switch.center().y), 7.0, knob);
    if !label.is_empty() {
        let text_rect = Rect::from_min_max(rect.min, pos2(switch.left() - 8.0, rect.bottom()));
        painter.with_clip_rect(text_rect).text(
            text_rect.left_center(),
            Align2::LEFT_CENTER,
            label,
            semibold_font(14.0),
            ui.visuals().text_color(),
        );
    }
    if response.has_focus() {
        painter.rect_stroke(rect.shrink(1.0), 5.0, Stroke::new(2.0_f32, accent));
    }
    response
}
