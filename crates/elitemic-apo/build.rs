// Only the two COM entry points are exported. rustc passes its own .def file, but the zig
// linker used for cross builds ignores it and would export every symbol.
fn main() {
    println!("cargo:rerun-if-changed=exports.def");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let def = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("exports.def");
        println!("cargo:rustc-cdylib-link-arg={}", def.display());
    }
}
