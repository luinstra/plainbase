//! Inventory the selected bundle whose shell is actually embedded. A top-level name that can
//! parse as a root must pass the full reservation predicate, including shape and prefix rules.
//! The module's registration inventory covers auth-dependent mounts in each mode.
//!
//! Bundle lookup receives the full asset tail before any root split, so a nested `assets/img/x.png`
//! would shadow content under root `img` regardless of the reservation list. Flat, dotted asset
//! entries leave no directory that can be mistaken for a root.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::PathBuf;

use indexmap::IndexSet;
use plainbase_config::AuthMode;
use plainbase_domain::{
    compat,
    root::{ReservedSegments, RootName, ServerTopLevel},
};
use plainbase_http::routes::{FrontendBundle, SpaTopLevel};
use regex::Regex;

pub mod support;
use support::rest::BoxError;

pub use plainbase_http::mounted_top_level_segments as mounted_top_level_segments_for_auth_mode;
pub use support::rest_module::{bundle_dir, bundle_top_level};

/// List every entry under `assets/`, where the frontend build emits its hashed JS and CSS.
pub fn bundle_assets_level() -> Result<Vec<(String, PathBuf)>, BoxError> {
    let assets = bundle_dir()?.join("assets");
    if !assets.is_dir() {
        return Err(io::Error::other(format!(
            "{} is missing; build the frontend bundle",
            assets.display()
        ))
        .into());
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(&assets)? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|name| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Non-UTF-8 bundle entry: {name:?}"),
            )
        })?;
        entries.push((name, entry.path()));
    }
    if entries.is_empty() {
        return Err(io::Error::other(format!(
            "{} is empty; the frontend bundle did not stage",
            assets.display()
        ))
        .into());
    }
    Ok(entries)
}

fn declared_bundle_entries() -> impl Iterator<Item = &'static str> {
    FrontendBundle::FILES
        .iter()
        .chain(FrontendBundle::DIRECTORIES)
        .copied()
        .chain(
            FrontendBundle::OWNED_ELSEWHERE
                .iter()
                .map(|entry| entry.name),
        )
}

#[test]
#[ignore = "requires the real frontend dist at the round-end step"]
fn every_top_level_bundle_entry_that_could_name_a_root_is_a_reserved_segment()
-> Result<(), BoxError> {
    let unreserved: Vec<_> = bundle_top_level()?
        .iter()
        .filter_map(|name| RootName::of(name))
        .filter(|name| !ReservedSegments::is_reserved(name))
        .collect();
    assert!(
        unreserved.is_empty(),
        "unreserved live bundle entries: {unreserved:?}"
    );
    Ok(())
}

#[test]
fn every_live_top_level_route_segment_is_reserved() {
    let segments: BTreeSet<_> = SpaTopLevel::SEGMENTS
        .iter()
        .copied()
        .chain(SpaTopLevel::PARAMETERIZED.iter().map(|&path| {
            let path = path.strip_prefix('/').unwrap_or(path);
            path.split_once('/').map_or(path, |(segment, _)| segment)
        }))
        .chain(ServerTopLevel::SEGMENTS.iter().copied())
        .collect();
    let roots: Vec<_> = segments
        .iter()
        .filter_map(|segment| RootName::of(segment))
        .collect();
    let non_survivors: BTreeSet<_> = segments
        .iter()
        .copied()
        .filter(|segment| !roots.iter().any(|root| root.value() == *segment))
        .collect();
    let expected_non_survivors = BTreeSet::from(["p", "_plainbase"]);
    assert_eq!(
        non_survivors, expected_non_survivors,
        "segments: {segments:?}"
    );
    assert_eq!(roots.len(), segments.len() - expected_non_survivors.len());
    let unreserved: Vec<_> = roots
        .iter()
        .filter(|name| !ReservedSegments::is_reserved(name))
        .collect();
    assert!(
        unreserved.is_empty(),
        "unreserved live routes: {unreserved:?}"
    );
}

#[test]
fn every_mounted_constant_top_level_route_segment_matches_the_declared_inventory_in_every_auth_mode()
 {
    let public_segments: BTreeSet<_> = ServerTopLevel::SEGMENTS
        .iter()
        .copied()
        .chain(declared_bundle_entries())
        .collect();
    for (mode, public) in [
        (AuthMode::Builtin, false),
        (AuthMode::Proxy, false),
        (AuthMode::Off, false),
        (AuthMode::Off, true),
    ] {
        let mut expected = public_segments.clone();
        if !public {
            expected.extend(SpaTopLevel::SEGMENTS);
        }
        let segments = mounted_top_level_segments_for_auth_mode(mode, public);
        let unreserved: Vec<_> = segments
            .iter()
            .filter_map(|name| RootName::of(name))
            .filter(|name| !ReservedSegments::is_reserved(name))
            .collect();
        for entry in FrontendBundle::OWNED_ELSEWHERE {
            assert_eq!(
                entry.owner.top_level_segment(),
                entry.name,
                "{mode:?}: {entry:?}"
            );
        }
        assert_eq!(segments, expected, "{mode:?}, public={public}");
        assert!(
            unreserved.is_empty(),
            "{mode:?} has unreserved mounts: {unreserved:?}"
        );
    }
}

