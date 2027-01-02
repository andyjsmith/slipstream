use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=csrc");
    println!("cargo:rerun-if-env-changed=X264_DIR");
    let mut build = cc::Build::new();
    // The color conversion relies on the compiler to vectorize it, which GCC does fully only at level 3.
    build.files(["csrc/encode.c", "csrc/gpu.c"]).opt_level(3).flag_if_supported("-Wno-missing-field-initializers").flag_if_supported("-Wno-unused-parameter");
    let mac = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos");
    if mac {
        // Older systems do not share their sound.
        build.files(["csrc/vt.c", "csrc/mac.m", "csrc/mac_virtual.m", "csrc/mac_mic.c"]).flag("-fobjc-arc").flag("-mmacosx-version-min=13.0");
        for f in ["AppKit", "CoreAudio", "CoreMedia", "CoreVideo", "IOKit", "OpenDirectory", "ScreenCaptureKit", "VideoToolbox"] {
            println!("cargo:rustc-link-lib=framework={f}");
        }
    } else {
        build.file("csrc/nvenc.c");
    }
    let linux = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux");
    let find = |build: &mut cc::Build, lib: &str| {
        build.includes(pkg_config::probe_library(lib).unwrap_or_else(|e| panic!("{e}")).include_paths);
    };
    // Where a static x264 is. Without it, the system's is used, which ties the program to this release of the system.
    let x264 = std::env::var("X264_DIR").map(PathBuf::from).ok();
    match &x264 {
        Some(dir) => {
            build.include(dir.join("include"));
        }
        None => find(&mut build, "x264"),
    }
    if linux {
        build.files(["csrc/capture.c", "csrc/audio.c", "csrc/vaapi.c", "csrc/gl.c"]).define("_GNU_SOURCE", None);
        find(&mut build, "libpipewire-0.3");
        find(&mut build, "libva");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        build.file("csrc/mf.c");
    }
    build.compile("slipnative");
    // The static library above needs these after it on the link line.
    if linux {
        println!("cargo:rustc-link-lib=pipewire-0.3");
    }
    match x264 {
        Some(dir) => {
            println!("cargo:rustc-link-search=native={}", dir.join("lib").display());
            println!("cargo:rustc-link-lib=static=x264");
        }
        None => println!("cargo:rustc-link-lib=x264"),
    }
}
