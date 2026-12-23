//! Gives the Windows program its icon.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=viewer.rc");
        // The resource file only names the icon, so a new one would go unnoticed.
        println!("cargo::rerun-if-changed=../../packaging/icon.ico");
        embed_resource::compile("viewer.rc", embed_resource::NONE).manifest_optional().expect("the icon");
    }
}
