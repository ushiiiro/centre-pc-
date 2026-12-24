pub mod brightness_schedule;
pub mod reticle_editor;
pub mod screen_profiles;

#[cfg(windows)]
pub mod audio_mixer;

#[cfg(windows)]
pub mod desktop_panel;

#[cfg(windows)]
mod speaker_click;

#[cfg(windows)]
mod tray;

#[cfg(windows)]
mod windows_speaker;

#[cfg(windows)]
pub mod game_overlay;

#[cfg(windows)]
mod native_overlay;

#[cfg(windows)]
mod presentmon;

#[cfg(windows)]
pub mod display_ddc;

#[cfg(windows)]
pub mod nvidia_vibrance;

#[cfg(windows)]
pub mod screen_control;

pub mod theme;
