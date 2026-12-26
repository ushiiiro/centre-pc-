use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=installer/CentrePC.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo output directory"));
    let script = out.join("centre-pc.rc");
    let resource = out.join("centre-pc.res");
    fs::write(&script, "1 ICON \"installer/CentrePC.ico\"\n").expect("write icon resource script");

    let rc = env::var_os("ProgramFiles(x86)")
        .map(PathBuf::from)
        .and_then(|root| fs::read_dir(root.join("Windows Kits/10/bin")).ok())
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path().join("x64/rc.exe"))
        .filter(|candidate| candidate.is_file())
        .max()
        .unwrap_or_else(|| PathBuf::from("rc.exe"));
    let status = Command::new(rc)
        .arg("/nologo")
        .arg("/fo")
        .arg(&resource)
        .arg(&script)
        .status()
        .expect("run rc.exe from the Windows SDK");
    assert!(status.success(), "compile Centre PC icon resource");
    println!(
        "cargo:rustc-link-arg-bin=desktop-app={}",
        resource.display()
    );
}
