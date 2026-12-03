//! Refuses a Windows MSVC build that would link sherpa-onnx's static /MT archive into a /MD
//! (dynamic C runtime) program. The app's Windows builds set `+crt-static` in
//! `.cargo/config.toml`; without it the link fails later with confusing CRT mismatch errors.

fn main() {
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_FEATURE");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    if os == "windows" && env == "msvc" && !features.split(',').any(|f| f == "crt-static") {
        panic!(
            "transcribe links sherpa-onnx's static /MT archive on Windows: build with \
             RUSTFLAGS=\"-C target-feature=+crt-static\" (the repo's .cargo/config.toml sets it \
             for x86_64-pc-windows-msvc)"
        );
    }
}
