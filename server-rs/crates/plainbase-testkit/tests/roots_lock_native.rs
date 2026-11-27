//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/cli/RootsLockNativeTest.kt`.
//!
//! Both the read and the gate for a topology mutation belong inside the roots lock.
//! Two adds can be valid against the same initial config and still be invalid together:
//! `/outer` and `/outer/inner` have different names, so a second check of the name alone
//! lets both through. A fresh read avoids losing the first write, but only checking the
//! merged candidate under the lock prevents it from breaking the next boot.

use std::collections::BTreeSet;
use std::error::Error;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::thread;
use std::time::{Duration, Instant};

use indexmap::IndexMap;
use plainbase_cli::boot_gate_for;
use plainbase_cli::cli::RootCommand;
use plainbase_config::{InvocationInputs, PlainbaseConfig, RootsOrigin};
use plainbase_fs::{DataDirLock, Marker, close_file};
use tempfile::TempDir;

#[path = "support/command.rs"]
pub mod command;
use command::NativeCommandOutputCapture;

const README: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/roots_lock_native/readme.md"
));
const MANAGED_ROOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/roots_lock_native/managed_root.toml"
));

#[derive(Debug)]
struct World {
    base: TempDir,
    data: PathBuf,
    env: IndexMap<String, String>,
}

impl World {
    fn new() -> io::Result<Self> {
        let base = tempfile::Builder::new().prefix("pb-roots-lock").tempdir()?;
        let data = base.path().join("data");
        let content = base.path().join("content");
        fs::create_dir(&data)?;
        fs::create_dir(&content)?;
        write_fixture(&content.join("readme.md"), README)?;
        let env = IndexMap::from([
            ("DATA_DIR".into(), data.display().to_string()),
            ("CONTENT_DIR".into(), content.display().to_string()),
        ]);
        Ok(Self { base, data, env })
    }

    fn roots_conf(&self) -> PathBuf {
        self.data.join(PlainbaseConfig::MANAGED_ROOTS_FILE)
    }

    fn config(&self) -> Result<PlainbaseConfig, Box<dyn Error + Send + Sync>> {
        Ok(InvocationInputs::capture_for(self.env.clone())?.load()?)
    }

    fn directory(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.base.path().join(name);
        fs::create_dir(&path)?;
        Ok(path)
    }

    fn run(&self, args: &[&str], capture: &NativeCommandOutputCapture) -> i32 {
        let args: Vec<_> = args.iter().map(OsString::from).collect();
        RootCommand::run(&args, self.env.clone(), &capture.current())
    }

    fn concurrently(&self, tasks: [&[&str]; 2], capture: &NativeCommandOutputCapture) -> [i32; 2] {
        let start = Barrier::new(tasks.len());
        let dispatcher = tracing::dispatcher::get_default(Clone::clone);
        thread::scope(|scope| {
            let workers = tasks.map(|args| {
                let start = &start;
                let dispatcher = &dispatcher;
                scope.spawn(move || {
                    start.wait();
                    tracing::dispatcher::with_default(dispatcher, || self.run(args, capture))
                })
            });
            workers.map(|worker| worker.join().expect("root command worker panicked"))
        })
    }
}

fn write_fixture(path: &Path, text: &str) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(text.as_bytes());
    let closed = close_file(file);
    written.and(closed)
}

fn assert_final_config_boots(world: &World) {
    let gate = boot_gate_for(&world.config().unwrap()).unwrap();
    assert!(
        gate.refusals.is_empty(),
        "the final config does not boot: {:?}",
        gate.refusals
    );
}

// Seed the managed root directly so arranging the race does not exercise the command.
fn seed_managed_root(world: &World, name: &str, path: &Path) -> io::Result<()> {
    assert_eq!(MANAGED_ROOT.matches("__ROOT_NAME__").count(), 1);
    assert_eq!(MANAGED_ROOT.matches("__ROOT_PATH__").count(), 1);
    let path = serde_json::to_string(path)?;
    let text = MANAGED_ROOT
        .replace("__ROOT_NAME__", name)
        .replace("__ROOT_PATH__", &path);
    write_fixture(&world.roots_conf(), &text)
}

#[test]
fn add_add_of_two_roots_whose_paths_nest_one_wins_one_is_refused_and_the_surviving_config_boots() {
    let world = World::new().unwrap();
    let outer = world.directory("outer").unwrap();
    let inner = outer.join("inner");
    fs::create_dir_all(&inner).unwrap();

    let mut exits = world.concurrently(
        [
            &["add", "outer", outer.to_str().unwrap()],
            &["add", "inner", inner.to_str().unwrap()],
        ],
        &NativeCommandOutputCapture::default(),
    );
    exits.sort_unstable();
    assert_eq!(exits, [0, 1], "exactly one add must win");
    assert_final_config_boots(&world);
    assert_eq!(world.config().unwrap().roots.extras().count(), 1);
}

