//! The icon, the version and the manifest, built into both .exe files.

fn main() {
    println!("cargo:rerun-if-changed=app.ico");
    println!("cargo:rerun-if-changed=app.manifest");
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        winresource::WindowsResource::new()
            .set_icon("app.ico")
            .set_manifest_file("app.manifest")
            .set("ProductName", "Noir Receiver")
            // What Task Manager and the firewall prompt call it.
            .set("FileDescription", "Noir Receiver")
            .set("LegalCopyright", "MIT, arsentsn")
            .compile()
            .expect("the Windows resource compiler (windres, or rc.exe with MSVC)");
    }
}
