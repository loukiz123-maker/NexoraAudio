//! Сборка вендоренного C-кода (miniaudio 0.11.21 + обёртка) через gcc.
//! Внешних cargo-зависимостей нет, поэтому используется только std::process.
use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let cc = env::var("CC").unwrap_or_else(|_| "gcc".to_string());

    let c_src = "third_party/nexora_audio.c";
    let c_hdr = "third_party/miniaudio/miniaudio.h";
    let c_stb = "third_party/miniaudio/stb_vorbis.c";
    println!("cargo:rerun-if-changed={c_src}");
    println!("cargo:rerun-if-changed={c_hdr}");
    println!("cargo:rerun-if-changed={c_stb}");
    println!("cargo:rerun-if-env-changed=CC");

    let obj = out_dir.join("nexora_audio.o");
    let status = Command::new(&cc)
        .args([
            "-c",
            c_src,
            "-O1",
            "-fPIC",
            "-std=c99",
            "-Wall",
            "-Wno-unused-parameter",
            "-I",
            "third_party/miniaudio",
            "-o",
        ])
        .arg(&obj)
        .status()
        .unwrap_or_else(|e| panic!("не удалось запустить компилятор C ({cc}): {e}"));
    if !status.success() {
        panic!("компиляция C-кода завершилась с ошибкой: {status}");
    }

    let lib = out_dir.join("libnexora_audio.a");
    let _ = std::fs::remove_file(&lib);
    let status = Command::new("ar")
        .args(["crs"])
        .arg(&lib)
        .arg(&obj)
        .status()
        .unwrap_or_else(|e| panic!("не удалось запустить ar: {e}"));
    if !status.success() {
        panic!("архивирование завершилось с ошибкой: {status}");
    }

    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=nexora_audio");
    println!("cargo:rustc-link-lib=m");
    println!("cargo:rustc-link-lib=pthread");
    println!("cargo:rustc-link-lib=dl");
}