#[test]
fn add_add_of_non_conflicting_roots_both_succeed_and_neither_update_is_lost() {
    let world = World::new().unwrap();
    let alpha = world.directory("alpha").unwrap();
    let beta = world.directory("beta").unwrap();

    // Provisioning scripts can add independent roots in parallel. The bounded lock wait
    // lets both commands finish, and each must read the file it is actually updating.
    let exits = world.concurrently(
        [
            &["add", "alpha", alpha.to_str().unwrap()],
            &["add", "beta", beta.to_str().unwrap()],
        ],
        &NativeCommandOutputCapture::default(),
    );
    assert_eq!(exits, [0, 0]);
    let config = world.config().unwrap();
    let names: BTreeSet<_> = config
        .roots
        .extras()
        .map(|root| root.name.value())
        .collect();
    assert_eq!(
        names,
        BTreeSet::from(["alpha", "beta"]),
        "an update was lost"
    );
    assert_final_config_boots(&world);
}

#[test]
fn add_remove_on_the_same_root_leaves_a_bootable_config_and_roots_conf_is_parseable_or_absent_never_a_truncated_husk()
 {
    let world = World::new().unwrap();
    let notes = world.directory("notes").unwrap();
    seed_managed_root(&world, "notes", &notes).unwrap();
    let other = world.directory("other").unwrap();

    world.concurrently(
        [
            &["add", "other", other.to_str().unwrap()],
            &["remove", "notes"],
        ],
        &NativeCommandOutputCapture::default(),
    );

    // Either order is legal. In both orders, any surviving file must be whole.
    assert_final_config_boots(&world);
    let managed = world.roots_conf();
    if managed.try_exists().unwrap() {
        assert!(fs::metadata(managed).unwrap().len() > 0, "empty roots file");
    }
}

#[test]
fn remove_remove_of_the_same_root_one_succeeds_one_reports_no_such_root_and_the_file_is_gone() {
    let world = World::new().unwrap();
    let notes = world.directory("notes").unwrap();
    seed_managed_root(&world, "notes", &notes).unwrap();

    let mut exits = world.concurrently(
        [&["remove", "notes"], &["remove", "notes"]],
        &NativeCommandOutputCapture::default(),
    );
    exits.sort_unstable();
    assert_eq!(exits, [0, 1], "one remove must win");
    assert!(!world.roots_conf().try_exists().unwrap());
    assert_eq!(
        world.config().unwrap().roots.origin,
        RootsOrigin::Synthesized
    );
    assert_final_config_boots(&world);
}

#[test]
fn the_roots_lock_is_a_different_lock_from_the_data_dir_lock_staging_a_topology_change_while_the_server_runs_is_the_point()
 {
    let world = World::new().unwrap();
    // Operators must be able to stage changes before restarting the server, which
    // holds the data-directory lock for its lifetime.
    let server_lock = DataDirLock::try_acquire(&world.data, Marker::DataDir)
        .unwrap()
        .expect("the data-directory lock must be acquirable");
    let notes = world.directory("notes").unwrap();
    assert_eq!(
        world.run(
            &["add", "notes", notes.to_str().unwrap()],
            &NativeCommandOutputCapture::default(),
        ),
        0,
        "root add must work while the data-directory lock is held"
    );
    server_lock.release().unwrap();
    assert!(
        world
            .data
            .join(Marker::Roots.file_name())
            .try_exists()
            .unwrap()
    );
}

#[test]
fn a_held_roots_lock_is_bounded_waited_then_refused_not_a_bare_immediate_failure() {
    let world = World::new().unwrap();
    let held = DataDirLock::try_acquire(&world.data, Marker::Roots)
        .unwrap()
        .expect("the roots lock must be acquirable");
    let notes = world.directory("notes").unwrap();
    let started = Instant::now();
    let exit = world.run(
        &["add", "notes", notes.to_str().unwrap()],
        &NativeCommandOutputCapture::default(),
    );
    let elapsed = started.elapsed();

    assert_eq!(exit, 1, "a contended lock must refuse the add");
    assert!(elapsed >= Duration::from_secs(1), "waited only {elapsed:?}");
    assert!(!world.roots_conf().try_exists().unwrap());
    held.release().unwrap();
}
