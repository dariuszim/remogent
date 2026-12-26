//! The Windows program's icon, version details and manifest: modern controls, sharp text, no console after a double click.
fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-changed=assets/latchbell.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/latchbell.ico").set_manifest_file("app.manifest");
        r.set("ProductName", "Latchbell").set("FileDescription", "Latchbell").set("CompanyName", "Latchbell (open source)").set("LegalCopyright", "MIT License");
        r.compile().unwrap();
    }
}
