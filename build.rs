use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let rc_path = manifest_dir.join("assets").join("icon.rc");
    let res_path = out_dir.join("icon.res");

    // Try llvm-rc first, then Windows SDK rc.exe, then windres
    let compiled = try_llvm_rc(&rc_path, &res_path)
        || try_rc_exe(&rc_path, &res_path)
        || try_windres(&rc_path, &res_path);

    if compiled {
        println!("cargo:rustc-link-arg-bins={}", res_path.display());
    } else {
        println!("cargo:warning=Could not compile assets/icon.rc (no rc/llvm-rc/windres found)");
    }
}

fn try_llvm_rc(rc: &PathBuf, res: &PathBuf) -> bool {
    Command::new("llvm-rc")
        .args(["/FO"])
        .arg(res)
        .arg(rc)
        .status()
        .is_ok_and(|s| s.success())
}

fn try_rc_exe(rc: &PathBuf, res: &PathBuf) -> bool {
    Command::new("rc")
        .args(["/nologo", "/fo"])
        .arg(res)
        .arg(rc)
        .status()
        .is_ok_and(|s| s.success())
}

fn try_windres(rc: &PathBuf, res: &PathBuf) -> bool {
    Command::new("windres")
        .arg(rc)
        .args(["-O", "coff", "-o"])
        .arg(res)
        .status()
        .is_ok_and(|s| s.success())
}
