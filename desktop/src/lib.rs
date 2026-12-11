//! The app: a main window on the backend's own page, and a settings window that is also the status,
//! error and first-run page and the only window with IPC. The decisions live in `local` and
//! `settings`; this module wires them to Tauri.

pub mod local;
pub mod settings;

use std::env;
use std::ffi::{OsString, c_int};
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;

use plainbase_config::InvocationInputs;
use serde::Serialize;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use tauri::menu::{Menu, MenuEvent, MenuItem, MenuItemKind};
use tauri::webview::{DownloadEvent, NewWindowResponse, PageLoadEvent, PermissionResponse};
use tauri::{
    AppHandle, Manager, RunEvent, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Wry,
};

use local::{ChildSpec, Local, Nav, Outcome, Slot, Start, lock};

const MAIN: &str = "main";
const SETTINGS: &str = "settings";
const SETTINGS_ITEM: &str = "settings";
const RELOAD_ITEM: &str = "reload";

/// `eprintln!` panics when stderr is a closed pipe, and a panic in a Tauri callback aborts the app
/// before it can stop the server it started.
macro_rules! log {
    ($($arg:tt)*) => {{
        let _ = writeln!(io::stderr(), $($arg)*);
    }};
}

/// How the process was launched, so the server it starts sees the same environment and directory.
struct Launch {
    inputs: InvocationInputs,
    vars: Vec<(OsString, OsString)>,
    /// The bundled `plainbase`, beside this executable.
    binary: PathBuf,
}

impl Launch {
    fn capture() -> io::Result<Self> {
        let exe = env::current_exe()?;
        let directory = exe.parent().ok_or_else(|| {
            io::Error::other(format!("{} has no parent directory", exe.display()))
        })?;
        Ok(Self {
            inputs: InvocationInputs::capture()?,
            vars: env::vars_os().collect(),
            binary: directory.join("plainbase"),
        })
    }

    fn spec(&self, local: &Local) -> ChildSpec {
        ChildSpec {
            binary: self.binary.clone(),
            vars: self.vars.clone(),
            cwd: self.inputs.cwd().to_owned(),
            host: local.host.clone(),
            port: local.port,
        }
    }
}

/// The settings page's mode.
#[derive(Clone, Default, Serialize)]
#[serde(tag = "mode", rename_all = "kebab-case")]
enum Page {
    #[default]
    Starting,
    FirstRun,
    Error {
        message: String,
        stderr: String,
    },
    Idle,
}

struct Shell {
    launch: Result<Launch, String>,
    slot: Slot,
    quitting: AtomicBool,
    relaunch: AtomicBool,
    signalled: Arc<AtomicBool>,
    target: OnceLock<Url>,
    page: Mutex<Page>,
}

/// Everything the settings page shows.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct View {
    #[serde(flatten)]
    page: Page,
    remote_url: String,
    settings_path: String,
    config_path: String,
}

pub fn run() {
    let launch = Launch::capture()
        .map_err(|error| format!("Cannot read how Plainbase was launched: {error}"));
    let built = tauri::Builder::default()
        .manage(Shell {
            launch,
            slot: Slot::default(),
            quitting: AtomicBool::new(false),
            relaunch: AtomicBool::new(false),
            signalled: Arc::default(),
            target: OnceLock::new(),
            page: Mutex::default(),
        })
        .menu(menu)
        .on_menu_event(on_menu)
        .invoke_handler(tauri::generate_handler![
            settings_state,
            save_remote_url,
            choose_content_dir,
            retry
        ])
        .setup(|app| {
            let app = app.handle().clone();
            let handle = app.clone();
            // Before the start thread exists, so no server starts while a signal could still end the app.
            on_termination(&app.state::<Shell>().signalled, move || handle.exit(0))?;
            thread::Builder::new()
                .name("start".to_owned())
                .spawn(move || start(&app))?;
            Ok(())
        })
        .build(tauri::generate_context!());
    match built {
        Ok(app) => app.run(on_event),
        Err(error) => {
            log!("Plainbase cannot start: {error}");
            process::exit(1);
        }
    }
}

