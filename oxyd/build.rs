include!("src/shared/resources.rs");

fn main() {
    winres::WindowsResource::new()
        .set_icon_with_id("resources/win/cefsimple.ico", &IDI_CEFSIMPLE.to_string())
        .set_icon_with_id("resources/win/small.ico", &IDI_SMALL.to_string())
        .compile()
        .unwrap();

    println!("cargo:rerun-if-changed=resources/win/cefsimple.ico");
    println!("cargo:rerun-if-changed=resources/win/small.ico");
}