#[test]
#[ignore = "requires the real frontend dist at the round-end step"]
fn the_bundles_assets_is_flat_every_entry_is_a_dotted_regular_file_so_none_can_name_a_root()
-> Result<(), BoxError> {
    let offenders: Vec<_> = bundle_assets_level()?
        .into_iter()
        .filter(|(name, path)| !name.contains('.') || !path.is_file())
        .map(|(name, _)| name)
        .collect();
    assert!(
        offenders.is_empty(),
        "nested or dot-free assets entries: {offenders:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires the real frontend dist at the round-end step"]
fn the_app_stylesheets_carry_no_palette_declarations() -> Result<(), BoxError> {
    let sheets: Vec<_> = bundle_assets_level()?
        .into_iter()
        .filter(|(name, _)| name.ends_with(".css"))
        .collect();
    assert!(!sheets.is_empty());
    // The regex matches ASCII word characters and whitespace. Values use the shared whitespace rules.
    let declaration = Regex::new(
        r"(?:^|[;{])[ \t\n\x0B\f\r]*(--pb-[A-Za-z0-9_-]+)[ \t\n\x0B\f\r]*:[ \t\n\x0B\f\r]*([^;{}]*)",
    )?;
    let active_search = Regex::new(
        r"(?:^|[{}])[ \t\n\x0B\f\r]*\.pb-search[ \t\n\x0B\f\r]+\[data-pb-search-active\][ \t\n\x0B\f\r]*\{([^{}]*)\}",
    )?;
    let mut active_search_overrides = 0;
    let mut forbidden = IndexSet::new();
    for (name, path) in sheets {
        let css = fs::read_to_string(path)?;
        let active_search_bodies: Vec<_> = active_search
            .captures_iter(&css)
            .map(|captures| {
                captures
                    .get(1)
                    .expect("active search body is a required capture")
                    .range()
            })
            .collect();
        for captures in declaration.captures_iter(&css) {
            let property = &captures[1];
            // An exclusive end inside or at the body's end puts the last matched character inside it.
            let end = captures.get(0).expect("whole declaration match").end();
            if property == "--pb-text-faint"
                && compat::trim(&captures[2]) == "var(--pb-text-muted)"
                && active_search_bodies
                    .iter()
                    .any(|body| body.start < end && end <= body.end)
            {
                active_search_overrides += 1;
            } else {
                forbidden.insert(format!("{name}: {property}"));
            }
        }
    }
    assert!(
        forbidden.is_empty(),
        "palette declarations belong in theme stylesheets: {forbidden:?}"
    );
    assert_eq!(active_search_overrides, 1);
    Ok(())
}

#[test]
#[ignore = "requires the real frontend dist at the round-end step"]
fn the_frontend_bundle_ledger_and_the_served_tree_name_exactly_the_same_top_level_entries()
-> Result<(), BoxError> {
    // Reservation alone cannot catch a lost dotted entry like favicon.svg, which cannot name a root.
    let ledgered: BTreeSet<_> = declared_bundle_entries().map(str::to_owned).collect();
    assert_eq!(
        ledgered,
        bundle_top_level()?,
        "missing routes or stale bundle entries"
    );
    Ok(())
}

#[test]
#[ignore = "requires the real frontend dist at the round-end step"]
fn _plainbase_holds_exactly_the_two_non_empty_regular_fallback_resources() -> Result<(), BoxError> {
    let entries = fs::read_dir(bundle_dir()?.join("_plainbase"))?.collect::<Result<Vec<_>, _>>()?;
    let names: BTreeSet<_> = entries.iter().map(fs::DirEntry::file_name).collect();
    let expected = BTreeSet::from(
        ["plainbase-theme-light.css", "plainbase-theme-dark.css"].map(OsString::from),
    );
    assert_eq!(names, expected);
    for entry in entries {
        let path = entry.path();
        assert!(path.is_file(), "{path:?}");
        assert!(fs::metadata(&path)?.len() > 0, "{path:?}");
    }
    Ok(())
}

#[test]
#[ignore = "requires the real frontend dist at the round-end step"]
fn every_frontend_bundle_directories_entry_is_flat_its_route_matches_exactly_one_path_segment()
-> Result<(), BoxError> {
    let bundle = bundle_dir()?;
    for dir in FrontendBundle::DIRECTORIES {
        // A nested file can match the top-level inventory and still be unreachable by this route.
        let mut nested = Vec::new();
        for entry in fs::read_dir(bundle.join(dir))? {
            let entry = entry?;
            if !entry.path().is_file() {
                nested.push(entry.file_name());
            }
        }
        assert!(
            nested.is_empty(),
            "{dir}/ has entries the one-segment route cannot reach: {nested:?}"
        );
    }
    Ok(())
}
