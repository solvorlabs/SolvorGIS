fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }

    // Catalog, tiles and other file-only routes can serve without opening the native GIS stack.
    // Keep those libraries out of the process until an operation actually calls into them.
    println!("cargo:rustc-link-arg-bin=solvor-web-api=delayimp.lib");
    for dll in ["gdal.dll", "proj_9.dll", "cairo.dll", "freetype.dll"] {
        println!("cargo:rustc-link-arg-bin=solvor-web-api=/DELAYLOAD:{dll}");
    }
}
