use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=PKG_CONFIG_PATH");
    println!("cargo:rerun-if-env-changed=LIBRARY_PATH");

    // Do not inject host library search paths when cross-compiling.
    let host = std::env::var("HOST").unwrap_or_default();
    let target = std::env::var("TARGET").unwrap_or_default();
    if host != target {
        return;
    }

    // rs-vips emits `-lvips -lglib-2.0 -lgobject-2.0` without `-L` search paths;
    // query pkg-config so plain `cargo build` / `cargo test` work out of the box.
    if let Ok(output) = Command::new("pkg-config")
        .args(["--libs-only-L", "vips"])
        .output()
    {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for flag in stdout.split_whitespace() {
                if let Some(dir) = flag.strip_prefix("-L") {
                    println!("cargo:rustc-link-search=native={dir}");
                }
            }
        }
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        for fallback in ["/opt/homebrew/lib", "/usr/local/lib"] {
            if Path::new(fallback).is_dir() {
                println!("cargo:rustc-link-search=native={fallback}");
            }
        }
    }
}
