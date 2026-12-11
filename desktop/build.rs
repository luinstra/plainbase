const COMMANDS: &[&str] = &[
    "settings_state",
    "save_remote_url",
    "choose_content_dir",
    "retry",
];

fn main() {
    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS));
    if let Err(error) = tauri_build::try_build(attributes) {
        panic!("{error:#}");
    }
}
