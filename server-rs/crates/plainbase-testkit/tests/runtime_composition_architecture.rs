//! Port of `server/src/test/kotlin/com/plainbase/RuntimeCompositionArchitectureTest.kt`.
//!
//! Verifies shared content and index ownership and the guarded serving projection.

#[path = "support/source_scan.rs"]
pub mod source_scan;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use plainbase_domain::kt;
use regex::Regex;

const REINDEX: &str = "plainbase-cli/src/cli/reindex_command.rs";
const ADOPT: &str = "plainbase-cli/src/cli/adopt_command.rs";
const ADMIN: &str = "plainbase-cli/src/cli/admin_command.rs";
const COMPOSITION: &str = "plainbase-cli/src/composition_root.rs";
const CONTENT: &str = "plainbase-cli/src/runtime/content_repositories.rs";
const INDEX_FACTORY: &str = "plainbase-cli/src/runtime/index_runtime_factory.rs";
const SERVING: &str = "plainbase-guard/src/serving_runtime.rs";
const GUARDED: &str = "plainbase-http/src/guarded_application_factory.rs";
const SECURITY: &str = "plainbase-http/src/security_assembly.rs";
const ROUTES: &str = "plainbase-http/src/route_context.rs";
const SERVING_CONSTRUCTION: &str =
    r"\blet\s+\w+(?:\s*:\s*[^=;]+)?\s*=\s*(?:\w+\s*::\s*)*ServingRuntime\s*\{";

const CALLERS: [&str; 4] = [REINDEX, ADOPT, ADMIN, COMPOSITION];
const ADAPTERS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/runtime_composition_architecture/content_adapters.txt"
));
const PROJECTION: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/runtime_composition_architecture/serving_projection.tsv"
));

static PRODUCTION: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    source_scan::production_files()
        .into_iter()
        .map(|file| (file.path, source_scan::code(&file.text)))
        .collect()
});
static WHITESPACE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u:\s)+").unwrap());

fn source(path: &str) -> &str {
    let code = PRODUCTION
        .get(path)
        .unwrap_or_else(|| panic!("missing production file {path}"));
    assert!(!kt::is_blank(code), "empty production file {path}");
    code
}

fn constructors(name: &str) -> Regex {
    let entry = match name {
        "SqlDelightIdMapRepository" | "SqlDelightRetirementRepository" => "(?:new|with_clock)",
        _ => "new",
    };
    Regex::new(&format!(r"\b{name}\s*::\s*{entry}\s*\(")).unwrap()
}

const INLINE_CSRF_KEY: &str = concat!(
    r"\bProxyCsrf\s*::\s*new\s*\(\s*(?:",
    r"vec\s*!\s*[\[\(\{]",
    r"|\[[^\]]*\]\s*\.\s*(?:to_vec|into)\s*\(",
    r"|Vec\s*::\s*(?:new|with_capacity)\s*\(",
    r"|Vec\s*::\s*from\s*\(\s*\[)",
);

fn count(code: &str, pattern: &str) -> usize {
    Regex::new(pattern).unwrap().find_iter(code).count()
}

fn assert_homes(pattern: &str, expected: &[(&str, usize)]) {
    let matcher = Regex::new(pattern).unwrap();
    let actual: BTreeMap<&str, usize> = PRODUCTION
        .iter()
        .map(|(path, code)| (path.as_str(), matcher.find_iter(code).count()))
        .filter(|(_, count)| *count > 0)
        .collect();
    assert_eq!(actual, expected.iter().copied().collect(), "{pattern}");
}

