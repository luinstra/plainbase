//! Port of `ConfigSeparationArchitectureTest.kt`.
//!
//! The scans guard known source patterns at the config and network boundaries. Dependency call
//! traces still matter when a new operation is hidden behind a helper.

#[path = "support/command.rs"]
pub mod command;

use std::sync::LazyLock;

use command::references_token;
use command::source_scan::{self, SourceFile};
use plainbase_domain::kt;
use regex::Regex;

const CONFIG: &str = "plainbase-config/src/";
const NET: &str = "net/";
const ADDRESS: &str = "net/remote_address.rs";
const POLICY: &str = "transport_security_policy.rs";
const PLAINBASE: &str = "plainbase_config.rs";
const INSPECTOR: &str = "config_boot_inspector.rs";
const LOADER: &str = "config_loader.rs";
const DECODER: &str = "config_decoder.rs";
const TOML_WRITER: &str = "managed_roots_file.rs";
const VALUE_FILES: &[&str] = &[
    "config_source.rs",
    "storage_config.rs",
    "roots_config.rs",
    "git_config.rs",
    "auth_config.rs",
    "config_value_policy.rs",
    PLAINBASE,
    "theme_config.rs",
    "resolved_state_paths.rs",
    "config_input_catalog.rs",
    "config_input_provenance.rs",
];

const INSPECTOR_READS: &[&str] = &[
    "exists",
    "try_exists",
    "is_file",
    "is_dir",
    "is_symlink",
    "metadata",
    "symlink_metadata",
    "canonicalize",
    "access",
    "current_dir",
];

const EFFECTS: &[&str] = &[
    "FileExt",
    "OpenOptions",
    "read_to_string",
    "read_to_end",
    "write_all",
    "read_dir",
    "read_link",
    "remove_dir",
    "remove_dir_all",
    "remove_file",
    "rename",
    "create_dir",
    "create_dir_all",
    "tempdir",
    "tempdir_in",
    "TempDir",
    "NamedTempFile",
    "copy",
    "symlink",
    "hard_link",
    "set_permissions",
    "Command",
    "TcpListener",
    "TcpStream",
    "UdpSocket",
    "HttpClient",
    "ToSocketAddrs",
    "to_socket_addrs",
    "lookup_host",
    "getaddrinfo",
    "gethostname",
    "transaction",
    "AppDb",
    "Database",
    "tracing",
    "log",
    "Logger",
    "Subscriber",
    "println",
    "print",
    "eprintln",
    "eprint",
    "stdout",
    "stderr",
    "var",
    "var_os",
    "vars",
    "vars_os",
];

const INSPECTOR_FORBIDDEN: &[&str] = &[
    "ConfigLoader",
    "ConfigDecoder",
    "ConfigSources",
    "TomlTree",
    "toml_edit",
    "toml_parser",
    "from_env",
    "from_env_and_file",
    "from_env_and_candidate_roots",
    "load_for_command",
    "load_managed_roots",
    "DataDirLock",
    "RootAvailability",
    "HistoryProvider",
    "prepare_root_boot_inputs",
    "hydrate",
    "write",
    "open",
    "create",
    "delete",
    "truncate",
    "set_len",
    "sync_all",
    "sync_data",
    "process",
    "exec",
    "spawn",
    "start",
    "wait",
    "Socket",
    "SocketAddr",
    "Runtime",
    "CommandOutput",
];

const TOML_PARSER: &str = concat!(
    r"\b(?:toml\s*::|(?:use|extern\s+crate)\s+toml\b)",
    r"|\b(?:toml_parser|parse_operator|parse_candidate)\b",
    r"|\bTomlTree\s*::\s*parse\b",
);
const TOML_TYPES: &[&str] = &[
    "toml_edit",
    "toml_parser",
    "TomlTree",
    "TomlTable",
    "TomlNode",
    "TomlValue",
    "TomlParseError",
    "TomlPosition",
    "ConfigSources",
];

