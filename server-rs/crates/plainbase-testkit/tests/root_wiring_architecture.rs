//! Port of `server/src/test/kotlin/com/plainbase/RootWiringArchitectureTest.kt`, and of the source scan in
//! `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectGitDisabledWarnTest.kt`.
//!
//! **Primary is chosen by the ROOT MODEL and never re-derived by its consumers.** No production source may ask whether
//! a `Root` is primary by comparing names, except in the boundary files that define or parse it: `root_registry.rs`
//! derives the model, `config_boot_inspector.rs` performs the filesystem inspection, `roots_config.rs` owns the typed
//! primary/extras partition, and `config_decoder.rs` parses and validates file topology. `root_command.rs` parses
//! operator argv for `root add|remove`, so primary's protection there is a runtime refusal. `application.rs` is
//! deliberately absent: the boot gate must not know primary's name. Per-root
//! wiring takes primary from `registry.primary()` and folds `registry.extras()`.
//!
//! The bug this guards against shipped once: `HistoryModule`'s per-root provider map had a
//! `root.name == registry.primary.name -> get<HistoryProvider>()` arm that short-circuited the primary root back to a
//! single provider which had drifted mode-blind. `roots.main.history` was therefore ignored: `history = off` still
//! committed, and `history = native` BYPASSED the strict four-check claimed-repository guard, on the root where an
//! operator is MOST likely to be pointing Plainbase at somebody else's checkout. The content wiring and the adopt and
//! reindex commands all repeated the same map shape. The fix was to delete the shape, and this pins it deleted.
//!
//! The scan splits the two comparison FAMILIES by hazard, because they are not equally dangerous:
//!
//!  - **Tier 1**: asking a Root whether it is THE REGISTRY'S primary (`x.name == y.primary().name`). This is the bug
//!    shape itself and it has ZERO legitimate uses outside the model: it only ever appears inside a per-root fold.
//!  - **Tier 2**: comparing against the `RootName::PRIMARY` CONSTANT. This is how the root model and configuration
//!    layers legitimately identify the primary root, so it is LEDGERED to the boundary files at an exact COUNT rather
//!    than banned: a new comparison appearing inside a thousand-line policy file fails the build and forces someone to
//!    say why.
//!
//! **Honest limitation: this is a regression guard for a KNOWN BUG SHAPE, not a proof.** It does not catch a fold that
//! binds primary to a local first (`let p = registry.primary(); if root.name == p.name`), and it deliberately permits
//! by-NAME RESOLVERS, where the left operand is a `RootName` the caller already resolved rather than a Root's `.name`
//! interrogated inside a fold. The declared ORDER, which Tier 3 below guards, is pinned independently by the registry,
//! roots configuration, multi-root index builder and adoption tests.
//!
//! The scans read production sources only (see [`source_scan`]), with `//` comments stripped outside string literals.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::sync::LazyLock;

use regex::Regex;

#[path = "support/source_scan.rs"]
pub mod source_scan;

use source_scan::{SourceFile, code, code_without, production_lines, raw};

static FILES: LazyLock<Vec<SourceFile>> = LazyLock::new(source_scan::production_files);

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap()
}

// Any associated call, not only today's `new` and `with_options`, so a constructor added under a new name is still a
// construction the ledger has to account for.
static LOCAL_CONSTRUCTOR: LazyLock<Regex> =
    LazyLock::new(|| regex(r"\bLocalContentStore::\w+\s*\("));
static OBJECT_CONSTRUCTION: LazyLock<Regex> =
    LazyLock::new(|| regex(r"ObjectContentStoreFactory::build\s*\("));

// THE HAZARD, in both operand orders. Any receiver chain before `.primary()` rather than a hard-coded `registry`, so a
// renamed local (`reg`, `topology`) does not slip through.
static REGISTRY_PRIMARY_COMPARISONS: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    [
        regex(r"\.name\s*[!=]=\s*\w+(?:\.\w+)*\.primary\(\)\.name"),
        regex(r"\w+(?:\.\w+)*\.primary\(\)\.name\s*[!=]=\s*[\w.&*]+\.name\b"),
    ]
});