#[test]
fn the_shared_group_and_every_caller_are_present_with_one_non_vacuous_construction_inventory() {
    for path in
        CALLERS
            .into_iter()
            .chain([CONTENT, INDEX_FACTORY, SERVING, GUARDED, SECURITY, ROUTES])
    {
        source(path);
    }

    let adapter_counts: BTreeMap<&str, usize> = ADAPTERS
        .split_terminator('\n')
        .map(|adapter| {
            (
                adapter,
                constructors(adapter).find_iter(source(CONTENT)).count(),
            )
        })
        .collect();
    assert_eq!(adapter_counts.len(), 6);
    assert_eq!(adapter_counts.values().sum::<usize>(), adapter_counts.len());
    for (adapter, count) in adapter_counts {
        assert_eq!(count, 1, "{CONTENT} must construct {adapter} once");
    }

    let group = constructors("ContentRepositories");
    for path in CALLERS {
        assert_eq!(
            group.find_iter(source(path)).count(),
            1,
            "{path} must construct the shared group once"
        );
    }
}

#[test]
fn cli_callers_do_not_construct_concrete_content_adapters_directly() {
    let adapters: Vec<_> = ADAPTERS.split_terminator('\n').map(constructors).collect();
    assert_eq!(adapters.len(), 6);
    let violations: Vec<_> = CALLERS
        .into_iter()
        .flat_map(|path| {
            adapters.iter().flat_map(move |adapter| {
                adapter
                    .find_iter(source(path))
                    .map(move |call| format!("{path}: {} belongs in {CONTENT}", call.as_str()))
            })
        })
        .collect();
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn the_shared_index_runtime_owns_the_sole_production_index_builder_construction() {
    // `IndexBuilder::current(self)` is a qualified snapshot read through an existing builder.
    assert_homes(r"\bIndexBuilder\s*::\s*new\s*\(", &[(INDEX_FACTORY, 1)]);
    // The serving index shares a file with other composition stages.
    let composition = source(COMPOSITION);
    let index_module = composition
        .split_once("pub fn index_module(")
        .and_then(|(_, rest)| rest.split_once("\n}"))
        .expect("missing serving index module")
        .0;
    let observed_call = r"\bIndexRuntimeFactory::observed\s*\(";
    assert_eq!(count(composition, observed_call), 1);
    assert_eq!(count(index_module, observed_call), 1);
    assert_eq!(
        count(
            source(REINDEX),
            r"\bIndexRuntimeFactory::offline_reindex\s*\("
        ),
        1
    );

    let factory = source(INDEX_FACTORY);
    assert_eq!(count(factory, r"\b(?:koin|Koin)\b"), 0);
    // Typed collection `.get()` calls are ordinary data reads. Guard unqualified or generic
    // service lookups, and the two dedicated container lookup names in either spelling.
    assert_eq!(
        count(
            factory,
            r"(?m)(?:^|[^.\w])get\s*\(|\bget\s*::\s*<|\b(?:getAll|get_all|getOrNull|get_or_null)\s*(?:::|<|\()"
        ),
        0,
    );
}

#[test]
fn serving_runtime_has_one_declaration_one_scoped_construction_and_a_concrete_projection() {
    assert_homes(r"\bstruct\s+ServingRuntime\b", &[(SERVING, 1)]);
    assert_homes(SERVING_CONSTRUCTION, &[(COMPOSITION, 1)]);
    let serving_token = Regex::new(r"\bServingRuntime\b").unwrap();
    let token_homes: BTreeSet<_> = PRODUCTION
        .iter()
        .filter(|(_, code)| serving_token.is_match(code))
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(token_homes, BTreeSet::from([SERVING, COMPOSITION, GUARDED]),);
    assert_homes(r"\b(?:single|get)\s*(?:::)?\s*<\s*ServingRuntime\b", &[]);
    assert_homes(r"\bbuild_route_context\s*\(", &[]);
    assert_homes(
        r"\bbuild_guarded_application\s*\(",
        &[(GUARDED, 1), (COMPOSITION, 1)],
    );

    let rest = WHITESPACE.replace_all(source(COMPOSITION), " ");
    let start = "let parts = build_route_parts(Box::new(|| {";
    let end = "after_route_parts_built(&parts)";
    assert_eq!(rest.matches(start).count(), 1);
    assert_eq!(rest.matches(end).count(), 1);
    let (_, after_start) = rest.split_once(start).unwrap();
    let (projection, _) = after_start
        .split_once(end)
        .expect("the callback follows assembly");
    assert_eq!(count(projection, SERVING_CONSTRUCTION), 1);
    assert_eq!(
        projection.matches("on_serving_runtime_collected(").count(),
        1
    );

    let guarded = WHITESPACE.replace_all(source(GUARDED), " ");
    let security = WHITESPACE.replace_all(source(SECURITY), " ");
    let routes = WHITESPACE.replace_all(source(ROUTES), " ");
    let mut projection_tail = projection;
    let mut cases = BTreeMap::new();
    for line in PROJECTION.split_terminator('\n') {
        let (scope, expected) = line.split_once('\t').unwrap();
        *cases.entry(scope).or_insert(0) += 1;
        let code = match scope {
            "assembly-order" => {
                projection_tail = projection_tail
                    .split_once(expected)
                    .unwrap_or_else(|| {
                        panic!("missing or out of order in serving assembly: {expected}")
                    })
                    .1;
                continue;
            }
            "guarded" => &guarded,
            "security" => &security,
            "route" => &routes,
            _ => panic!("unknown projection scope {scope}"),
        };
        assert!(code.contains(expected), "{scope}: missing {expected}");
    }
    assert_eq!(
        cases,
        BTreeMap::from([
            ("assembly-order", 4),
            ("guarded", 23),
            ("security", 9),
            ("route", 10)
        ])
    );

    // The five temporary groups are inlined into the guarded projection. Only that factory
    // can construct the route input and service groups through the HTTP crate's restricted API.
    for group in ["RouteInputs", "Services", "RouteParts"] {
        assert_homes(&format!(r"\bstruct\s+{group}\b"), &[(ROUTES, 1)]);
        assert_homes(&format!(r"\b{group}\s*::\s*new\s*\("), &[(GUARDED, 1)]);
    }

    let signature = security.split_once("pub fn security_assembly(").unwrap().1;
    let (parameters, _) = signature.split_once(") -> SecurityAssembly").unwrap();
    for input in [
        "extract",
        "builtin_auth_enabled",
        "proxy_auth_enabled",
        "proxy_secret",
        "proxy_identity_header",
        "trusted_proxy_cidrs",
    ] {
        assert!(
            !parameters.contains(input),
            "security assembly accepts {input} independently"
        );
    }
    assert_eq!(
        count(source(SECURITY), r"\b(?:Display|ToString|to_string)\b"),
        0
    );

    assert_homes(r"\bfixed_principal\s*\(", &[]);
    assert_homes(r"\bwith_extract\s*\(", &[(ROUTES, 1)]);
    assert_homes(INLINE_CSRF_KEY, &[]);
}

mod rust_only {
    use super::*;

    #[test]
    fn matchers_distinguish_adapter_constructors_and_inline_csrf_keys() {
        let adapter = constructors("SqlDelightIdMapRepository");
        assert!(adapter.is_match("SqlDelightIdMapRepository :: new (db)"));
        assert!(adapter.is_match("SqlDelightIdMapRepository::with_clock(db, clock)"));
        assert!(!adapter.is_match("SqlDelightIdMapRepository::find_by_id(&repo, id)"));

        let serving = Regex::new(SERVING_CONSTRUCTION).unwrap();
        assert!(serving.is_match("let serving: ServingRuntime = ServingRuntime {"));
        assert!(!serving.is_match("let borrowed: &ServingRuntime = &serving;"));

        let inline_key = Regex::new(INLINE_CSRF_KEY).unwrap();
        assert!(inline_key.is_match("ProxyCsrf :: new (vec![0; 32])"));
        assert!(inline_key.is_match("ProxyCsrf::new([0; 32].to_vec())"));
        assert!(inline_key.is_match("ProxyCsrf::new(Vec::from([0; 32]))"));
        assert!(!inline_key.is_match("ProxyCsrf::new(persisted_key()?)"));
    }
}