/// Decides this launch, then shows the target or the settings page in the mode the decision needs.
/// No window exists before this, so a remote or attach launch never shows settings.
fn start(app: &AppHandle) {
    let shell = app.state::<Shell>();
    let remote = match settings_path(app).and_then(|path| settings::remote_url(&path)) {
        Ok(remote) => remote,
        Err(message) => return show_error(app, message, String::new()),
    };
    // Only the local branches need the launch, and a remote never calls `load`, so a failed capture
    // cannot block a remote.
    let launch = shell.launch.as_ref();
    let decision = local::plan_start(
        remote,
        || {
            let launch = launch.map_err(Clone::clone)?;
            launch.inputs.load().map_err(|error| error.to_string())
        },
        |config| launch.is_ok_and(|launch| local::needs_first_run(&launch.inputs, config)),
        local::healthz,
    );
    match decision {
        Start::Remote(url) => show_target(app, url),
        Start::Attach(local) => show_target(app, local.url),
        Start::FirstRun => show_settings(app, Some(Page::FirstRun)),
        Start::Error(message) => show_error(app, message, String::new()),
        Start::Spawn(local) => {
            let launch = match launch {
                Ok(launch) => launch,
                Err(message) => return show_error(app, message.clone(), String::new()),
            };
            let spawned = local::spawn_and_wait(
                &launch.spec(&local),
                &local,
                &shell.slot,
                &shell.quitting,
                |_| show_settings(app, Some(Page::Starting)),
            );
            match spawned {
                Ok(Outcome::Spawned) => show_target(app, local.url),
                Ok(Outcome::Quit) => {}
                Err(failure) => show_error(app, failure.message, failure.stderr),
            }
        }
    }
}

/// Shows the main window on the target, and only then closes settings: closing the last window quits.
fn show_target(app: &AppHandle, url: Url) {
    let shell = app.state::<Shell>();
    let target = shell.target.get_or_init(|| url);
    *lock(&shell.page) = Page::Idle;
    if app.get_webview_window(MAIN).is_none()
        && let Err(error) = main_window(app, target.clone())
    {
        return show_error(app, format!("Cannot open {target}: {error}"), String::new());
    }
    if let Some(settings) = app.get_webview_window(SETTINGS)
        && let Err(error) = settings.close()
    {
        log!("cannot close the settings window: {error}");
    }
}

fn main_window(app: &AppHandle, target: Url) -> tauri::Result<WebviewWindow> {
    let (navigating, opening, downloading) = (target.clone(), target.clone(), target.clone());
    WebviewWindowBuilder::new(app, MAIN, WebviewUrl::External(target))
        .title("Plainbase")
        .inner_size(1280.0, 860.0)
        .on_navigation(move |url| match local::navigation(&navigating, url) {
            Nav::Allow => true,
            Nav::External => {
                open_external(url);
                false
            }
            Nav::Deny => false,
        })
        // A same-origin `target=_blank` goes to the browser too: the app has one main window.
        .on_new_window(move |url, _| {
            if local::navigation(&opening, &url) != Nav::Deny {
                open_external(&url);
            }
            NewWindowResponse::Deny
        })
        .on_download(move |_, event| match event {
            DownloadEvent::Requested { url, .. } => local::download_allowed(&downloading, &url),
            _ => true,
        })
        .on_page_load(|_, payload| {
            if payload.event() == PageLoadEvent::Finished {
                log!("{}", local::loaded_line(payload.url()));
            }
        })
        // Without a handler, wry grants camera and microphone requests without WebKit's prompt.
        .on_permission_request(|_, _| PermissionResponse::Deny)
        .build()
}

/// Opens an http(s) URL in the default browser, waiting on `open` off the main thread to reap it.
/// Any other scheme is dropped: a same-origin `blob:` URL passes `navigation`.
fn open_external(url: &Url) {
    if !local::is_web(url) {
        return;
    }
    let url = url.to_string();
    let spawned = thread::Builder::new()
        .name("open".to_owned())
        .spawn(move || {
            let opened = Command::new("/usr/bin/open")
                .arg(url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            match opened {
                Ok(status) if !status.success() => log!("open exited with {status}"),
                Err(error) => log!("cannot run open: {error}"),
                Ok(_) => {}
            }
        });
    if let Err(error) = spawned {
        log!("cannot open a link: {error}");
    }
}

/// Opens or focuses the settings window, first switching it to `page` when one is given.
fn show_settings(app: &AppHandle, page: Option<Page>) {
    let switched = page.is_some();
    if let Some(page) = page {
        *lock(&app.state::<Shell>().page) = page;
    }
    let shown = match app.get_webview_window(SETTINGS) {
        Some(window) if switched => window.reload().and_then(|()| window.set_focus()),
        Some(window) => window.set_focus(),
        None => WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App("settings.html".into()))
            .title("Plainbase Settings")
            .inner_size(560.0, 640.0)
            .on_permission_request(|_, _| PermissionResponse::Deny)
            .build()
            .map(drop),
    };
    if let Err(error) = shown {
        log!("cannot show the settings window: {error}");
    }
}

