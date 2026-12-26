use nvml_wrapper::{enum_wrappers::device::TemperatureSensor, Nvml};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use sysinfo::System;
use tokio::sync::{watch, RwLock};
use tokio::time::{self, MissedTickBehavior};

#[cfg(windows)]
#[path = "cpu_temperature.rs"]
mod cpu_temperature;

#[derive(Debug, Clone, Copy)]
pub struct MemoryUsage {
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Metrics {
    pub cpu_usage: Option<f32>,
    pub gpu_usage: Option<u32>,
    pub cpu_temperature: Option<f32>,
    pub cpu_temperature_min: Option<f32>,
    pub cpu_temperature_max: Option<f32>,
    pub gpu_temperature: Option<u32>,
    pub gpu_temperature_min: Option<u32>,
    pub gpu_temperature_max: Option<u32>,
    pub ram: Option<MemoryUsage>,
    pub vram: Option<MemoryUsage>,
}

pub const HISTORY_DURATION: Duration = Duration::from_secs(60);
pub type MetricsHistory = VecDeque<(Instant, Metrics)>;

pub async fn start_metrics_updater(shared: Arc<RwLock<MetricsHistory>>) {
    let mut system = System::new().ok();
    let nvml = Nvml::init().ok();
    let mut previous_cpu_sample = false;
    let mut cpu_temperature_range = None;
    let mut gpu_temperature_range = None;
    let (cpu_temperature_tx, cpu_temperature_rx) = watch::channel(None);
    tokio::spawn(update_cpu_temperature(cpu_temperature_tx));
    let mut interval = time::interval(Duration::from_millis(750));
    interval.set_missed_tick_behavior(MissedTickBehavior::Skip);

    loop {
        interval.tick().await;
        let mut metrics = Metrics::default();

        if let Some(system) = system.as_mut() {
            system.refresh_cpu_usage();
            if previous_cpu_sample && !system.cpus().is_empty() {
                metrics.cpu_usage = Some(system.global_cpu_usage());
            }
            previous_cpu_sample = true;
            system.refresh_memory();
            metrics.ram = memory(system.used_memory(), system.total_memory());
        }

        if let Some(device) = nvml.as_ref().and_then(|nvml| nvml.device_by_index(0).ok()) {
            metrics.gpu_usage = device.utilization_rates().ok().map(|rates| rates.gpu);
            metrics.gpu_temperature = device
                .temperature(TemperatureSensor::Gpu)
                .ok()
                .filter(|value| *value <= 150);
            metrics.vram = device
                .memory_info()
                .ok()
                .and_then(|info| memory(info.used, info.total));
        }

        metrics.cpu_temperature = *cpu_temperature_rx.borrow();
        record_temperature(&mut cpu_temperature_range, metrics.cpu_temperature);
        record_temperature(&mut gpu_temperature_range, metrics.gpu_temperature);
        metrics.cpu_temperature_min = cpu_temperature_range.map(|(min, _)| min);
        metrics.cpu_temperature_max = cpu_temperature_range.map(|(_, max)| max);
        metrics.gpu_temperature_min = gpu_temperature_range.map(|(min, _)| min);
        metrics.gpu_temperature_max = gpu_temperature_range.map(|(_, max)| max);
        let now = Instant::now();
        let mut history = shared.write().await;
        while history
            .front()
            .is_some_and(|(time, _)| now.duration_since(*time) > HISTORY_DURATION)
        {
            history.pop_front();
        }
        history.push_back((now, metrics));
    }
}

async fn update_cpu_temperature(sender: watch::Sender<Option<f32>>) {
    loop {
        let temperature = read_cpu_temperature().await;
        if sender.send(temperature).is_err() {
            break;
        }
        let delay = if temperature.is_some() { 5 } else { 15 };
        tokio::select! {
            _ = time::sleep(Duration::from_secs(delay)) => {}
            _ = sender.closed() => break,
        }
    }
}

#[cfg(windows)]
async fn read_cpu_temperature() -> Option<f32> {
    // sysinfo exposes only a generic ACPI zone on Windows. The CPU package
    // is available through FanControl when its sensor service is running.
    cpu_temperature::read().await
}

#[cfg(not(windows))]
async fn read_cpu_temperature() -> Option<f32> {
    tokio::task::spawn_blocking(read_cpu_component).await.ok()?
}

#[cfg(not(windows))]
fn read_cpu_component() -> Option<f32> {
    let sensors = sysinfo::Components::new_with_refreshed_list().ok()?;
    sensors
        .iter()
        .filter(|sensor| {
            let label = sensor.label().trim().to_ascii_lowercase();
            matches!(
                label.as_str(),
                "cpu" | "cpu package" | "package id 0" | "tctl" | "tdie" | "core (tctl/tdie)"
            ) || label.starts_with("cpu die")
        })
        .filter_map(|sensor| sensor.temperature())
        .filter(|value| value.is_finite() && (-20.0..=150.0).contains(value))
        .max_by(f32::total_cmp)
}

fn record_temperature<T: Copy + PartialOrd>(range: &mut Option<(T, T)>, reading: Option<T>) {
    if let Some(reading) = reading {
        let (min, max) = range.get_or_insert((reading, reading));
        if reading < *min {
            *min = reading;
        }
        if reading > *max {
            *max = reading;
        }
    }
}

fn memory(used_bytes: u64, total_bytes: u64) -> Option<MemoryUsage> {
    (total_bytes > 0 && used_bytes <= total_bytes).then_some(MemoryUsage {
        used_bytes,
        total_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::record_temperature;

    #[test]
    fn tracks_observed_temperatures_across_missing_samples() {
        let mut range = None;
        record_temperature::<f32>(&mut range, None);
        assert_eq!(range, None);

        record_temperature(&mut range, Some(41.5));
        assert_eq!(range, Some((41.5, 41.5)));

        for reading in [Some(38.0), None, Some(55.0), Some(43.0), None] {
            record_temperature(&mut range, reading);
        }
        assert_eq!(range, Some((38.0, 55.0)));
    }
}
