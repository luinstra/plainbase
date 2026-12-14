use std::{env, error::Error, fs, path::PathBuf};

#[path = "frontend_table.rs"]
mod frontend_table;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=PLAINBASE_FRONTEND_DIST");
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("Cargo did not set OUT_DIR")?);
    let dist = env::var_os("PLAINBASE_FRONTEND_DIST").map(PathBuf::from);
    if let Some(dist) = &dist {
        println!("cargo:rerun-if-changed={}", dist.display());
    }
    fs::write(
        output.join("frontend_files.rs"),
        frontend_table::generate_frontend_table(dist.as_deref())?,
    )?;
    Ok(())
}