// The model's own `is_primary` body compares against the registry's primary by name so that nobody else has to. The
// JVM definition escaped the Tier-1 patterns by being unqualified; this one reads `self.primary()`, so it is cut from
// the model file instead.
const MODEL: &str = "plainbase-domain/src/root/root_registry.rs";
static IS_PRIMARY_BODY: LazyLock<Regex> = LazyLock::new(|| regex(r"^(\s*)pub fn is_primary\("));

// Count name fields and getters so the CLI's mutation guard has the same boundary check as the root model.
static CONSTANT_COMPARISONS: LazyLock<[Regex; 2]> = LazyLock::new(|| {
    [
        regex(r"\.name\b(?:\s*\(\s*\))?\s*[!=]=\s*&?RootName::PRIMARY\b"),
        regex(r"RootName::PRIMARY\s*[!=]=\s*&?\w+(?:\.\w+)*\.name\b(?:\s*\(\s*\))?"),
    ]
});

/// File name to exactly how many `RootName::PRIMARY` comparisons it may contain, and why it may.
fn constant_comparison_ledger() -> BTreeMap<String, usize> {
    expected(&[
        // DEFINES primary and the extras partition. The ONE place the model may derive them, so that nobody else has
        // to, and since `of` resolves primary ONCE over the snapshot, one comparison is all it takes: `extras`
        // partitions against the RESOLVED primary, and nothing else searches.
        ("root_registry.rs", 1),
        // The boot inspector owns the filesystem-matrix comparison; `PlainbaseConfig` holds values only.
        ("config_boot_inspector.rs", 1),
        // `RootsConfig::of` resolves primary once as the construction backstop, and `extras` partitions against it.
        ("roots_config.rs", 2),
        // Two merge validations plus one provenance projection comparison. The projection retains list ranks and
        // distinguishes a declared primary from a synthesized one; it does not select a runtime provider.
        ("config_decoder.rs", 3),
        // application.rs is DELIBERATELY ABSENT, and its absence is a fix rather than an omission. The boot gate used to
        // hold exactly one comparison, `root.name != RootName::PRIMARY`, which exempted the primary root from the
        // availability probe every other root took, so a late mount refused the whole boot for the primary root and
        // degraded to 503 for an extra: two behaviors for one condition, chosen by which root it happened to be. The
        // gate probes EVERY root and does not know main's name at all. A comparison appearing there is that special
        // case coming back, and it should fail this test.
        // Operator arguments are text. The command rejects attempts to manage the primary at its parse boundary.
        ("root_command.rs", 1),
    ])
}

// `is_primary` answers the Tier-1 question through the MODEL, which is legitimate for a projection and is why the tree
// JSON cache may emit `RootTreeDto.primary`. But it is also a per-root boolean, so `if registry.is_primary(root) { .. }
// else { .. }` re-spells the `HistoryModule` arm in a shape Tier 1 cannot see: its patterns need a qualified
// `.primary().name` receiver and this call has none. The capability therefore carries the same LEDGER discipline as the
// Tier-2 constant: allowed where recorded, at an exact count, and a new caller has to come here and say why. The
// DEFINITION is excluded; only call sites are counted.
static IS_PRIMARY_CALL: LazyLock<Regex> = LazyLock::new(|| regex(r"\bis_primary\s*\("));
static IS_PRIMARY_DEFINITION: LazyLock<Regex> = LazyLock::new(|| regex(r"\bfn\s+is_primary\s*\("));

fn is_primary_call_site_ledger() -> BTreeMap<String, usize> {
    expected(&[
        ("tree_json_cache.rs", 1),
        // The model's `extras` partitions through `is_primary`, which keeps its one name comparison in one place.
        ("root_registry.rs", 1),
    ])
}

// TIER 3, the banned HOIST. `once(primary).chain(extras)` forces primary to rank 0, silently re-ordering every other
// root. Rank no longer decides which root's page keeps a permalink (per-root identity, ADR-0012: both roots keep their
// own page and a bare id with several holders answers 300, never a rank pick), but it IS an operator-visible ordering
// contract: source precedence and the order candidates are offered in. An operator who deliberately declared zeta
// before main, because zeta's copy is the one that should be read first, would have zeta demoted by a change that never
// touched zeta.
//
// ZERO exemptions: `primary()` is a typed ACCESSOR, never a promotion. Matched over COMMENT-STRIPPED code, because the
// only correct place for this shape is a comment WARNING against it, and a plain grep would eat its own teaching. The
// two receiver spellings share ONE `,?`, deliberately. Written as two separate alternatives each carrying its own, a
// calibration case would pin the trailing comma for whichever alternative it happened to exercise and leave the other
// free to be narrowed back. One optional comma means one back-out breaks both, so one case is a total falsifier. The
// same holds for the borrow before the receiver and the zero-argument calls after it (`&primary`,
// `registry.primary().clone()`): a hoist that borrows or clones re-orders the roots just the same.
static BANNED_HOIST: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"once\(\s*&?\s*(?:\w+(?:\.\w+)*\.primary\(\)|primary)(?:\.\w+\(\))*\s*,?\s*\)\s*\.chain\(",
    )
});

