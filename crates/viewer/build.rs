//! Builds the FFmpeg part of the viewer. Windows decodes with what comes with the system instead, but wants an icon.

fn main() {
    println!("cargo:rerun-if-changed=csrc");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=viewer.rc");
        embed_resource::compile("viewer.rc", embed_resource::NONE).manifest_optional().expect("the icon");
        return;
    }
    // Set for releases, whose FFmpeg is small, static and has only this one decoder.
    println!("cargo:rerun-if-env-changed=SLIP_STATIC_FFMPEG");
    let fixed = std::env::var_os("SLIP_STATIC_FFMPEG").is_some();
    let lib = pkg_config::Config::new().statik(fixed).cargo_metadata(false).probe("libavcodec").expect("FFmpeg's libavcodec");
    cc::Build::new().file("csrc/decode.c").includes(&lib.include_paths).compile("slipdecode");
    // The library above needs these after it on the link line.
    pkg_config::Config::new().statik(fixed).probe("libavcodec").expect("FFmpeg's libavcodec");
    pkg_config::Config::new().statik(fixed).probe("libavutil").expect("FFmpeg's libavutil");
}