static SOURCES: LazyLock<Vec<SourceFile>> = LazyLock::new(|| {
    source_scan::production_files()
        .into_iter()
        .map(|file| SourceFile {
            path: file.path,
            text: source_scan::code(&file.text),
        })
        .collect()
});

static LOG_CALL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:warn|error|debug|trace|info|event)\s*!").unwrap());
static FS_PATH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bfs\s*::").unwrap());
static FS_READ_BYTES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:\bfs\s*::\s*|\.\s*)read\b").unwrap());

fn config_files() -> impl Iterator<Item = (&'static str, &'static str)> {
    SOURCES.iter().filter_map(|file| {
        file.path
            .strip_prefix(CONFIG)
            .map(|path| (path, file.text.as_str()))
    })
}

fn config(name: &str) -> &'static str {
    let (_, code) = config_files()
        .find(|(path, _)| *path == name)
        .unwrap_or_else(|| panic!("missing {CONFIG}{name}"));
    assert!(!kt::is_blank(code), "{CONFIG}{name} is empty");
    code
}

fn assert_owner(home: &str, kind: &str, name: &str) {
    let declaration = Regex::new(&format!(
        r"(?m)^[\t ]*(?:pub(?:\([^)]*\))?\s+)?{kind}\s+{name}\b"
    ))
    .unwrap();
    assert_eq!(
        declaration.find_iter(config(home)).count(),
        1,
        "{home}: {name}"
    );
}

fn assert_patterns(code: &str, patterns: &[&str]) {
    for pattern in patterns {
        assert!(
            Regex::new(pattern).unwrap().is_match(code),
            "missing {pattern}"
        );
    }
}

fn forbidden_tokens<'a>(code: &str, tokens: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    tokens
        .into_iter()
        .filter(|token| references_token(code, token))
        .collect()
}

#[test]
fn config_and_net_scans_are_nonempty_and_the_address_policy_homes_are_unique() {
    assert!(config_files().any(|(path, _)| !path.starts_with(NET)));
    assert!(config_files().any(|(path, _)| path.starts_with(NET)));
    config(ADDRESS);
    config(POLICY);
    assert!(!SOURCES.iter().any(|file| {
        file.path.starts_with("plainbase-http/") && file.name() == "remote_address.rs"
    }));
    assert_owner(ADDRESS, "struct", "RemoteAddress");
    assert_owner(POLICY, "struct", "TransportSecurityPolicy");
    assert_owner(POLICY, "struct", "TransportSecurityValues");
}

#[test]
fn each_value_policy_loader_decoder_and_address_owner_has_one_nonempty_home() {
    for file in VALUE_FILES
        .iter()
        .copied()
        .chain([LOADER, DECODER, ADDRESS])
    {
        config(file);
    }
    for (file, kind, name) in [
        ("config_source.rs", "enum", "ConfigSource"),
        ("storage_config.rs", "enum", "StorageBackend"),
        ("storage_config.rs", "struct", "StorageConfig"),
        ("roots_config.rs", "struct", "RootsConfig"),
        ("git_config.rs", "struct", "GitConfig"),
        ("auth_config.rs", "enum", "AuthMode"),
        ("auth_config.rs", "struct", "AuthConfig"),
        ("config_value_policy.rs", "struct", "ConfigValuePolicy"),
        (PLAINBASE, "struct", "PlainbaseConfig"),
        ("theme_config.rs", "struct", "ThemeConfig"),
        (LOADER, "struct", "ConfigLoader"),
        (DECODER, "struct", "ConfigDecoder"),
        (DECODER, "struct", "RootsConfigParser"),
        (ADDRESS, "struct", "RemoteAddress"),
    ] {
        assert_owner(file, kind, name);
    }
    // Companion eligibility went away with the companion protocol.
    assert!(!config_files().any(|(path, _)| path == "companion_eligibility.rs"));
    assert_patterns(
        config("config_value_policy.rs"),
        &[
            r"fn\s+storage_warnings\(config: &PlainbaseConfig\)\s*->\s*Vec<String>",
            r"fn\s+theme_warnings\(config: &PlainbaseConfig\)\s*->\s*Vec<String>",
            r"fn\s+ignored_content_dir_warning\(config: &PlainbaseConfig\)\s*->\s*Option<String>",
            r"fn\s+editable_glob_warnings\(config: &PlainbaseConfig\)\s*->\s*Vec<String>",
        ],
    );
}

