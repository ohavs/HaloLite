// Embeds the app icon and version info in HaloLite.exe.
fn main() {
    println!("cargo:rerun-if-changed=assets/halolite.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/halolite.ico")
            .set("ProductName", "HaloLite")
            .set("FileDescription", "HaloLite - wireless device batteries")
            .set("CompanyName", "ohavs");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icon not embedded: {e}");
        }
    }
}
