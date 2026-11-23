// Windows icon and version resource: scripts/build-windows.sh compiles
// packaging/windows/elitemic.rc and passes the .res through ELITEMIC_WIN_RES.
fn main() {
    println!("cargo:rerun-if-env-changed=ELITEMIC_WIN_RES");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        if let Ok(res) = std::env::var("ELITEMIC_WIN_RES") {
            println!("cargo:rerun-if-changed={res}");
            println!("cargo:rustc-link-arg-bins={res}");
        }
    }
}
