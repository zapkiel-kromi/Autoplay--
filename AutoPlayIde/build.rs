use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/app.ico");
    println!("cargo:rerun-if-changed=assets/logo.png");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc_file = manifest_dir.join("assets").join("app.rc");
    let ico_file = manifest_dir.join("assets").join("app.ico");
    if !rc_file.exists() || !ico_file.exists() {
        return;
    }

    let res_obj = out_dir.join("app_icon.o");
    let windres_candidates = [
        PathBuf::from("windres.exe"),
        PathBuf::from(r"C:\msys64\mingw64\bin\windres.exe"),
    ];

    for wr in windres_candidates {
        let status = Command::new(&wr)
            .arg("-i")
            .arg(&rc_file)
            .arg("-I")
            .arg(manifest_dir.join("assets"))
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg(&res_obj)
            .status();
        if let Ok(st) = status {
            if st.success() && res_obj.exists() {
                println!("cargo:rustc-link-arg={}", res_obj.display());
                return;
            }
        }
    }
    println!("cargo:warning=windres not found; exe icon was not embedded");
}