#[test]
fn config_and_net_production_code_do_not_depend_on_ktor_or_http() {
    let http = Regex::new(concat!(
        r"\b(?:plainbase_http|axum|http|hyper|hyper_util|http_body|http_body_util|tower|tower_http)\s*::",
        r"|\b(?:use|extern\s+crate)\s+(?:plainbase_http|axum|http|hyper|hyper_util|http_body|http_body_util|tower|tower_http)\b",
    ))
    .unwrap();
    let violations: Vec<_> = config_files()
        .flat_map(|(file, code)| http.find_iter(code).map(move |hit| (file, hit.as_str())))
        .collect();
    assert!(violations.is_empty(), "{violations:?}");
}

#[test]
fn boot_inspection_has_one_nonempty_stateless_owner() {
    assert_owner(INSPECTOR, "struct", "ConfigBootInspector");
    assert_patterns(
        config(INSPECTOR),
        &[
            r"(?m)^pub struct ConfigBootInspector;",
            r"fn\s+require_content_dir\(\s*config: &PlainbaseConfig,?\s*\)\s*->\s*Result<&Path, ConfigBootInspectionError>",
            r"fn\s+boot_refusals\(\s*config: &PlainbaseConfig,?\s*\)\s*->\s*Result<Vec<BootRefusal>, ConfigBootInspectionError>",
            r"fn\s+roots_warnings\(\s*config: &PlainbaseConfig,?\s*\)\s*->\s*Result<Vec<String>, ConfigBootInspectionError>",
        ],
    );
    let removed_apis = [
        "from_env",
        "data_dir_from",
        "from_env_and_file",
        "from_env_and_candidate_roots",
        "load_for_command",
        "require_content_dir",
        "boot_refusals",
        "storage_warnings",
        "roots_warnings",
        "bind_guard_refusal",
        "is_non_loopback_bind",
        "secure_cookie",
        "mcp_host_allowlist",
        "mcp_origin_allowlist",
        "agent_direct_commit_globs",
        "is_absolute_http_url",
        "is_https_url",
    ];
    let code = config(PLAINBASE);
    for api in removed_apis {
        assert!(
            !Regex::new(&format!(r"\bfn\s+{api}\b"))
                .unwrap()
                .is_match(code),
            "{api}"
        );
    }
    let forbidden = [
        "ConfigLoader",
        "ConfigDecoder",
        "ConfigSources",
        "ConfigValuePolicy",
        "ConfigBootInspector",
        "TransportSecurityPolicy",
        "var",
        "var_os",
        "vars",
        "vars_os",
    ];
    let violations = forbidden_tokens(code, removed_apis.into_iter().chain(forbidden));
    assert!(violations.is_empty(), "{violations:?}");
}

fn inspector_violations(code: &str) -> Vec<&'static str> {
    let mut found = forbidden_tokens(code, EFFECTS.iter().chain(INSPECTOR_FORBIDDEN).copied());
    found.extend(
        FS_READ_BYTES
            .is_match(code)
            .then_some("filesystem byte read"),
    );
    found.extend(LOG_CALL.is_match(code).then_some("logging macro"));
    found
}

