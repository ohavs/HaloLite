// Compiles the Slint UI (Windows 11 "fluent" style) and embeds the app icon and
// version info in HaloLite.exe.
fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI failed to compile");

    println!("cargo:rerun-if-changed=assets/halolite.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon_with_id("assets/halolite.ico", "1")
            .set("ProductName", "HaloLite")
            .set("FileDescription", "HaloLite - wireless device batteries")
            .set("CompanyName", "ohavs");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icon not embedded: {e}");
        }
    }
}
