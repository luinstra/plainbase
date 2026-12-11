//! The app's own settings file. The app reads and writes only `remoteUrl`; every other key keeps its
//! value as written and its place.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde_json::error::Category;
use serde_json::value::{RawValue, to_raw_value};
use tauri::Url;
use tempfile::NamedTempFile;

const REMOTE_URL: &str = "remoteUrl";

/// Every value exactly as the file spells it, in file order.
type Settings = IndexMap<String, Box<RawValue>>;

/// The configured remote, or `None` for local. Only a missing file, an absent key or a blank value is
/// local, as a blank Save is: a malformed file or any other invalid stored value is an error, never a
/// fallback to local.
pub fn remote_url(path: &Path) -> Result<Option<Url>, String> {
    let settings = read(path, path)?;
    let Some(stored) = settings.get(REMOTE_URL) else {
        return Ok(None);
    };
    let text: String = serde_json::from_str(stored.get())
        .map_err(|_| format!("{}: {REMOTE_URL} is not a string", path.display()))?;
    parse_remote_url(&text).map_err(|error| format!("{}: {error}", path.display()))
}

/// Parses a typed remote URL; empty means local.
pub fn parse_remote_url(text: &str) -> Result<Option<Url>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let url = Url::parse(text).map_err(|error| format!("{text} is not a URL ({error})"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(format!("{text} is not an http or https URL with a host"));
    }
    Ok(Some(url))
}

/// Stores `text` as the remote URL, or removes it when empty; every other key keeps its value as
/// written and its place. A malformed file is refused and left as it is.
pub fn save_remote_url(path: &Path, text: &str) -> Result<Option<Url>, String> {
    let url = parse_remote_url(text)?;
    let target = save_target(path)?;
    let mut settings = read(&target, path)?;
    match &url {
        Some(url) => settings.insert(
            REMOTE_URL.to_owned(),
            to_raw_value(url.as_str())
                .map_err(|error| format!("cannot write {}: {error}", path.display()))?,
        ),
        // Not `swap_remove`, which moves the last key into the removed key's place.
        None => settings.shift_remove(REMOTE_URL),
    };
    write(&target, &settings)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    Ok(url)
}

/// The file Save reads and replaces, resolved once. A symlink is followed, so Save writes through to
/// its target instead of replacing the link, and a link retargeted mid-Save never receives data read
/// from its old target.
fn save_target(path: &Path) -> Result<PathBuf, String> {
    if !fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink()) {
        return Ok(path.to_owned());
    }
    fs::canonicalize(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => dangling(path),
        _ => format!("cannot read {}: {error}", path.display()),
    })
}

/// Reads `file`, naming the settings path `shown` in every error.
fn read(file: &Path, shown: &Path) -> Result<Settings, String> {
    // Before opening: opening a pipe waits for a writer, and a device like /dev/zero never ends.
    if fs::metadata(file).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(format!(
            "{} is not a regular file; fix or remove it",
            shown.display()
        ));
    }
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        // A dangling symlink also reads as NotFound; treating it as missing would silently mean local.
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return match fs::symlink_metadata(file) {
                Ok(_) => Err(dangling(shown)),
                Err(_) => Ok(Settings::new()),
            };
        }
        Err(error) => return Err(format!("cannot read {}: {error}", shown.display())),
    };
    serde_json::from_slice(&bytes).map_err(|error| {
        // Well-formed JSON fails as data only when the top level is not an object.
        if error.classify() == Category::Data {
            format!("{} is not a JSON object; fix or remove it", shown.display())
        } else {
            format!(
                "{} is not valid JSON ({error}); fix or remove it",
                shown.display()
            )
        }
    })
}

fn dangling(path: &Path) -> String {
    format!(
        "{} is a symlink to a missing file; fix or remove it",
        path.display()
    )
}

