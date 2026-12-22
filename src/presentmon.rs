//! Collecte des images effectivement présentées par le processus sélectionné.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const EXECUTABLE: &str = "PresentMon-2.6.1-x64.exe";
const FRESH: Duration = Duration::from_secs(2);
const EXIT_CHECK_INTERVAL: Duration = Duration::from_millis(150);
static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct CaptureState {
    sample: Option<(Instant, f64)>,
    error: Option<String>,
}

pub(crate) struct Capture {
    lifetime: Sender<()>,
    worker: JoinHandle<()>,
    state: Arc<Mutex<CaptureState>>,
}

impl Capture {
    pub(crate) fn start(pid: u32) -> Result<Self, String> {
        let state = Arc::new(Mutex::new(CaptureState::default()));
        let worker_state = Arc::clone(&state);
        let (lifetime, stop) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("centre-pc-presentmon".into())
            .spawn(move || {
                if let Err(error) = record(pid, &stop, &worker_state) {
                    if let Ok(mut state) = worker_state.lock() {
                        state.error.get_or_insert(error);
                    }
                }
            })
            .map_err(|error| format!("Démarrage de la mesure des FPS · {error}"))?;

        Ok(Self {
            lifetime,
            worker,
            state,
        })
    }

    pub(crate) fn stop(self) -> JoinHandle<()> {
        drop(self.lifetime);
        self.worker
    }

    pub(crate) fn fps(&self) -> Option<f64> {
        let state = self.state.lock().ok()?;
        let (measured_at, fps) = state.sample?;
        (measured_at.elapsed() <= FRESH).then_some(fps)
    }

    pub(crate) fn problem(&self) -> Option<String> {
        self.state.lock().ok()?.error.clone()
    }
}

fn record(pid: u32, stop: &Receiver<()>, state: &Arc<Mutex<CaptureState>>) -> Result<(), String> {
    if stop.try_recv() == Err(TryRecvError::Disconnected) {
        return Ok(());
    }

    let mut process = CaptureProcess::start(pid, state)?;
    while stop.recv_timeout(EXIT_CHECK_INTERVAL) == Err(RecvTimeoutError::Timeout) {
        if let Some(status) = process
            .child
            .try_wait()
            .map_err(|error| format!("État de PresentMon · {error}"))?
        {
            return Err(format!(
                "Capture PresentMon terminée ({status}). Vérifie les droits de capture ETW."
            ));
        }
    }
    Ok(())
}

struct CaptureProcess {
    child: Child,
    executable: PathBuf,
    session: String,
}

impl CaptureProcess {
    fn start(pid: u32, state: &Arc<Mutex<CaptureState>>) -> Result<Self, String> {
        let exe_directory = std::env::current_exe()
            .map_err(|error| error.to_string())?
            .parent()
            .map(|path| path.to_path_buf())
            .ok_or("Dossier de Centre PC inaccessible")?;
        let relative = PathBuf::from("tools").join("presentmon").join(EXECUTABLE);
        let executable = [
            exe_directory.join(&relative),
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(&relative),
        ]
        .into_iter()
        .find(|candidate| candidate.is_file())
        .ok_or("PresentMon est introuvable dans tools/presentmon")?;
        let session = format!(
            "CentrePC-{}-{}",
            std::process::id(),
            NEXT_SESSION.fetch_add(1, Ordering::Relaxed)
        );
        let child = Command::new(&executable)
            .args(["--process_id", &pid.to_string(), "--session_name", &session])
            .args([
                "--output_stdout",
                "--v1_metrics",
                "--no_console_stats",
                "--no_track_input",
                "--exclude_dropped",
                "--terminate_on_proc_exit",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("Démarrage de PresentMon · {error}"))?;

        let mut process = Self {
            child,
            executable,
            session,
        };
        if let Some(stdout) = process.child.stdout.take() {
            let state = Arc::clone(state);
            thread::Builder::new()
                .spawn(move || {
                    let mut parser = FrameParser::new(pid);
                    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                        let now = Instant::now();
                        if let Some(fps) = parser.push(&line, now) {
                            if let Ok(mut state) = state.lock() {
                                state.sample = Some((now, fps));
                            }
                        }
                    }
                })
                .map_err(|error| format!("Lecture des FPS · {error}"))?;
        }
        if let Some(stderr) = process.child.stderr.take() {
            let state = Arc::clone(state);
            thread::Builder::new()
                .spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        let lower = line.to_ascii_lowercase();
                        if lower.contains("error")
                            || lower.contains("denied")
                            || lower.contains("failed")
                        {
                            if let Ok(mut state) = state.lock() {
                                state.error = Some(line);
                            }
                        }
                    }
                })
                .map_err(|error| format!("Lecture de l’état de PresentMon · {error}"))?;
        }

        Ok(process)
    }
}

