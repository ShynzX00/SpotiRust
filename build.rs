// build.rs
//
// Responsibilities
// ─────────────────
// 1. Locate the CEF binary distribution via $CEF_ROOT (only when "cef" feature).
// 2. Emit linker flags so the executable finds libcef at runtime.
// 3. Locate the Widevine CDM library for the current platform and
//    emit its path as a compile-time env-var so main.rs can embed it.
// 4. Compile Slint UI at build time.
//
// Run:  CEF_ROOT=/path/to/cef cargo build --release --features cef

use std::{env, path::PathBuf};

fn main() {
    // ── Compile Slint UI ──────────────────────────────────────────────────────
    // Must run at build time so .slint files are translated to Rust code.
    slint_build::compile("ui/main.slint").unwrap();

    // ── Link CEF ─────────────────────────────────────────────────────────────
    // Only link CEF when the "cef" feature is enabled.
    if env::var("CARGO_FEATURE_CEF").is_ok() {
        let cef_root = env::var("CEF_ROOT")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                // Fallback: look for a `cef/` subdirectory next to the crate root.
                PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap()).join("cef")
            });

        let release_dir = cef_root.join("Release");
        let distribution_dir = if release_dir.join("libcef.so").is_file() || release_dir.join("libcef.dylib").is_file() {
            release_dir
        } else {
            cef_root.clone()
        };

        #[cfg(target_os = "linux")]
        {
            let lib_dir = &distribution_dir;
            // The archive creates an early unresolved cef_initialize reference,
            // forcing the following -lcef to be retained before libc in DT_NEEDED.
            cc::Build::new()
                .file("build/cef_link_anchor.c")
                .warnings(false)
                .compile("spoti_cef_link_anchor");
            println!("cargo:rustc-link-search=native={}", lib_dir.display());
            println!("cargo:rustc-link-lib=dylib=cef");
            println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib_dir.display());
        }

        #[cfg(target_os = "macos")]
        {
            let framework_dir = &distribution_dir;
            println!(
                "cargo:rustc-link-arg=-Wl,-rpath,{}",
                framework_dir.display()
            );
            println!(
                "cargo:rustc-link-arg=-F{}",
                framework_dir.display()
            );
            println!("cargo:rustc-link-arg=-framework");
            println!("cargo:rustc-link-arg=Chromium Embedded Framework");
        }

        #[cfg(target_os = "windows")]
        {
            let lib_dir = &distribution_dir;
            println!("cargo:rustc-link-search=native={}", lib_dir.display());
            println!("cargo:rustc-link-lib=dylib=libcef");
        }

        println!("cargo:rerun-if-env-changed=CEF_ROOT");
    }

    // ── Widevine CDM path ─────────────────────────────────────────────────────
    // Emit a compile-time env-var; Rust code reads it via env!().
    // Users must supply the CDM from their browser installation.
    //
    // Linux  : /usr/lib/chromium-browser/WidevineCdm/_platform_specific/linux_x64/libwidevinecdm.so
    // macOS  : ~/Library/Application Support/Google/Chrome/WidevineCdm/.../_platform_specific/mac_x64/libwidevinecdm.dylib
    // Windows: %LOCALAPPDATA%\Google\Chrome\User Data\WidevineCdm\...\widevinecdm.dll

    let widevine_path_override = env::var("WIDEVINE_CDM_PATH").ok();

    let default_widevine: Option<&str> = {
        #[cfg(target_os = "linux")]
        { Some("/usr/lib/chromium-browser/WidevineCdm/_platform_specific/linux_x64/libwidevinecdm.so") }

        #[cfg(target_os = "macos")]
        { None }   // resolved at runtime from $HOME

        #[cfg(target_os = "windows")]
        { None }   // resolved at runtime from %LOCALAPPDATA%

        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        { None }
    };

    let widevine_path = widevine_path_override
        .or_else(|| default_widevine.map(String::from))
        .unwrap_or_default();

    println!("cargo:rustc-env=WIDEVINE_CDM_PATH_DEFAULT={widevine_path}");
    println!("cargo:rerun-if-env-changed=WIDEVINE_CDM_PATH");
}