fn write(target: &Path, settings: &Settings) -> io::Result<()> {
    let directory = target
        .parent()
        .ok_or_else(|| io::Error::other("the settings path has no parent directory"))?;
    fs::create_dir_all(directory)?;
    let mut temp = NamedTempFile::new_in(directory)?;
    serde_json::to_writer_pretty(&mut temp, settings)?;
    temp.write_all(b"\n")?;
    temp.as_file().sync_all()?;
    temp.persist(target)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings_path() -> (tempfile::TempDir, std::path::PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp
            .path()
            .join("com.plainbase.desktop")
            .join("settings.json");
        (temp, path)
    }

    fn stored(path: &Path) -> serde_json::Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn a_missing_file_is_local_and_save_creates_it() {
        let (_temp, path) = settings_path();
        assert_eq!(remote_url(&path), Ok(None));
        let url = save_remote_url(&path, " https://docs.example.com ").unwrap();
        assert_eq!(
            url.as_ref().map(Url::as_str),
            Some("https://docs.example.com/")
        );
        assert_eq!(remote_url(&path), Ok(url));
        assert_eq!(
            stored(&path),
            serde_json::json!({"remoteUrl": "https://docs.example.com/"})
        );
    }

    #[test]
    fn save_keeps_unknown_keys() {
        let (_temp, path) = settings_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"later": {"nested": [1, 2]}, "remoteUrl": "http://old.example.com/", "z": true}"#,
        )
        .unwrap();
        save_remote_url(&path, "http://10.0.0.5:8080/").unwrap();
        assert_eq!(
            stored(&path),
            serde_json::json!({"later": {"nested": [1, 2]}, "remoteUrl": "http://10.0.0.5:8080/", "z": true})
        );
        assert_eq!(save_remote_url(&path, ""), Ok(None));
        assert_eq!(
            stored(&path),
            serde_json::json!({"later": {"nested": [1, 2]}, "z": true})
        );
        assert_eq!(remote_url(&path), Ok(None));
    }

    #[test]
    fn save_keeps_the_key_order() {
        let (_temp, path) = settings_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"z": true, "remoteUrl": "http://old.example.com/", "b": 1, "a": 2}"#,
        )
        .unwrap();
        save_remote_url(&path, "https://docs.example.com/").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"z\": true,\n  \"remoteUrl\": \"https://docs.example.com/\",\n  \"b\": 1,\n  \"a\": 2\n}\n"
        );
        save_remote_url(&path, "").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"z\": true,\n  \"b\": 1,\n  \"a\": 2\n}\n"
        );
    }

    #[test]
    fn save_keeps_other_values_as_written() {
        let (_temp, path) = settings_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            r#"{"big": 18446744073709551617, "pi": 3.141592653589793238, "nested": {"b": 1, "a": [1.10, 2]}, "remoteUrl": "http://old.example.com/"}"#,
        )
        .unwrap();
        save_remote_url(&path, "https://docs.example.com/").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"big\": 18446744073709551617,\n  \"pi\": 3.141592653589793238,\n  \"nested\": {\"b\": 1, \"a\": [1.10, 2]},\n  \"remoteUrl\": \"https://docs.example.com/\"\n}\n"
        );
        save_remote_url(&path, "").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\n  \"big\": 18446744073709551617,\n  \"pi\": 3.141592653589793238,\n  \"nested\": {\"b\": 1, \"a\": [1.10, 2]}\n}\n"
        );
    }

    #[test]
    fn a_malformed_file_is_an_error_and_save_leaves_it_alone() {
        let (_temp, path) = settings_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for malformed in [&b"{\"remoteUrl\": "[..], b"[\"https://docs.example.com/\"]"] {
            fs::write(&path, malformed).unwrap();
            let read_error = remote_url(&path).unwrap_err();
            assert!(read_error.contains(path.to_str().unwrap()), "{read_error}");
            let save_error = save_remote_url(&path, "https://docs.example.com/").unwrap_err();
            assert!(save_error.contains(path.to_str().unwrap()), "{save_error}");
            assert_eq!(fs::read(&path).unwrap(), malformed);
        }
    }

    #[test]
    fn a_dangling_symlink_is_an_error_and_save_leaves_it_alone() {
        let (_temp, path) = settings_path();
        let directory = path.parent().unwrap();
        fs::create_dir_all(directory).unwrap();
        let target = directory.join("missing.json");
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let read_error = remote_url(&path).unwrap_err();
        assert!(read_error.contains(path.to_str().unwrap()), "{read_error}");
        let save_error = save_remote_url(&path, "https://docs.example.com/").unwrap_err();
        assert!(save_error.contains(path.to_str().unwrap()), "{save_error}");
        assert_eq!(fs::read_link(&path).unwrap(), target);
        assert!(!target.exists());
    }

    #[test]
    fn anything_but_a_regular_file_is_an_error_and_save_leaves_it_alone() {
        let (_temp, path) = settings_path();
        let directory = path.parent().unwrap();
        fs::create_dir_all(directory).unwrap();
        // A link to a device, and a directory in the file's place.
        std::os::unix::fs::symlink("/dev/null", &path).unwrap();
        let other = directory.join("other.json");
        fs::create_dir(&other).unwrap();
        for path in [&path, &other] {
            let read_error = remote_url(path).unwrap_err();
            assert!(
                read_error.contains(&format!("{} is not a regular file", path.display())),
                "{read_error}"
            );
            let save_error = save_remote_url(path, "https://docs.example.com/").unwrap_err();
            assert!(
                save_error.contains(&format!("{} is not a regular file", path.display())),
                "{save_error}"
            );
        }
        assert_eq!(fs::read_link(&path).unwrap(), Path::new("/dev/null"));
        assert!(other.is_dir());
    }

    #[test]
    fn save_writes_through_a_symlink_and_keeps_it() {
        let (temp, path) = settings_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let target = temp.path().join("dotfiles").join("plainbase.json");
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(
            &target,
            r#"{"remoteUrl": "http://old.example.com/", "z": true}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        save_remote_url(&path, "https://docs.example.com/").unwrap();
        assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
        assert_eq!(fs::read_link(&path).unwrap(), target);
        assert_eq!(
            stored(&target),
            serde_json::json!({"remoteUrl": "https://docs.example.com/", "z": true})
        );
    }

    #[test]
    fn remote_urls_must_be_http_or_https_with_a_host() {
        assert_eq!(parse_remote_url("  "), Ok(None));
        for good in [
            "http://127.0.0.1:8080",
            "https://docs.example.com/base/",
            "http://[::1]:9000/",
        ] {
            assert!(matches!(parse_remote_url(good), Ok(Some(_))), "{good}");
        }
        for bad in [
            "docs.example.com",
            "ftp://docs.example.com/",
            "file:///Users/me/docs",
            "javascript:alert(1)",
            "http://",
            "tauri://localhost",
        ] {
            assert!(parse_remote_url(bad).is_err(), "{bad}");
        }
        let (_temp, path) = settings_path();
        assert!(save_remote_url(&path, "ftp://docs.example.com/").is_err());
        assert!(!path.exists());
    }

    #[test]
    fn an_invalid_stored_remote_url_is_an_error_never_local() {
        let (_temp, path) = settings_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for blank in [r#""""#, r#"" \t ""#] {
            fs::write(&path, format!(r#"{{"remoteUrl": {blank}}}"#)).unwrap();
            assert_eq!(remote_url(&path), Ok(None), "{blank}");
        }
        for value in [
            r#""ftp://docs.example.com/""#,
            "null",
            "5",
            r#"{"url": "https://docs.example.com/"}"#,
        ] {
            fs::write(&path, format!(r#"{{"remoteUrl": {value}}}"#)).unwrap();
            let error = remote_url(&path).unwrap_err();
            assert!(error.contains(path.to_str().unwrap()), "{value}: {error}");
        }
        fs::write(&path, r#"{"remoteUrl": null}"#).unwrap();
        let url = save_remote_url(&path, "https://docs.example.com/").unwrap();
        assert_eq!(
            stored(&path),
            serde_json::json!({"remoteUrl": "https://docs.example.com/"})
        );
        assert_eq!(remote_url(&path), Ok(url));
    }
}
