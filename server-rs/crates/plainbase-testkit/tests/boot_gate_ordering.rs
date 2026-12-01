//! Boot retains earlier topology warnings when later roots or Git checks refuse startup.

use std::fs;
use std::io::Write as _;
use std::path::Path;

use indexmap::IndexMap;
use plainbase_cli::{
    BIND_REFUSAL_KINDS, RootGateVerdict, TOPOLOGY_REFUSAL_KINDS, VERDICT_REFUSAL_KINDS,
    boot_gate_for,
};
use plainbase_config::{ConfigBootInspector, ConfigLoader, PlainbaseConfig};
use plainbase_domain::root::{Kind, RootName};
use plainbase_fs::close_file;
use plainbase_testkit::write_page;

const ROOTS_WITH_MISSING: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/boot_gate_ordering/roots-with-missing.toml"
));
const ROOTS_WITHOUT_MISSING: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/boot_gate_ordering/roots-without-missing.toml"
));
const README: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/boot_gate_ordering/readme.md"
));

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn fixture_config(
    base: &Path,
    operator: &str,
    explicit_content_dir: bool,
) -> TestResult<PlainbaseConfig> {
    let data = base.join("data");
    let main = base.join("main");
    let missing = base.join("not-mounted");
    let claimed = base.join("claimed");
    for dir in [&data, &main, &claimed] {
        fs::create_dir(dir)?;
    }
    write_page(&main, "readme.md", README)?;
    let mut operator = operator.to_owned();
    for (marker, path) in [
        ("@MAIN@", main),
        ("@MISSING@", missing),
        ("@CLAIMED@", claimed),
    ] {
        operator = operator.replace(marker, &serde_json::to_string(&path)?);
    }
    let mut file = fs::File::create(data.join("plainbase.toml"))?;
    file.write_all(operator.as_bytes()).and(close_file(file))?;
    let mut environment = IndexMap::from([("DATA_DIR".to_owned(), data.display().to_string())]);
    if explicit_content_dir {
        environment.insert(
            "CONTENT_DIR".to_owned(),
            base.join("ignored").display().to_string(),
        );
    }
    Ok(ConfigLoader::from_env_and_file(&environment, base, base)?)
}

// Serve interleaves warnings and refusals. Replay in rank order lets an operator see a missing
// volume's 503 warning before a later root's Git failure ends boot.
#[test]
fn an_unavailable_root_at_rank_1_precedes_a_refused_root_at_rank_2_so_its_warn_still_prints()
-> TestResult {
    let base = tempfile::Builder::new().prefix("pb-gate-order").tempdir()?;
    let config = fixture_config(base.path(), ROOTS_WITH_MISSING, false)?;
    let gate = boot_gate_for(&config)?;
    assert_eq!(
        gate.verdicts
            .iter()
            .map(RootGateVerdict::root)
            .collect::<Vec<_>>(),
        [
            &RootName::PRIMARY,
            &RootName::require("absent")?,
            &RootName::require("claimed")?
        ],
        "the verdicts must come back in rank order to reproduce the boot output",
    );
    assert!(
        matches!(gate.verdicts[1], RootGateVerdict::Unavailable { .. }),
        "rank 1 is the missing extra: it warns and boot carries on",
    );
    assert!(
        matches!(gate.verdicts[2], RootGateVerdict::Refused { .. }),
        "rank 2 is the bad repo: it exits 1",
    );
    let unavailable = gate
        .verdicts
        .iter()
        .position(|verdict| matches!(verdict, RootGateVerdict::Unavailable { .. }));
    let refused = gate
        .verdicts
        .iter()
        .position(|verdict| matches!(verdict, RootGateVerdict::Refused { .. }));
    assert!(
        unavailable < refused,
        "the refusal jumped ahead of the unavailable warning"
    );
    Ok(())
}

#[test]
fn a_git_gate_refusal_is_not_consumed_by_the_topology_or_bind_stages_so_it_cannot_swallow_the_config_warnings()
-> TestResult {
    let base = tempfile::Builder::new()
        .prefix("pb-gate-order-stages")
        .tempdir()?;
    // An explicit CONTENT_DIR with declared roots supplies the warning between topology and bind.
    let config = fixture_config(base.path(), ROOTS_WITHOUT_MISSING, true)?;
    assert!(
        !ConfigBootInspector::roots_warnings(&config)?.is_empty(),
        "precondition: there must be a warning to lose"
    );
    let gate = boot_gate_for(&config)?;
    assert!(
        gate.refusals
            .iter()
            .any(|refusal| refusal.kind == Kind::GitGate),
        "precondition: the git gate must have refused"
    );
    assert!(
        !gate
            .refusals
            .iter()
            .any(|refusal| TOPOLOGY_REFUSAL_KINDS.contains(&refusal.kind)),
        "a git failure must not be consumable by the topology stage"
    );
    assert!(
        !gate
            .refusals
            .iter()
            .any(|refusal| BIND_REFUSAL_KINDS.contains(&refusal.kind)),
        "a git failure must not be consumable by the bind stage"
    );
    assert!(VERDICT_REFUSAL_KINDS.contains(&Kind::GitGate));
    Ok(())
}
