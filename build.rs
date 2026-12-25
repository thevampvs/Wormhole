use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=wormhole-icons/windows/wormhole.ico");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let ico_path = manifest_dir.join("wormhole-icons/windows/wormhole.ico");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    let rc_path = out_dir.join("wormhole.rc");
    let obj_path = out_dir.join("wormhole.o");

    let ico_forward = ico_path.to_string_lossy().replace('\\', "/");
    let rc_content = format!("1 ICON \"{}\"\n", ico_forward);
    fs::write(&rc_path, rc_content).expect("failed to write wormhole.rc");

    let status = Command::new("windres")
        .arg("-i")
        .arg(&rc_path)
        .arg("-o")
        .arg(&obj_path)
        .arg("-O")
        .arg("coff")
        .status()
        .expect("failed to execute windres");

    if !status.success() {
        panic!("windres failed with status: {status}");
    }

    println!("cargo:rustc-link-arg={}", obj_path.display());
}
