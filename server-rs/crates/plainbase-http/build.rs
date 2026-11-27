use std::{env, error::Error, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-env-changed=PLAINBASE_FRONTEND_DIST");
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("Cargo did not set OUT_DIR")?);
    fs::write(
        output.join("frontend_files.rs"),
        "pub static EMBEDDED_FRONTEND_FILES: &[(&str, &[u8])] = &[];\n",
    )?;
    Ok(())
}
