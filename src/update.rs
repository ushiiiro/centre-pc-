use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

const ASSET: &str = "Centre-PC-Setup.exe";
const NO_WINDOW: u32 = 0x0800_0000;
const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

fn version(tag: &str) -> Option<[u32; 3]> {
    let mut parts = tag.trim_start_matches('v').split('.');
    let version = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(version)
}

pub fn start(ctx: egui::Context) -> std::sync::mpsc::Receiver<PathBuf> {
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Some(setup) = download() {
            if send.send(setup.clone()).is_ok() {
                ctx.request_repaint();
            } else {
                cleanup(&setup);
            }
        }
    });
    receive
}

fn download() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let installed = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
        .join("Programs")
        .join("Centre PC");
    if exe.parent()?.canonicalize().ok()? != installed.canonicalize().ok()?
        || !installed.join("unins000.exe").is_file()
    {
        return None;
    }
    let repo = option_env!("CENTRE_PC_RELEASE_REPO").unwrap_or("ushiiiro/centre-pc-");
    let curl = PathBuf::from(std::env::var_os("SystemRoot")?)
        .join("System32")
        .join("curl.exe");
    let client = |url: &str| {
        let mut cmd = Command::new(&curl);
        cmd.creation_flags(NO_WINDOW).args([
            "--disable",
            "--silent",
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "8",
            "--max-time",
            "90",
            "--user-agent",
            "Centre-PC",
            "--url",
            url,
        ]);
        cmd
    };
    let response = client(&format!(
        "https://api.github.com/repos/{repo}/releases/latest"
    ))
    .args(["--max-filesize", "1048576"])
    .output()
    .ok()?;
    if !response.status.success() {
        return None;
    }
    let release: Release = serde_json::from_slice(&response.stdout).ok()?;
    if release.draft
        || release.prerelease
        || version(&release.tag_name)? <= version(env!("CARGO_PKG_VERSION"))?
    {
        return None;
    }
    let asset = release.assets.iter().find(|asset| asset.name == ASSET)?;
    let expected_url = format!(
        "https://github.com/{repo}/releases/download/{}/{ASSET}",
        release.tag_name
    );
    if asset.browser_download_url != expected_url || !(1..=MAX_BYTES).contains(&asset.size) {
        return None;
    }
    let digest = asset.digest.as_deref()?.strip_prefix("sha256:")?;
    let dir = std::env::temp_dir().join(format!("centre-pc-update-{:016x}", rand::random::<u64>()));
    fs::create_dir(&dir).ok()?;
    let setup = dir.join(ASSET);
    let valid = client(&expected_url)
        .args(["--max-filesize", &MAX_BYTES.to_string(), "--output"])
        .arg(&setup)
        .status()
        .is_ok_and(|status| status.success())
        && verify(&setup, asset.size, digest).unwrap_or(false);
    if valid {
        Some(setup)
    } else {
        cleanup(&setup);
        None
    }
}

fn verify(path: &Path, size: u64, digest: &str) -> io::Result<bool> {
    let mut file = fs::File::open(path)?;
    if file.metadata()?.len() != size {
        return Ok(false);
    }
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()).eq_ignore_ascii_case(digest))
}

fn cleanup(setup: &Path) {
    let _ = fs::remove_file(setup);
    if let Some(parent) = setup.parent() {
        let _ = fs::remove_dir(parent);
    }
}

pub fn install(setup: &Path) {
    let _ = Command::new(setup)
        .args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/SP-",
            "/CLOSEAPPLICATIONS",
            "/NORESTARTAPPLICATIONS",
        ])
        .status();
    cleanup(setup);
    if let Ok(exe) = std::env::current_exe() {
        let mut restart = Command::new(exe);
        restart.arg("--after-update");
        if std::env::args_os().any(|arg| arg == "--startup") {
            restart.arg("--startup");
        }
        let _ = restart.spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_stable_versions_numerically() {
        assert!(version("v0.10.0") > version("0.2.9"));
        assert_eq!(version("v0.2.0"), version("0.2.0"));
        assert_eq!(version("v0.3.0-beta.1"), None);
    }
}
