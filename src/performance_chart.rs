use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align2, Color32, FontId, Sense, Stroke, Ui};

use crate::metrics::{MemoryUsage, Metrics, MetricsHistory, HISTORY_DURATION};

type Series = (&'static str, &'static str, f32, fn(&Metrics) -> Option<f32>);

const SERIES: [Series; 6] = [
    ("Charge CPU", "%", 100.0, |m| m.cpu_usage),
    ("Charge GPU", "%", 100.0, |m| m.gpu_usage.map(|v| v as f32)),
    ("RAM", "%", 100.0, |m| memory_percent(m.ram)),
    ("VRAM", "%", 100.0, |m| memory_percent(m.vram)),
    ("Temp. CPU", "°C", 150.0, |m| m.cpu_temperature),
    ("Temp. GPU", "°C", 150.0, |m| {
        m.gpu_temperature.map(|v| v as f32)
    }),
];

fn memory_percent(usage: Option<MemoryUsage>) -> Option<f32> {
    let usage = usage?;
    (usage.total_bytes > 0)
        .then(|| (100.0 * usage.used_bytes as f64 / usage.total_bytes as f64) as f32)
}

#[derive(Default)]
pub(crate) struct PerformanceChart {
    selected: usize,
}

impl PerformanceChart {
    pub(crate) fn show(&mut self, ui: &mut Ui, history: &MetricsHistory) {
        ui.separator();
        ui.strong("Historique sur 60 secondes");
        ui.horizontal_wrapped(|ui| {
            for (index, (label, ..)) in SERIES.iter().enumerate() {
                ui.selectable_value(&mut self.selected, index, *label);
            }
        });

        let (_, unit, max, value) = SERIES[self.selected];
        let now = Instant::now();
        let seconds = HISTORY_DURATION.as_secs_f32();
        let (response, painter) =
            ui.allocate_painter(vec2(ui.available_width(), 148.0), Sense::hover());
        let bounds = response.rect;
        let plot = bounds.shrink2(vec2(42.0, 20.0));
        if !plot.is_positive() {
            return;
        }
        let grid = Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color);
        let trace = Stroke::new(2.0_f32, Color32::from_rgb(114, 248, 218));
        let text = ui.visuals().text_color();
        let font = FontId::proportional(11.0);
        painter.rect_filled(bounds, 6.0, ui.visuals().extreme_bg_color);
        for fraction in [0.0, 0.5, 1.0] {
            let y = plot.bottom() - fraction * plot.height();
            painter.hline(plot.x_range(), y, grid);
            painter.text(
                pos2(plot.left() - 6.0, y),
                Align2::RIGHT_CENTER,
                format!("{:.0}", fraction * max),
                font.clone(),
                text,
            );
        }
        for (x, label, align) in [
            (plot.left(), "−60 s", Align2::LEFT_TOP),
            (plot.center().x, "−30 s", Align2::CENTER_TOP),
            (plot.right(), "0 s", Align2::RIGHT_TOP),
        ] {
            painter.vline(x, plot.y_range(), grid);
            painter.text(
                pos2(x, plot.bottom() + 4.0),
                align,
                label,
                font.clone(),
                text,
            );
        }

        let hover = response.hover_pos().filter(|pos| plot.contains(*pos));
        let mut nearest: Option<(f32, egui::Pos2, f32, Duration)> = None;
        let mut previous: Option<(Instant, egui::Pos2)> = None;
        let mut available = false;
        for (time, metrics) in history {
            let age = now.saturating_duration_since(*time);
            if age > HISTORY_DURATION {
                continue;
            }
            let x = plot.right() - age.as_secs_f32() / seconds * plot.width();
            let Some(sample) = value(metrics).filter(|sample| sample.is_finite()) else {
                previous = None;
                continue;
            };
            available = true;
            let point = pos2(
                x,
                plot.bottom() - (sample / max).clamp(0.0, 1.0) * plot.height(),
            );
            if let Some((_, last)) = previous.filter(|(last_time, _)| {
                time.duration_since(*last_time) <= Duration::from_millis(1500)
            }) {
                painter.line_segment([last, point], trace);
            } else {
                painter.circle_filled(point, 2.0, trace.color);
            }
            previous = Some((*time, point));
            if let Some(cursor) = hover {
                let distance = (x - cursor.x).abs();
                if distance <= 12.0 && nearest.is_none_or(|(best, ..)| distance < best) {
                    nearest = Some((distance, point, sample, age));
                }
            }
        }
        if !available {
            painter.text(
                plot.center(),
                Align2::CENTER_CENTER,
                "Mesure indisponible",
                font.clone(),
                text,
            );
        }
        if let (Some(cursor), Some((_, point, sample, age))) = (hover, nearest) {
            painter.vline(point.x, plot.y_range(), grid);
            painter.circle_filled(point, 4.0, trace.color);
            let label = format!("{sample:.1} {unit} · il y a {:.1} s", age.as_secs_f32());
            let galley = painter.layout_no_wrap(label, font, text);
            let padding = vec2(7.0, 5.0);
            let size = galley.size() + 2.0 * padding;
            let area = bounds.intersect(ui.clip_rect()).shrink(2.0);
            if size.x <= area.width() && size.y <= area.height() {
                let offset = 12.0;
                let x = if cursor.x + offset + size.x <= area.right() {
                    cursor.x + offset
                } else {
                    cursor.x - offset - size.x
                };
                let y = if cursor.y + offset + size.y <= area.bottom() {
                    cursor.y + offset
                } else {
                    cursor.y - offset - size.y
                };
                let position = pos2(
                    x.clamp(area.left(), area.right() - size.x),
                    y.clamp(area.top(), area.bottom() - size.y),
                );
                let rect = egui::Rect::from_min_size(position, size);
                painter.rect(rect, 6.0, ui.visuals().window_fill(), grid);
                painter.galley(position + padding, galley);
            }
        }
    }
}
