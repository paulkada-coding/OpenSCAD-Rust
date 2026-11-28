//! Embeds the application icon and Windows version metadata into `app.exe`.

#[cfg(windows)]
const PRODUCT_NAME: &str = "OpenSCAD-Rust";

fn main() {
    #[cfg(windows)]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo:rerun-if-changed=assets/icon.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", PRODUCT_NAME);
        res.set("FileDescription", env!("CARGO_PKG_DESCRIPTION"));
        res.set("OriginalFilename", &format!("{PRODUCT_NAME}.exe"));
        if let Err(err) = res.compile() {
            panic!("failed to compile Windows resources: {err}");
        }
    }
}