impl Drop for CaptureProcess {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) && self.child.kill().is_ok() {
            let _ = self.child.wait();
        }
        let _ = Command::new(&self.executable)
            .args([
                "--terminate_existing_session",
                "--session_name",
                &self.session,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

struct FrameParser {
    expected_pid: u32,
    header: Option<[usize; 3]>,
    chains: HashMap<String, VecDeque<(Instant, f64)>>,
}

impl FrameParser {
    fn new(expected_pid: u32) -> Self {
        Self {
            expected_pid,
            header: None,
            chains: HashMap::new(),
        }
    }

    fn push(&mut self, line: &str, now: Instant) -> Option<f64> {
        let fields = csv_fields(line.trim());
        let Some([pid, chain, duration]) = self.header else {
            let locate = |name: &str| {
                fields
                    .iter()
                    .position(|field| field.eq_ignore_ascii_case(name))
            };
            self.header = Some([
                locate("ProcessID")?,
                locate("SwapChainAddress")?,
                locate("MsBetweenPresents")?,
            ]);
            return None;
        };
        if fields.get(pid)?.parse::<u32>().ok()? != self.expected_pid {
            return None;
        }
        let ms = fields.get(duration)?.parse::<f64>().ok()?;
        if !ms.is_finite() || !(0.05..=10_000.0).contains(&ms) {
            return None;
        }
        let chain = fields.get(chain)?;
        let history = self.chains.entry(chain.clone()).or_default();
        history.push_back((now, ms));
        if history.len() > 180 {
            history.pop_front();
        }
        let recent = Duration::from_millis(850);
        self.chains.retain(|_, history| {
            while history
                .front()
                .is_some_and(|(time, _)| now.saturating_duration_since(*time) > recent)
            {
                history.pop_front();
            }
            !history.is_empty()
        });
        let primary = self.chains.values().max_by_key(|history| history.len())?;
        if primary.len() < 3 {
            return None;
        }
        Some(1000.0 * primary.len() as f64 / primary.iter().map(|(_, ms)| ms).sum::<f64>())
    }
}

fn csv_fields(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut text = String::new();
    let mut chars = line.chars().peekable();
    let mut quoted = false;
    while let Some(character) = chars.next() {
        match character {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                text.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(std::mem::take(&mut text)),
            _ => text.push(character),
        }
    }
    fields.push(text);
    fields
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_the_selected_process_without_summing_swapchains() {
        let mut parser = FrameParser::new(77);
        let now = Instant::now();
        parser.push(
            "Application,ProcessID,SwapChainAddress,msBetweenPresents",
            now,
        );
        assert!(parser.push("other.exe,88,0x1,1", now).is_none());
        assert!(parser.push("\"Game, Demo.exe\",77,0x1,16", now).is_none());
        assert!(parser.push("game.exe,77,0x1,16", now).is_none());
        assert_eq!(parser.push("game.exe,77,0x1,16", now), Some(62.5));
        assert_eq!(parser.push("game.exe,77,0x2,2", now), Some(62.5));
    }
}
