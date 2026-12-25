//! Windows: put the indigo icon (`assets/icons/rsvsim-vision.ico`, from
//! `cargo run -p rsvsim-vision --example icons`) and version info into
//! `rsvsim-vision.exe`. Elsewhere nothing happens: the macOS `.app` gets its
//! icon from `scripts/macos_app.sh`.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/icons/rsvsim-vision.ico");
    #[cfg(windows)]
    windows(
        "../../assets/icons/rsvsim-vision.ico",
        "rsvsim vision: waveform viewer",
    );
}

/// Without a resource compiler the build still works, just without the icon.
#[cfg(windows)]
fn windows(icon: &str, description: &str) {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon(icon)
        .set("FileDescription", description)
        .set("ProductName", "rSVsim");
    if let Err(e) = res.compile() {
        println!("cargo:warning=no icon in the .exe: {e}");
    }
}
