#[cfg(target_os = "windows")]
include!("src/shared/resources.rs");

#[cfg(target_os = "windows")]
fn main() {
    winres::WindowsResource::new()
        .set_icon_with_id("resources/win/cefsimple.ico", &IDI_CEFSIMPLE.to_string())
        .set_icon_with_id("resources/win/small.ico", &IDI_SMALL.to_string())
        .compile()
        .unwrap();

    // `oxyd` declares `crate-type = ["cdylib"]`, so Cargo does not apply
    // `winres`'s `rustc-link-lib` to the standalone `oxyd` binary.
    let resource_lib = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap())
        .join("resource.lib");
    println!("cargo:rustc-link-arg-bin=oxyd={}", resource_lib.display());
    println!("cargo:rerun-if-changed=resources/win/cefsimple.ico");
    println!("cargo:rerun-if-changed=resources/win/small.ico");
}

#[cfg(not(target_os = "windows"))]
fn main() {}
