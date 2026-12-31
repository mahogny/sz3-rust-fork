//! Programs linked to libSZ3c look for it by the name stored in it, which on macOS defaults to the
//! path in cargo's target directory.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_VENDOR").as_deref() == Ok("apple") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/libSZ3c.dylib");
    }
}