#[test]
fn the_boot_inspector_is_read_only_and_does_not_load_wire_log_or_mutate() {
    let code = config(INSPECTOR);
    let violations = inspector_violations(code);
    assert!(violations.is_empty(), "{violations:?}");
    assert_patterns(
        code,
        &[
            r"\.is_dir\(",
            r"access\(",
            r"Access::READ_OK",
            r"Access::EXEC_OK",
            r"\.canonicalize\(",
        ],
    );
    // The writer's backup warning disappeared with the non-atomic promotion fallback.
    assert!(!references_token(code, "ManagedRootsFile"));
    assert!(!references_token(code, "LEGACY_MANAGED_ROOTS_BACKUP_FILE"));
}

#[test]
fn the_inspector_guard_catches_spaced_calls_callable_references_and_compatibility_routes() {
    let probes = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/config_separation_architecture/inspector-controls.tsv"
    ));
    assert_eq!(probes.lines().count(), 5);
    for row in probes.lines() {
        let (source, expected) = row.split_once('\t').expect("probe and forbidden token");
        assert!(references_token(source, expected), "{source}");
        assert!(inspector_violations(source).contains(&expected), "{source}");
    }
}

#[test]
fn net_production_code_does_not_depend_on_config() {
    let violations: Vec<_> = config_files()
        .filter(|(path, _)| path.starts_with(NET))
        .filter(|(file, code)| depends_on_config(file, code))
        .map(|(file, _)| file)
        .collect();
    assert!(violations.is_empty(), "{violations:?}");
}

fn depends_on_config(file: &str, code: &str) -> bool {
    static PATH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\b(?:(?:crate|plainbase_config)\s*::\s*|(?:super\s*::\s*)+)").unwrap()
    });
    static ROOT_ALIAS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\b(?:crate|plainbase_config)\s+as\b").unwrap());
    let module_depth = file.matches('/').count() + usize::from(!file.ends_with("/mod.rs"));
    ROOT_ALIAS.is_match(code)
        || PATH.find_iter(code).any(|path| {
            let parents = path.as_str().matches("super").count();
            (parents == 0 || parents >= module_depth) && leaves_net(&code[path.end()..])
        })
}

fn leaves_net(path: &str) -> bool {
    if let Some(group) = path.strip_prefix('{') {
        let mut depth = 0;
        let mut start = 0;
        for (index, byte) in group.bytes().enumerate() {
            match byte {
                b'{' => depth += 1,
                b'}' if depth > 0 => depth -= 1,
                b',' | b'}' if depth == 0 => {
                    let item = group[start..index].trim();
                    if !item.is_empty() && leaves_net(item) {
                        return true;
                    }
                    if byte == b'}' {
                        return false;
                    }
                    start = index + 1;
                }
                _ => {}
            }
        }
    }
    // Any root item outside the net module reaches across the boundary, including aliases and globs.
    let name = path.strip_prefix("r#").unwrap_or(path);
    name.split(|ch: char| !ch.is_alphanumeric() && ch != '_')
        .next()
        != Some("net")
}

mod rust_only {
    use super::*;

    #[test]
    fn net_boundary_matcher_follows_root_paths_and_grouped_sibling_imports() {
        for (file, code, forbidden) in [
            ("net/mod.rs", "use super::managed_roots_file;", true),
            (
                "net/address.rs",
                "use super::super::invocation_inputs;",
                true,
            ),
            ("net/address.rs", "use crate::FutureConfig as Config;", true),
            (
                "net/address.rs",
                "use crate::{net::{self, Address}, managed_roots_file as roots};",
                true,
            ),
            ("net/address.rs", "use crate::{net::Address, *};", true),
            ("net/address.rs", "use {crate as config, std::net};", true),
            (
                "net/address.rs",
                "use crate::{net::{self, Address}};",
                false,
            ),
            ("net/address.rs", "use super::other_net_module;", false),
            ("net/address.rs", "use std::net::IpAddr;", false),
        ] {
            assert_eq!(depends_on_config(file, code), forbidden, "{file}: {code}");
        }
    }
}

