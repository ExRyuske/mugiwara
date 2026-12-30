use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/wpe_shim.c");
    println!("cargo:rerun-if-env-changed=CC");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR not set"));
    let out_so = out_dir.join("libmugiwara_wpe_shim.so");

    let cc = env::var("CC")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if Command::new("cc").arg("--version").output().is_ok() {
                "cc".to_string()
            } else {
                "gcc".to_string()
            }
        });

    let status = Command::new(&cc)
        .args([
            "-shared", "-fPIC", "-O2", "-Wall", "-Wextra", "-Werror", "-o",
        ])
        .arg(&out_so)
        .args(["src/wpe_shim.c", "-ldl"])
        .status()
        .unwrap_or_else(|e| panic!("failed to spawn C compiler '{cc}' for wpe_shim.c: {e}"));

    if !status.success() {
        panic!("C compiler '{cc}' failed building src/wpe_shim.c ({status})");
    }
}
