//! The boot refusal ledger accounts for emitted refusals and assigns each kind to one serving stage.

#[path = "support/source_scan.rs"]
pub mod source_scan;

use std::collections::HashSet;
use std::fs;

use indexmap::IndexMap;
use plainbase_cli::{
    BIND_REFUSAL_KINDS, DEGRADED_REFUSAL_KINDS, TOPOLOGY_REFUSAL_KINDS, VERDICT_REFUSAL_KINDS,
};
use regex::Regex;

const LEDGER: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/boot_refusal_ledger/dispositions.tsv"
));

fn ledger() -> IndexMap<&'static str, &'static str> {
    let entries: IndexMap<_, _> = LEDGER
        .lines()
        .map(|line| {
            line.split_once('\t')
                .expect("each row has a name and disposition")
        })
        .collect();
    assert_eq!(entries.len(), 8);
    entries
}

#[test]
fn owned_refusal_sites_and_the_loader_wrapper_stay_within_their_separate_ledger_ceilings()
-> Result<(), Box<dyn std::error::Error>> {
    let mut ledger = ledger();
    let loader_entries = usize::from(ledger.shift_remove("loadForCommand").is_some());
    // One call site serves both topology and bind. Removing a refusal must leave the guard green.
    let entries_sharing_a_site = 1;

    let cli = source_scan::crates_dir().join("plainbase-cli/src");
    let application = ["application.rs", "main.rs", "process.rs"]
        .map(|file| fs::read_to_string(cli.join(file)).map(|text| source_scan::code(&text)));
    let [application, main, process] = application;
    let source = [application?, main?, process?].join("\n");
    let calls_and_declarations = Regex::new(r"\brefuse_serve\s*\(")?
        .find_iter(&source)
        .count();
    let declarations = Regex::new(r"\bfn\s+refuse_serve\s*\(")?
        .find_iter(&source)
        .count();
    let owned_sites = calls_and_declarations - declarations;
    let loader_exit_sites = Regex::new(r"\b(?:exit|ExitCode::from)\s*\(\s*1(?:_?u8)?\s*,?\s*\)")?
        .find_iter(&source)
        .count();

    assert!(
        owned_sites <= ledger.len() - entries_sharing_a_site,
        "a new owned refusal needs a COVERED or EXCLUDED disposition: {owned_sites} sites",
    );
    assert!(
        loader_exit_sites <= loader_entries,
        "the loader can have only one explicit status-1 process boundary: {loader_exit_sites} sites",
    );
    Ok(())
}

#[test]
fn every_ledger_entry_carries_a_disposition_and_each_is_covered_or_excluded() {
    for (site, disposition) in ledger() {
        assert!(
            disposition.starts_with("COVERED") || disposition.starts_with("EXCLUDED"),
            "{site}: {disposition}",
        );
    }
}

#[test]
fn serves_consumption_stages_partition_boot_refusal_kind_a_new_kind_belongs_to_exactly_one_of_them()
-> std::io::Result<()> {
    // Read the declaration so a newly added kind is visible even if no stage mentions it yet.
    let domain = source_scan::crates_dir().join("plainbase-domain/src/root/boot_refusal.rs");
    let source = source_scan::code(&fs::read_to_string(domain)?);
    let (_, kind) = source
        .split_once("pub enum Kind {")
        .expect("boot refusal enum");
    let (variants, _) = kind.split_once("\n}").expect("end of boot refusal enum");
    let all_kinds: HashSet<_> = variants
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| line.strip_suffix(',').expect("unit refusal variant"))
        .collect();

    // Degradation is a disposition too: those verdicts take a root to 503.
    let consumed: Vec<_> = [
        TOPOLOGY_REFUSAL_KINDS,
        BIND_REFUSAL_KINDS,
        VERDICT_REFUSAL_KINDS,
        DEGRADED_REFUSAL_KINDS,
    ]
    .into_iter()
    .flatten()
    .map(|kind| format!("{kind:?}"))
    .collect();
    let distinct: HashSet<_> = consumed.iter().map(String::as_str).collect();

    assert_eq!(
        distinct, all_kinds,
        "serve must handle every boot refusal kind"
    );
    assert_eq!(
        consumed.len(),
        distinct.len(),
        "serve must handle each kind once"
    );
    Ok(())
}