fn effects(code: &str) -> Vec<&'static str> {
    let mut found = forbidden_tokens(code, EFFECTS.iter().chain(INSPECTOR_READS).copied());
    found.extend(FS_PATH.is_match(code).then_some("filesystem module"));
    found.extend(LOG_CALL.is_match(code).then_some("logging macro"));
    found
}

#[test]
fn the_landed_policy_and_address_files_stay_free_of_effectful_operations() {
    for file in [POLICY, ADDRESS] {
        let code = config(file);
        let violations = effects(code);
        assert!(violations.is_empty(), "{file}: {violations:?}");
    }
}

#[test]
fn pure_config_owners_stay_free_of_parsing_filesystem_logging_and_wiring_effects() {
    let parser = Regex::new(TOML_PARSER).unwrap();
    for file in VALUE_FILES.iter().copied().chain([DECODER]) {
        let code = config(file);
        let violations = effects(code);
        assert!(violations.is_empty(), "{file}: {violations:?}");
        let wiring = forbidden_tokens(
            code,
            [
                "ConfigLoader",
                "DataDirLock",
                "ServerResources",
                "prepare_root_boot_inputs",
                "ConfigFactory",
                "parseFile",
                "parseString",
                "toml_edit",
            ],
        );
        assert!(wiring.is_empty(), "{file}: {wiring:?}");
        assert!(!parser.is_match(code), "{file} parses TOML");
    }
}

#[test]
fn hocon_parsing_and_config_sources_have_one_loader_decoder_ownership_path() {
    for file in VALUE_FILES {
        let references = forbidden_tokens(config(file), TOML_TYPES.iter().copied());
        assert!(references.is_empty(), "{file}: {references:?}");
    }

    let owners = |pattern: &Regex| {
        SOURCES
            .iter()
            .filter(|file| pattern.is_match(&file.text))
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        owners(&Regex::new(r"\bConfigSources\b").unwrap()),
        [format!("{CONFIG}{DECODER}"), format!("{CONFIG}{LOADER}")]
    );

    let decoder = config(DECODER);
    let forbidden = forbidden_tokens(
        decoder,
        ["ConfigLoader", "resolve", "resolve_with", "resolveWith"],
    );
    assert!(forbidden.is_empty(), "{forbidden:?}");
    let calls = Regex::new(r"\bConfigDecoder\s*::\s*\w+").unwrap();
    assert!(!calls.is_match(decoder));
    let decoder_calls: Vec<_> = SOURCES
        .iter()
        .flat_map(|file| calls.find_iter(&file.text).map(|_| file.path.as_str()))
        .collect();
    // Environment-only loading decodes directly. The file and candidate routes share from_sources.
    let loader_path = format!("{CONFIG}{LOADER}");
    assert_eq!(decoder_calls, [loader_path.as_str(); 2]);

    let parser = Regex::new(TOML_PARSER).unwrap();
    assert_eq!(owners(&parser), [format!("{CONFIG}{LOADER}")]);
    // Managed roots serialization uses TOML values to write bytes. It has no parser entry point.
    let library = Regex::new(r"\b(?:toml_edit|toml_parser)\b").unwrap();
    assert_eq!(
        owners(&library),
        [
            format!("{CONFIG}{LOADER}"),
            format!("{CONFIG}{TOML_WRITER}")
        ]
    );
    let writer_parsing = forbidden_tokens(
        config(TOML_WRITER),
        [
            "TomlTree",
            "Document",
            "DocumentMut",
            "parse",
            "parse_document",
            "from_str",
        ],
    );
    assert!(writer_parsing.is_empty(), "{writer_parsing:?}");
    assert_patterns(
        config(LOADER),
        &[
            r"Document::parse\(source\)",
            r"parse_document\(&tokens,",
            r"TomlTree::parse\(path, &bytes\)",
            r"TomlTree::parse\(Path::new\(CANDIDATE_ORIGIN\), text.as_bytes\(\)\)",
            r"TomlTree::parse\(&live, &bytes\)",
        ],
    );
}
