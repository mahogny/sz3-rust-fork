//! Programs linked to libSZ3c look for it by the name stored in it, which on macOS defaults to the
//! path in cargo's target directory, and on ELF systems to the path it was linked by.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") == "linux" {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libSZ3c.so");
    }
    if var("CARGO_CFG_TARGET_VENDOR") == "apple" {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/libSZ3c.dylib");
    }
}
