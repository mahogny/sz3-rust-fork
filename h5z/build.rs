//! The plugin's HDF5 symbols come from the process that loads it. ELF linkers leave them undefined
//! by default; Apple's has to be told. The library is also given a name of its own, which programs
//! that link to it record, in place of its path in cargo's target directory.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_VENDOR").as_deref() == Ok("apple") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-undefined,dynamic_lookup");
        println!("cargo:rustc-cdylib-link-arg=-Wl,-install_name,@rpath/libhdf5sz3.dylib");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-cdylib-link-arg=-Wl,-soname,libhdf5sz3.so");
    }
}
