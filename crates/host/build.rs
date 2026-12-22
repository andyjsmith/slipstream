use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=csrc");
    let mut build = cc::Build::new();
    // The colour conversion relies on the compiler to vectorise it, which GCC does fully only at level 3.
    build.file("csrc/encode.c").opt_level(3);
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-env-changed=X264_DIR");
        let dir = PathBuf::from(std::env::var("X264_DIR").expect("X264_DIR: where the Windows build of x264 is"));
        build.include(dir.join("include")).compile("slipnative");
        println!("cargo:rustc-link-search=native={}", dir.join("lib").display());
        println!("cargo:rustc-link-lib=static=x264");
        return;
    }
    build.files(["csrc/capture.c", "csrc/audio.c"]).define("_GNU_SOURCE", None);
    for lib in ["libpipewire-0.3", "x264"] {
        let lib = pkg_config::probe_library(lib).unwrap_or_else(|e| panic!("{e}"));
        build.includes(lib.include_paths).flag_if_supported("-Wno-missing-field-initializers")
            .flag_if_supported("-Wno-unused-parameter");
    }
    build.compile("slipnative");
    // The static library above needs these after it on the link line.
    println!("cargo:rustc-link-lib=pipewire-0.3");
    println!("cargo:rustc-link-lib=x264");
}