fn show_error(app: &AppHandle, message: String, stderr: String) {
    show_settings(app, Some(Page::Error { message, stderr }));
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::default(app)?;
    let submenus = menu.items()?;
    if let Some(app_menu) = submenus.first().and_then(MenuItemKind::as_submenu) {
        let settings =
            MenuItem::with_id(app, SETTINGS_ITEM, "Settings...", true, Some("CmdOrCtrl+,"))?;
        app_menu.insert(&settings, 2)?;
    }
    let view = submenus
        .iter()
        .filter_map(MenuItemKind::as_submenu)
        .find(|submenu| submenu.text().is_ok_and(|text| text == "View"));
    if let Some(view) = view {
        let reload = MenuItem::with_id(app, RELOAD_ITEM, "Reload", true, Some("CmdOrCtrl+R"))?;
        view.insert(&reload, 0)?;
    }
    Ok(menu)
}

fn on_menu(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        SETTINGS_ITEM => show_settings(app, None),
        RELOAD_ITEM => reload(app),
        _ => {}
    }
}

/// Reloads the main window, or sends it back to the target once it has left the target's origin.
/// Without a main window, shows the target again, or reloads settings when there is no target yet.
fn reload(app: &AppHandle) {
    let shell = app.state::<Shell>();
    let reloaded = match (shell.target.get(), app.get_webview_window(MAIN)) {
        (Some(target), Some(main)) => match main.url() {
            Ok(url) if local::navigation(target, &url) == Nav::Allow => main.reload(),
            _ => main.navigate(target.clone()),
        },
        (Some(target), None) => {
            show_target(app, target.clone());
            Ok(())
        }
        (None, _) => app
            .get_webview_window(SETTINGS)
            .map_or(Ok(()), |settings| settings.reload()),
    };
    if let Err(error) = reloaded {
        log!("cannot reload: {error}");
    }
}

#[tauri::command]
async fn settings_state(app: AppHandle) -> View {
    let shell = app.state::<Shell>();
    let path = settings_path(&app);
    // A stored value that cannot be read shows as empty; the start already reported it.
    let remote_url = path
        .as_deref()
        .ok()
        .and_then(|path| settings::remote_url(path).ok().flatten())
        .map(String::from)
        .unwrap_or_default();
    let config_path = shell
        .launch
        .as_ref()
        .ok()
        .and_then(|launch| local::operator_file(&launch.inputs));
    View {
        page: lock(&shell.page).clone(),
        remote_url,
        settings_path: path
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
        config_path: config_path
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
    }
}

#[tauri::command]
async fn save_remote_url(app: AppHandle, url: String) -> Result<(), String> {
    settings::save_remote_url(&settings_path(&app)?, &url)?;
    relaunch(&app);
    Ok(())
}

#[tauri::command]
async fn choose_content_dir(app: AppHandle) -> Result<(), String> {
    let picked = tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Choose your documents folder")
            .set_can_create_directories(true)
            .pick_folder()
    })
    .await
    .map_err(|error| error.to_string())?;
    let Some(pick) = picked else {
        return Ok(());
    };
    let shell = app.state::<Shell>();
    let launch = shell.launch.as_ref().map_err(Clone::clone)?;
    local::create_operator_config(&launch.inputs, &pick)?;
    relaunch(&app);
    Ok(())
}

#[tauri::command]
async fn retry(app: AppHandle) {
    relaunch(&app);
}

/// Quits through the ordinary exit path, whose handler starts a new process once the server stopped.
fn relaunch(app: &AppHandle) {
    app.state::<Shell>().relaunch.store(true, Ordering::SeqCst);
    app.exit(0);
}

