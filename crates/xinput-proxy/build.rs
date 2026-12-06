fn main() {
    // Ordinal exports (100-104, 108) need a module-definition file.
    let def = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("xinput1_4.def");
    println!("cargo:rustc-cdylib-link-arg=/DEF:{}", def.display());
    println!("cargo:rerun-if-changed=xinput1_4.def");
}