const SNAPSHOT_WRITER_OR_KEY: [&str; 3] = [
    "SnapshotWriter",
    "ManifestWriter",
    "storage.object.snapshot",
];

fn expected(entries: &[(&str, usize)]) -> BTreeMap<String, usize> {
    entries
        .iter()
        .map(|(key, count)| ((*key).to_owned(), *count))
        .collect()
}

fn production_file(path: &str) -> &'static SourceFile {
    FILES
        .iter()
        .find(|file| file.path == path)
        .unwrap_or_else(|| panic!("{path} is not in the production scan"))
}

/// Each production file's count by path, files with none left out.
fn counts_by_path(count: impl Fn(&SourceFile) -> usize) -> BTreeMap<String, usize> {
    FILES
        .iter()
        .map(|file| (file.path.clone(), count(file)))
        .filter(|(_, found)| *found > 0)
        .collect()
}

/// Each production file's count by file name, files with none left out. Files that share a name add up, so a second
/// `mod.rs` cannot hide the first one's count.
fn counts_by_name(count: impl Fn(&SourceFile) -> usize) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for file in FILES.iter() {
        let found = count(file);
        if found > 0 {
            *counts.entry(file.name().to_owned()).or_default() += found;
        }
    }
    counts
}

/// Fails unless `counts` names only files the ledger records, each at exactly its recorded count.
fn assert_ledgered(
    counts: &BTreeMap<String, usize>,
    ledger: &BTreeMap<String, usize>,
    unit: &str,
    clue: &str,
) {
    let unledgered: Vec<&String> = counts
        .keys()
        .filter(|name| !ledger.contains_key(*name))
        .collect();
    let drifted: Vec<String> = ledger
        .iter()
        .filter(|(name, recorded)| counts.get(*name).copied().unwrap_or(0) != **recorded)
        .map(|(name, recorded)| {
            format!(
                "{name}: {} {unit}, ledger says {recorded}",
                counts.get(name).copied().unwrap_or(0)
            )
        })
        .collect();
    assert!(unledgered.is_empty(), "{clue}\nunledgered: {unledgered:?}");
    assert!(drifted.is_empty(), "{clue}\n{drifted:#?}");
}

fn local_constructors(text: &str) -> usize {
    LOCAL_CONSTRUCTOR.find_iter(&code(text)).count()
}

fn registry_primary_comparisons(path: &str, text: &str) -> Vec<String> {
    let code = if path == MODEL {
        code_without(text, Some(&IS_PRIMARY_BODY))
    } else {
        code(text)
    };
    REGISTRY_PRIMARY_COMPARISONS
        .iter()
        .flat_map(|pattern| {
            pattern
                .find_iter(&code)
                .map(|found| found.as_str().to_owned())
        })
        .collect()
}

fn is_primary_calls(text: &str) -> usize {
    let code = code(text);
    IS_PRIMARY_CALL.find_iter(&code).count() - IS_PRIMARY_DEFINITION.find_iter(&code).count()
}

fn hoists(text: &str) -> Vec<String> {
    BANNED_HOIST
        .find_iter(&code(text))
        .map(|found| found.as_str().to_owned())
        .collect()
}

fn constant_comparisons(text: &str) -> usize {
    let code = code(text);
    CONSTANT_COMPARISONS
        .iter()
        .map(|pattern| pattern.find_iter(&code).count())
        .sum()
}

/// Raw production lines naming a snapshot or manifest writer or a `storage.object.snapshot` key, comments included.
fn snapshot_writer_or_key_lines(text: &str) -> Vec<&str> {
    production_lines(text, None)
        .into_iter()
        .filter(|line| {
            SNAPSHOT_WRITER_OR_KEY
                .iter()
                .any(|token| line.contains(token))
        })
        .collect()
}

