//! Gives the Linux library a name of its own, so that programs do not remember the folder it was in when they were built.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libslipstream.so");
    }
}
