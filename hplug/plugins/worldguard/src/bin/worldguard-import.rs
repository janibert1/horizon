//! Read-only Paper regions converter. Run with --no-default-features to avoid the game build.
fn main() {
    if let Err(e) = run() {
        eprintln!("worldguard-import: {e}");
        std::process::exit(1);
    }
}
fn run() -> Result<(), String> {
    let a: Vec<_> = std::env::args_os().skip(1).collect();
    if a.len() != 2 {
        return Err(
            "usage: worldguard-import <Paper WorldGuard/worlds> <output regions.json>".into(),
        );
    }
    let root = std::path::Path::new(&a[0]);
    let dest = std::path::Path::new(&a[1]);
    if dest.exists() {
        return Err("Output exists; choose a new path to preserve existing data".into());
    }
    let store = hplug_plugin_worldguard::regions::import_directory(root)?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .map_err(|e| e.to_string())?;
    use std::io::Write;
    file.write_all(&serde_json::to_vec_pretty(&store).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    for (world, regions) in &store.worlds {
        println!("{world}: {} regions", regions.regions.len());
    }
    Ok(())
}