#[test]
fn the_scan_sees_the_whole_main_source_tree_and_all_config_wiring_files_anti_vacuous_floor() {
    assert!(FILES.len() >= 100, "{} production files", FILES.len());
    let names: BTreeSet<&str> = FILES.iter().map(SourceFile::name).collect();
    let missing: Vec<&str> = [
        "root_registry.rs",
        "remote_address.rs",
        "transport_security_policy.rs",
        "config_boot_inspector.rs",
        "config_source.rs",
        "storage_config.rs",
        "roots_config.rs",
        "git_config.rs",
        "auth_config.rs",
        "config_value_policy.rs",
        "config_loader.rs",
        "config_decoder.rs",
    ]
    .into_iter()
    .filter(|name| !names.contains(name))
    .collect();
    assert!(
        missing.is_empty(),
        "missing from the production scan: {missing:?}"
    );
}

#[test]
fn every_primary_and_roots_consumer_uses_the_shared_operations_exactly_once() {
    let consumers = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root_wiring_architecture/shared_operation_consumers.txt"
    ));
    let expected_consumers: BTreeMap<String, usize> = consumers
        .split_terminator('\n')
        .map(|path| (path.to_owned(), 1))
        .collect();
    assert_eq!(expected_consumers.len(), 3);

    for operation in ["primary", "roots"] {
        let call = regex(&format!(r"\bRootStoreFactory\s*::\s*{operation}\s*\("));
        assert_eq!(
            counts_by_path(|file| call.find_iter(&code(&file.text)).count()),
            expected_consumers,
            "RootStoreFactory::{operation} callers"
        );
    }
}

#[test]
fn the_known_local_constructor_ledger_has_only_the_shared_and_low_level_owners() {
    // The low-level owner constructs through `Self::`, which the pattern does not match, so unlike a JVM class header
    // its declaration needs no subtraction; it is still pinned present, once.
    let declaration = regex(r"\bstruct\s+LocalContentStore\b");
    let local = production_file("plainbase-fs/src/local_content_store.rs");
    assert_eq!(declaration.find_iter(&code(&local.text)).count(), 1);
    assert_eq!(
        counts_by_path(|file| local_constructors(&file.text)),
        expected(&[
            ("plainbase-cli/src/runtime/root_store_factory.rs", 1),
            (
                "plainbase-objectstore/src/object_content_store_factory.rs",
                1
            ),
        ])
    );
}

#[test]
fn root_stores_and_history_providers_have_one_runtime_declaration_and_none_in_koin() {
    let declarations: BTreeMap<&str, BTreeMap<String, usize>> = ["RootStores", "HistoryProviders"]
        .into_iter()
        .map(|name| {
            let pattern = regex(&format!(r"\bstruct\s+{name}\b"));
            (
                name,
                counts_by_path(|file| pattern.find_iter(&code(&file.text)).count()),
            )
        })
        .collect();
    assert_eq!(
        declarations,
        BTreeMap::from([
            (
                "RootStores",
                expected(&[("plainbase-domain/src/root/root_stores.rs", 1)])
            ),
            (
                "HistoryProviders",
                expected(&[("plainbase-domain/src/history/history_providers.rs", 1)])
            ),
        ])
    );
}

#[test]
fn the_shared_object_factory_owns_the_only_high_level_object_construction_call() {
    assert_eq!(
        counts_by_path(|file| OBJECT_CONSTRUCTION.find_iter(&code(&file.text)).count()),
        expected(&[("plainbase-cli/src/runtime/root_store_factory.rs", 1)])
    );
}

#[test]
fn no_source_re_selects_the_registrys_primary_by_name_a_per_root_fold_takes_primary_from_registry_primary_and_folds_registry_extras()
 {
    let violations: Vec<String> = FILES
        .iter()
        .flat_map(|file| {
            registry_primary_comparisons(&file.path, &file.text)
                .into_iter()
                .map(move |found| {
                    format!(
                        "{}: '{found}' re-derives primary inside a consumer. A map arm that short-circuits the primary \
                         root by name is the HistoryModule bug, where the primary root silently ignored its own \
                         `history` knob. For WIRING, take primary from `registry.primary()` and fold \
                         `registry.extras()`. For an order-preserving PROJECTION, that advice does not apply (it yields \
                         `once(primary).chain(extras)`, which Tier 3 below bans): ask `registry.is_primary(root)`, \
                         which is ledgered by the next test.",
                        file.path
                    )
                })
        })
        .collect();
    assert!(violations.is_empty(), "{violations:#?}");
}

