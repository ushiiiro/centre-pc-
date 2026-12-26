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
use eframe::{run_native, App, Frame, NativeOptions, Result};
use egui::{CentralPanel, Layout, SidePanel};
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
    current_tab: String,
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

fn show_temperatures(ui: &mut egui::Ui, metrics: &Metrics) {
    fn temperature(value: Option<f32>) -> String {
        value.map_or_else(|| "Indisponible".into(), |value| format!("{value:.1} °C"))
    }

    ui.separator();
    ui.strong("Températures");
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
    fn update(&mut self, ctx: &egui::Context, _frame: &mut Frame) {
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
                .frame(desktop_app::theme::navigation_frame(&ctx.style()))
                .show(ctx, |ui| {
                    ui.with_layout(Layout::top_down_justified(egui::Align::Center), |ui| {
                        ui.heading("Centre PC");
                        ui.small(concat!("Version ", env!("CARGO_PKG_VERSION")));
                        ui.separator();

                        for tab in [
                            "Performances",
                            "Audio",
                            "Overlay",
                            "Réticule",
                            "Écrans",
                            "Profils",
                            "Paramètres",
                        ] {
                            if ui.selectable_label(self.current_tab == tab, tab).clicked() {
                                self.current_tab = tab.to_string();
                            }
                        }
                    });
                });

            // Main content area
            CentralPanel::default().show(ctx, |ui| match self.current_tab.as_str() {
                "Performances" => {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.heading("Tableau de bord des performances");
                        #[cfg(windows)]
                        ui.label(format!(
                            "FPS du jeu · {}",
                            self.game_overlay.fps().map_or_else(
                                || "Indisponible".to_string(),
                                |fps| format!("{fps:.0}")
                            )
                        ));
                        ui.label(format!("CPU · {}", percentage(self.last_metrics.cpu_usage)));
                        ui.label(format!("GPU · {}", percentage(self.last_metrics.gpu_usage)));
                        ui.label(format!("RAM · {}", memory_usage(self.last_metrics.ram)));
                        ui.label(format!("VRAM · {}", memory_usage(self.last_metrics.vram)));
                        if let Ok(history) = self.metrics.try_read() {
                            self.chart.show(ui, &history);
                        }
                        show_temperatures(ui, &self.last_metrics);
                    });
                    ctx.request_repaint_after(Duration::from_millis(750));
                }
                "Audio" => {
                    ui.heading("Mélangeur audio par application");
                    #[cfg(windows)]
                    self.audio_mixer.show(ui);
                }
                "Overlay" => {
                    ui.heading("Overlay");
                    #[cfg(windows)]
                    {
                        ui.checkbox(&mut self.settings.overlay, "Activer l’overlay");
                        ui.checkbox(&mut self.settings.performance, "Afficher les performances");
                        self.game_overlay.show(ui, &telemetry);
                    }
                }
                "Réticule" => {
                    ui.heading("Réticule");
                    #[cfg(windows)]
                    ui.checkbox(&mut self.settings.reticle, "Activer le réticule");
                    ui.small("La fenêtre du jeu se choisit dans l’onglet Overlay.");
                    self.reticle_editor.show(ui);
                }
                "Écrans" => {
                    ui.heading("Réglages par écran");
                    #[cfg(windows)]
                    self.screen_control.show_screens(ui);
                }
                "Profils" => {
                    ui.heading("Profils automatiques");
                    #[cfg(windows)]
                    self.screen_control.show_profiles(ui);
                }
                "Paramètres" => {
                    ui.heading("Paramètres de l'application");
                    #[cfg(windows)]
                    self.desktop_panel.show_settings(ui);
                }
                _ => {
                    ui.label("Onglet non reconnu");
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
    let native_options = NativeOptions::default();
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
            desktop_app::theme::apply(&cc.egui_ctx);
            Box::new(MyApp {
                #[cfg(windows)]
                update_check: (!cfg!(debug_assertions)
                    && !std::env::args_os().any(|arg| arg == "--after-update"))
                .then(|| update::start(cc.egui_ctx.clone())),
                #[cfg(windows)]
                update_setup: app_setup,
                current_tab: "Performances".to_string(),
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
