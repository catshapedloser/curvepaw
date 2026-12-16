fn main() {
    println!("cargo:rerun-if-changed=assets/app.res");
    println!("cargo:rerun-if-changed=src/capture.c");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    // Icon and version details for the .exe. Made from app.rc with `zig rc`.
    println!("cargo:rustc-link-arg-bins={}/assets/app.res", std::env::var("CARGO_MANIFEST_DIR").unwrap());
    // Reading the screen is plain C against Windows' own graphics libraries.
    cc::Build::new().file("src/capture.c").opt_level(2).compile("capture");
    println!("cargo:rustc-link-lib=d3d11");
    println!("cargo:rustc-link-lib=dxgi");
}
