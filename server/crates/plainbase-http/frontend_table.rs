use std::{fmt::Write as _, fs, io, path::Path};

pub fn generate_frontend_table(dist: Option<&Path>) -> io::Result<String> {
    let mut table = String::from("pub static EMBEDDED_FRONTEND_FILES: &[(&str, &[u8])] = &[\n");
    if let Some(dist) = dist {
        let dist = dist.canonicalize()?;
        let mut files = Vec::new();
        collect_files(&dist, &dist, &mut files)?;
        // Directory enumeration order is filesystem-dependent. Keep generated source reproducible.
        files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        for (relative, path) in files {
            writeln!(table, "    ({relative:?}, include_bytes!({path:?})),")
                .expect("writing to a String cannot fail");
        }
    }
    table.push_str("];\n");
    Ok(table)
}

fn collect_files(
    root: &Path,
    directory: &Path,
    files: &mut Vec<(String, String)>,
) -> io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            collect_files(root, &path, files)?;
        } else if kind.is_file() {
            // Bundle keys are relative slash paths. A file name lacking UTF-8 cannot name one.
            let relative = path
                .strip_prefix(root)
                .expect("all entries are under the dist");
            let relative = utf8_path(relative)?.replace(std::path::MAIN_SEPARATOR, "/");
            files.push((relative, utf8_path(&path)?.to_owned()));
        }
    }
    Ok(())
}

fn utf8_path(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Frontend build path is not UTF-8: {}", path.display()),
        )
    })
}
