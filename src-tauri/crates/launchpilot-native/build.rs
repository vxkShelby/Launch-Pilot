//! Icon and version info of the exe: Explorer, the shortcuts and the entry in
//! "Installed apps" show the icon of the file itself.

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=../../icons/icon.ico");
    // Without this the exe needs VCRUNTIME140.dll, which a clean Windows lacks.
    // tauri-build does the same for the web app.
    static_vcruntime::metabuild();
    let name = if std::env::var_os("CARGO_FEATURE_REAL_APP").is_some() {
        "LaunchPilot"
    } else {
        "LaunchPilot (native preview)"
    };
    // File and product version come from Cargo.toml.
    tauri_winres::WindowsResource::new()
        .set_icon("../../icons/icon.ico")
        .set("ProductName", name)
        .set("FileDescription", name)
        .compile()
}