/// The relaunch decision: a restart was asked for and no signal arrived before this read, in either order.
fn respawns(relaunch: &AtomicBool, signalled: &AtomicBool) -> bool {
    relaunch.load(Ordering::SeqCst) && !signalled.load(Ordering::SeqCst)
}

const TERMINATION: [c_int; 3] = [SIGTERM, SIGINT, SIGHUP];

/// Sets `signalled` the moment a SIGTERM, SIGINT or SIGHUP arrives, and runs `quit` for the first one
/// on a thread of its own, absorbing later ones, so a signal quits through the same exit path as Cmd+Q
/// instead of ending the app at once.
pub fn on_termination(
    signalled: &Arc<AtomicBool>,
    quit: impl FnOnce() + Send + 'static,
) -> io::Result<()> {
    // Set in the handler itself, so the relaunch decision sees a signal the thread has not handled yet.
    // Registered first: a signal's actions run in registration order, so each delivery stores the
    // latch before it wakes the thread below. Both registrations reach signal-hook-registry, whose
    // `register` documents that a signal's actions "are called, in the order of registration".
    for signal in TERMINATION {
        signal_hook::flag::register(signal, Arc::clone(signalled))?;
    }
    let mut signals = Signals::new(TERMINATION)?;
    // A signal between the two registrations set the latch but woke no one.
    let pending = signalled.load(Ordering::SeqCst);
    thread::Builder::new()
        .name("signals".to_owned())
        .spawn(move || {
            let mut quit = Some(quit);
            if pending && let Some(quit) = quit.take() {
                quit();
            }
            for _ in signals.forever() {
                if let Some(quit) = quit.take() {
                    quit();
                }
            }
        })
        .map(drop)
}

fn settings_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|directory| directory.join("settings.json"))
        .map_err(|error| format!("Cannot find the settings folder: {error}"))
}

/// Every quit path reaches `Exit`, so the started server stops here; `ExitRequested` stays Tauri's.
fn on_event(app: &AppHandle, event: RunEvent) {
    if !matches!(event, RunEvent::Exit) {
        return;
    }
    // Hidden first, since a graceful server stop takes seconds.
    for window in app.webview_windows().into_values() {
        let _ = window.hide();
    }
    let shell = app.state::<Shell>();
    local::shutdown(&shell.slot, &shell.quitting);
    if respawns(&shell.relaunch, &shell.signalled)
        && let Err(error) = respawn()
    {
        log!("cannot relaunch Plainbase: {error}");
    }
}

/// Starts this executable again with this process's environment and directory, in its own process
/// group. Not `request_restart`, which relaunches a bundle without the launch environment.
fn respawn() -> io::Result<()> {
    Command::new(env::current_exe()?)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn view(page: Page) -> serde_json::Value {
        serde_json::to_value(View {
            page,
            remote_url: "https://docs.example.com/".to_owned(),
            settings_path: "/s/settings.json".to_owned(),
            config_path: "/d/plainbase.toml".to_owned(),
        })
        .unwrap()
    }

    #[test]
    fn the_view_has_the_shape_settings_js_reads() {
        let paths = |mode: &str| {
            json!({
                "mode": mode,
                "remoteUrl": "https://docs.example.com/",
                "settingsPath": "/s/settings.json",
                "configPath": "/d/plainbase.toml",
            })
        };
        assert_eq!(view(Page::Starting), paths("starting"));
        assert_eq!(view(Page::FirstRun), paths("first-run"));
        assert_eq!(view(Page::Idle), paths("idle"));
        let mut error = paths("error");
        error["message"] = json!("Port 4321 is held");
        error["stderr"] = json!("bind: address in use");
        assert_eq!(
            view(Page::Error {
                message: "Port 4321 is held".to_owned(),
                stderr: "bind: address in use".to_owned(),
            }),
            error
        );
    }

    #[test]
    fn a_signal_stops_a_relaunch() {
        let (relaunch, signalled) = (AtomicBool::new(false), AtomicBool::new(false));
        assert!(!respawns(&relaunch, &signalled));
        relaunch.store(true, Ordering::SeqCst);
        assert!(respawns(&relaunch, &signalled));
        signalled.store(true, Ordering::SeqCst);
        assert!(
            !respawns(&relaunch, &signalled),
            "signal after the restart request"
        );
    }
}
