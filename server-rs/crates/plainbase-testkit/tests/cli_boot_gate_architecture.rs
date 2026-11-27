//! Port of `server/src/test/kotlin/com/plainbase/CliBootGateArchitectureTest.kt`.
//!
//! A hand-written list of server boot checks drifted repeatedly, missing native-history
//! validation for other roots, the Git version floor, binary availability and repository
//! access. The CLI must validate its candidate with the server's loader and boot gate.
//! Comments can name the individual checks to explain why the CLI delegates them.

use std::fs;
use std::path::Path;

use regex::Regex;

#[path = "support/source_scan.rs"]
pub mod source_scan;

const ROOT_COMMAND: &str = "plainbase-cli/src/cli/root_command.rs";
const LOADER: &str = "plainbase-config/src/config_loader.rs";
const DECODER: &str = "plainbase-config/src/config_decoder.rs";
const FROM_SOURCES: &str = "fn from_sources(";
const LEGACY_MARKERS: &str = "const LEGACY_MARKERS";
const SOURCE_REGION: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/cli_boot_gate_architecture/source_region.rs.txt"
));
const BANNED_NAMES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/cli_boot_gate_architecture/banned_names.txt"
));
const DETECTOR_CONTROLS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/cli_boot_gate_architecture/detector_controls.tsv"
));

fn code(path: &Path) -> String {
    let text =
        fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
    source_scan::code(&text)
}

fn root_command() -> String {
    code(&source_scan::crates_dir().join(ROOT_COMMAND))
}

fn violations(source: &str) -> Vec<&'static str> {
    BANNED_NAMES
        .lines()
        .filter(|name| source.contains(name))
        .collect()
}

#[test]
fn root_command_names_no_individual_boot_check_and_no_boot_wiring_it_calls_one_function() {
    assert_eq!(BANNED_NAMES.lines().count(), 20);
    let violations = violations(&root_command());
    assert!(
        violations.is_empty(),
        "RootCommand names {violations:?}. Call boot_gate_for so the server owns the boot checks and their wiring."
    );
}

fn assert_detector_stays_armed(category: &str, count: usize) {
    let names: Vec<_> = DETECTOR_CONTROLS
        .lines()
        .map(|line| line.split_once('\t').expect("category and control name"))
        .filter_map(|(kind, name)| (kind == category).then_some(name))
        .collect();
    assert_eq!(names.len(), count);
    for name in names {
        let source = format!("let leaked = {name}");
        assert!(violations(&source).contains(&name), "{source}");
    }
}

#[test]
fn the_detector_stays_armed_for_the_deferred_probe_and_local_factory_wiring_names() {
    assert_detector_stays_armed("deferred", 3);
}

#[test]
fn the_detector_stays_armed_for_direct_transport_policy_consumption() {
    assert_detector_stays_armed("transport", 2);
}

fn from_sources_region(source: &str) -> Result<&str, &'static str> {
    let (_, after_start) = source
        .split_once(FROM_SOURCES)
        .ok_or("Missing fromSources start boundary")?;
    let (selected, _) = after_start
        .split_once(LEGACY_MARKERS)
        .ok_or("Missing following legacyMarkers end boundary")?;
    Ok(selected)
}

#[test]
fn the_candidate_loader_and_decoder_are_present_at_the_cli_boundary() {
    let crates = source_scan::crates_dir();
    let loader = crates.join(LOADER);
    let decoder = crates.join(DECODER);
    assert!(loader.is_file(), "{}", loader.display());
    assert!(decoder.is_file(), "{}", decoder.display());
    let loader_code = code(&loader);
    let decoder_code = code(&decoder);
    assert!(loader_code.contains("pub struct ConfigLoader;"));
    assert!(loader_code.contains("pub fn from_env_and_candidate_roots("));
    let selected = from_sources_region(&loader_code).unwrap_or_else(|error| panic!("{error}"));
    let handoff = Regex::new(concat!(
        r"let mut sources\s*=\s*ConfigSources::new\(operator,\s*managed\);\s*",
        r"sources\.managed_source\s*=\s*source;\s*",
        r"Ok\(ConfigDecoder::decode\(env,\s*&sources,",
    ))
    .unwrap();
    let direct_handoff = handoff
        .find(selected)
        .expect("the shared decoder must receive the selected operator and managed sources");
    let replaced_managed = direct_handoff.as_str().replacen(
        "sources.managed_source",
        "sources.managed = replacement;\n    sources.managed_source",
        1,
    );
    assert!(
        !handoff.is_match(&replaced_managed),
        "the handoff detector accepted replacement managed roots"
    );
    assert!(decoder_code.contains("pub struct ConfigDecoder;"));
    assert!(decoder_code.contains("pub fn decode("));
    assert!(
        Regex::new(r"(?m)^struct RootsConfigParser;")
            .unwrap()
            .is_match(&decoder_code)
    );
    assert!(
        Regex::new(
            r"ConfigLoader::from_env_and_candidate_roots\(\s*text,\s*inputs\.environment\(\),"
        )
        .unwrap()
        .is_match(&root_command())
    );
}

#[test]
fn the_source_region_detector_refuses_a_missing_private_fun_from_sources_boundary() {
    let broken = SOURCE_REGION.replace(FROM_SOURCES, "renamed-boundary");
    assert!(from_sources_region(&broken).is_err());
}

#[test]
fn the_source_region_detector_refuses_a_missing_private_val_legacy_markers_boundary() {
    let broken = SOURCE_REGION.replace(LEGACY_MARKERS, "renamed-boundary");
    assert!(from_sources_region(&broken).is_err());
}

#[test]
fn root_command_does_call_boot_gate_for_the_positive_leg_or_this_only_proves_the_cli_is_quiet() {
    assert!(root_command().contains("boot_gate_for"));
}

#[test]
fn root_command_may_consume_only_the_inspectors_warning_projection() {
    let code = root_command();
    let inspector_call = Regex::new(r"ConfigBootInspector\s*::\s*([A-Za-z0-9_]+)\s*\(").unwrap();
    let calls: Vec<_> = inspector_call
        .captures_iter(&code)
        .map(|capture| capture.get(1).unwrap().as_str())
        .collect();
    assert_eq!(calls, ["roots_warnings"]);
    assert!(code.contains("ConfigBootInspector::roots_warnings(&candidate)"));
}
