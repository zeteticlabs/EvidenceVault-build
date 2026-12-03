//! Sets `llm_runtime` on the platforms that carry the llama.cpp runtime and the model download:
//! Apple Silicon Macs (Metal) and 64-bit Intel/AMD Windows (CPU).

fn main() {
    println!("cargo::rustc-check-cfg=cfg(llm_runtime)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if (os == "macos" && arch == "aarch64") || (os == "windows" && arch == "x86_64") {
        println!("cargo::rustc-cfg=llm_runtime");
    }
}
