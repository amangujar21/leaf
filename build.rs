use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=assets/calibre.ico");
    println!("cargo:rerun-if-changed=assets/leaf.rc");
    println!("cargo:rerun-if-changed=assets/leaf.manifest");
    let res = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("leaf.res");
    let sdk = PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap()).join("Windows Kits/10/bin");
    let rc = std::fs::read_dir(sdk)
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path().join("x64/rc.exe"))
        .filter(|p| p.is_file())
        .max()
        .unwrap_or_else(|| "rc.exe".into());
    assert!(
        Command::new(rc)
            .args(["/nologo", "/fo"])
            .arg(&res)
            .arg("assets/leaf.rc")
            .status()
            .expect("Windows SDK resource compiler")
            .success()
    );
    println!("cargo:rustc-link-arg={}", res.display());
}