#[test]
fn every_registry_is_primary_call_site_is_ledgered_the_projection_may_ask_a_per_root_fold_may_not()
{
    assert_ledgered(
        &counts_by_name(|file| is_primary_calls(&file.text)),
        &is_primary_call_site_ledger(),
        "call(s)",
        "asking the model is fine for a PROJECTION that must emit primary-ness. It is NOT fine for a per-root fold: \
         `if registry.is_primary(root) { .. } else { .. }` is the HistoryModule arm wearing a different spelling, and \
         Tier 1 cannot see it. A new call site must be added here with a reason.",
    );
}

#[test]
fn the_tier_3_pattern_catches_the_trailing_comma_form_for_every_receiver_spelling() {
    // Locals holding the primary are named `primary`, so the bare receiver stays covered beside the accessor.
    let cases: Vec<Case> = cases()
        .into_iter()
        .filter(|case| case.check == "tier_3_trailing_comma")
        .collect();
    assert_eq!(cases.len(), 2);
    for case in &cases {
        assert_eq!(
            hoists(&case.text).len(),
            1,
            "{} must not evade the guard:\n{}",
            case.description,
            case.text
        );
    }
}

#[test]
fn no_source_builds_a_root_list_by_hoisting_primary_to_the_front_list_of_primary_extras_re_orders_every_root()
 {
    let violations: Vec<String> = FILES
        .iter()
        .flat_map(|file| {
            hoists(&file.text).into_iter().map(move |found| {
                format!(
                    "{}: '{found}' hoists primary to rank 0, silently re-ordering every other root. Rank is the \
                     operator's declared source precedence, not an id winner. Preserve the declared order: primary \
                     sits wherever config put it.",
                    file.path
                )
            })
        })
        .collect();
    assert!(violations.is_empty(), "{violations:#?}");
}

#[test]
fn every_root_name_primary_comparison_lives_in_a_ledgered_boundary_file_at_exactly_the_recorded_count()
 {
    assert_ledgered(
        &counts_by_name(|file| constant_comparisons(&file.text)),
        &constant_comparison_ledger(),
        "comparison(s)",
        "the primary root is identified by name ONLY in the boundary files the ledger above names, at the count it \
         records. A per-root fold must use `registry.primary()` / `registry.extras()` instead; a genuinely new policy \
         comparison must bump the ledger above with a reason.",
    );
}

/// Port of the source scan in `server/src/test/kotlin/com/plainbase/frameworks/objectstore/ObjectGitDisabledWarnTest.kt`.
///
/// Object mode with git enabled keeps history and the bundle DR over the mirror; with git disabled it warns the operator
/// to keep their own backups. No snapshot or manifest writer and no `storage.object.snapshot.*` keys exist: that
/// alternative was removed outright, and this pins both absences.
mod object_git_disabled_warn {
    use super::*;

    #[test]
    fn no_snapshot_manifest_writer_main_source_exists_and_no_storage_object_snapshot_config_keys_rev_3_4()
     {
        let violations: Vec<String> = FILES
            .iter()
            .flat_map(|file| {
                snapshot_writer_or_key_lines(&file.text)
                    .into_iter()
                    .map(move |line| format!("{}: {line}", file.path))
            })
            .collect();
        assert!(violations.is_empty(), "{violations:#?}");
        // Object storage settings are fields of this file's types, so a snapshot setting would show up here as a word
        // before any dotted key name existed.
        let schema = production_file("plainbase-config/src/storage_config.rs");
        assert_eq!(
            regex(r"\bsnapshot\b").find_iter(&raw(&schema.text)).count(),
            0
        );
    }
}

/// A synthetic source from the scanner-controls fixture and the count its check must report.
struct Case {
    check: &'static str,
    expected: usize,
    path: &'static str,
    description: &'static str,
    text: String,
}

