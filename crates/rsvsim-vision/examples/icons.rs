//! Write the packaging icons to `assets/icons/` from the indigo logos:
//! `cargo run -p rsvsim-vision --example icons`.

#[path = "../src/icon_files.rs"]
#[allow(dead_code)] // the readers are for the tests
mod icon_files;

fn main() -> Result<(), String> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/icons");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, data) in icon_files::files()? {
        let p = dir.join(name);
        std::fs::write(&p, &data)
            .map_err(|e| format!("{}: {e}", p.display()))?;
        println!("wrote {} ({} bytes)", p.display(), data.len());
    }
    Ok(())
}
