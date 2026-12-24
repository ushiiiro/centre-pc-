use egui::{Color32, Context, Stroke, Visuals};

pub(crate) const SURFACE: Color32 = Color32::from_rgb(18, 27, 40);
pub(crate) const RAISED: Color32 = Color32::from_rgb(23, 35, 51);
pub(crate) const BORDER: Color32 = Color32::from_rgb(71, 94, 122);
pub(crate) const CANVAS: Color32 = Color32::from_rgb(13, 21, 33);
pub(crate) const GRID: Color32 = Color32::from_rgb(40, 56, 76);

pub fn apply(ctx: &Context) {
    let text = Color32::from_rgb(239, 246, 255);
    let control = Color32::from_rgb(38, 57, 79);
    let hover = Color32::from_rgb(49, 79, 108);
    let selected = Color32::from_rgb(43, 74, 105);
    let border = Stroke::new(1.0_f32, BORDER);
    let mut visuals = Visuals::dark();
    visuals.panel_fill = SURFACE;
    visuals.window_fill = RAISED;
    visuals.window_stroke = border;
    visuals.window_rounding = 10.0.into();
    visuals.menu_rounding = 8.0.into();
    visuals.faint_bg_color = RAISED;
    visuals.extreme_bg_color = CANVAS;
    visuals.code_bg_color = control;
    visuals.hyperlink_color = Color32::from_rgb(158, 205, 255);
    visuals.selection.bg_fill = selected;
    visuals.selection.stroke = Stroke::new(1.0_f32, text);
    visuals.text_cursor.color = text;

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.bg_fill = RAISED;
    widgets.noninteractive.weak_bg_fill = RAISED;
    widgets.noninteractive.bg_stroke = border;
    widgets.noninteractive.fg_stroke.color = text;
    widgets.noninteractive.rounding = 6.0.into();
    for (widget, fill) in [
        (&mut widgets.inactive, control),
        (&mut widgets.hovered, hover),
        (&mut widgets.active, selected),
        (&mut widgets.open, selected),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = border;
        widget.fg_stroke.color = text;
        widget.rounding = 6.0.into();
    }
    ctx.set_visuals(visuals);
}

pub fn navigation_frame(style: &egui::Style) -> egui::Frame {
    egui::Frame::side_top_panel(style)
        .fill(RAISED)
        .inner_margin(egui::Margin::symmetric(10.0, 12.0))
}
