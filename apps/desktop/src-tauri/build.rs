fn main() {
    // Linux packages (.deb, AppImage) install the binary in usr/bin and the bundled native
    // libraries in usr/lib/<productName>/native/lib (Tauri's resource folder), so the binary
    // looks there first. Windows keeps its DLLs next to the executable and needs nothing here.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN/../lib/Solvor GIS/native/lib");
    }
    tauri_build::build()
}
