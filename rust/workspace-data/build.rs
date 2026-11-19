//! Link libproj (shipped with GDAL in the pixi environment) for `crs.rs`.
fn main() {
    for var in ["GDAL_LIB_DIR", "SOLVOR_NATIVE_PREFIX"] {
        println!("cargo:rerun-if-env-changed={var}");
    }
    if let Ok(dir) = std::env::var("GDAL_LIB_DIR") {
        println!("cargo:rustc-link-search=native={dir}");
    } else if let Ok(prefix) = std::env::var("SOLVOR_NATIVE_PREFIX") {
        println!("cargo:rustc-link-search=native={prefix}/lib");
    }
    println!("cargo:rustc-link-lib=proj");
}