fn cases() -> Vec<Case> {
    let fixture = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root_wiring_architecture/scanner_controls.txt"
    ));
    let mut cases: Vec<Case> = Vec::new();
    for line in fixture.split('\n') {
        if let Some(header) = line.strip_prefix("== ") {
            let mut fields = header.splitn(4, ' ');
            let (Some(check), Some(expected), Some(path), Some(description)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                panic!("bad case header {line:?}");
            };
            cases.push(Case {
                check,
                expected: expected
                    .parse()
                    .unwrap_or_else(|error| panic!("bad count in {line:?}: {error}")),
                path,
                description,
                text: String::new(),
            });
        } else if let Some(case) = cases.last_mut() {
            case.text.push_str(line);
            case.text.push('\n');
        }
    }
    cases
}

#[test]
fn scanner_controls_count_each_planted_source_as_recorded() {
    let cases: Vec<Case> = cases()
        .into_iter()
        .filter(|case| case.check != "tier_3_trailing_comma")
        .collect();
    assert_eq!(cases.len(), 20);
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let found = match case.check {
                "local_constructor" => local_constructors(&case.text),
                "tier_1" => registry_primary_comparisons(case.path, &case.text).len(),
                "is_primary_call" => is_primary_calls(&case.text),
                "tier_2" => constant_comparisons(&case.text),
                "snapshot_writer_or_key" => snapshot_writer_or_key_lines(&case.text).len(),
                "hoist" => hoists(&case.text).len(),
                other => panic!("unknown check {other:?}"),
            };
            (found != case.expected).then(|| {
                format!(
                    "{} ({} at {}): found {found}, expected {}\n{}",
                    case.description, case.check, case.path, case.expected, case.text
                )
            })
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn scanner_control_a_gated_file_module_resolves_beside_its_declaring_file() {
    let rows: Vec<(&str, String, Vec<String>)> = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/root_wiring_architecture/gated_mod_files.tsv"
    ))
    .split_terminator('\n')
    .filter(|line| !line.starts_with('#'))
    .map(|line| {
        let [path, source, declared] = line.split('\t').collect::<Vec<_>>()[..] else {
            panic!("bad row {line:?}");
        };
        let declared = declared
            .split(',')
            .filter(|file| *file != "-")
            .map(str::to_owned)
            .collect();
        (path, source.replace("\\n", "\n"), declared)
    })
    .collect();
    assert_eq!(rows.len(), 7);
    let wrong: Vec<String> = rows
        .into_iter()
        .filter_map(|(path, text, declared)| {
            let file = SourceFile {
                path: path.to_owned(),
                text,
            };
            let found = source_scan::gated_module_files(&file);
            (found != declared).then(|| format!("{path}: found {found:?}, expected {declared:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn scanner_control_a_test_module_only_spelling_counts_zero() {
    let spelling = "fn is_primary_compares_names_not_instances";
    let model = production_file(MODEL);
    assert!(
        model.text.contains(spelling),
        "{MODEL} no longer holds the control's test"
    );
    assert!(!code(&model.text).contains(spelling));
}

#[test]
fn scanner_control_files_declared_by_a_gated_mod_are_not_production() {
    // Found independently of the scanner: crate roots that declare a test-only file module.
    let gated = regex(r"(?m)^#\[cfg\(test\)\]\nmod (\w+);$");
    let crates = source_scan::crates_dir();
    let mut declared = Vec::new();
    for entry in fs::read_dir(&crates).expect("read server-rs/crates") {
        let crate_dir = entry.expect("read a crate entry").path();
        let lib = crate_dir.join("src/lib.rs");
        if !lib.is_file() {
            continue;
        }
        let name = crate_dir
            .file_name()
            .and_then(|name| name.to_str())
            .expect("a UTF-8 crate name");
        let text = fs::read_to_string(&lib)
            .unwrap_or_else(|error| panic!("read {}: {error}", lib.display()));
        for module in gated.captures_iter(&text) {
            let path = format!("{name}/src/{}.rs", &module[1]);
            if crates.join(&path).is_file() {
                declared.push(path);
            }
        }
    }
    assert!(
        !declared.is_empty(),
        "no crate root declares a test-only file module"
    );
    let leaked: Vec<&String> = declared
        .iter()
        .filter(|path| FILES.iter().any(|file| &&file.path == path))
        .collect();
    assert!(
        leaked.is_empty(),
        "test-only files in the production scan: {leaked:?}"
    );
}
