//! Port of `server/src/main/kotlin/com/plainbase/frameworks/cli/S3SmokeCommand.kt`.

use std::collections::HashMap;
use std::error::Error;
use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{CommandFactory, Parser};
use plainbase_config::ConfigValuePolicy;
use plainbase_domain::compat;
use plainbase_fs::close_file;
use plainbase_objectstore::{
    ClientError, ListResponseParser, ObjectIo, ObjectStoreClient, PutCondition, PutOutcome,
    S3Addressing, S3ClientConfig, S3ObjectClient, S3WireKey, Stored, for_each_listed_object,
};

use crate::cli::argv::{TailKind, parse_tail};
use crate::cli::{CommandOutput, CommandOutputError};

const USAGE: &str =
    "usage: plainbase s3-smoke  (config via PLAINBASE_SMOKE_* env - see S3SmokeCommand)";
const REQUIRED: [&str; 5] = [
    "PLAINBASE_SMOKE_ENDPOINT",
    "PLAINBASE_SMOKE_REGION",
    "PLAINBASE_SMOKE_BUCKET",
    "PLAINBASE_SMOKE_ACCESS_KEY_ID",
    "PLAINBASE_SMOKE_SECRET_ACCESS_KEY",
];

/// Hidden credentialed probe for a dedicated scratch bucket, with platform TLS validation enabled.
/// Credentials come only from the environment because argv is visible in process listings.
/// Each invocation uses a unique prefix; a short-expiry bucket lifecycle rule backs up cleanup.
/// Run the produced binary on each release platform to qualify its actual TLS trust material.
/// The soak result is diagnostic and never changes the exit code; cleanup survivors do.
#[derive(Debug)]
pub struct S3SmokeCommand;

#[derive(Debug, Parser)]
#[command(name = "plainbase s3-smoke", disable_help_flag = true)]
struct S3SmokeArgs {}

impl S3SmokeCommand {
    pub fn run_as_main(args: &[OsString], output: &dyn CommandOutput) -> Result<i32, S3SmokeError> {
        use std::os::unix::ffi::OsStrExt;
        // Decode process environment bytes leniently like the JVM rather than panicking on invalid UTF-8.
        let env = std::env::vars_os()
            .map(|(key, value)| {
                (
                    compat::decode_to_string(key.as_bytes()),
                    compat::decode_to_string(value.as_bytes()),
                )
            })
            .collect();
        Self::run(args, &env, output)
    }

    /// Returns 0 for success, 1 for a failed probe or cleanup, and 2 for invalid usage.
    /// Construction and output failures outside the probe catches remain typed errors for the caller.
    pub fn run(
        args: &[OsString],
        env: &HashMap<String, String>,
        output: &dyn CommandOutput,
    ) -> Result<i32, S3SmokeError> {
        if parse_tail::<S3SmokeArgs>(None, args, TailKind::Empty).is_err() {
            output.error(&S3SmokeArgs::command().render_usage().to_string())?;
            return Ok(2);
        }
        let Some(config) = config_from(env, output)? else {
            return Ok(2);
        };
        let capture_dir = env
            .get("PLAINBASE_SMOKE_CAPTURE_DIR")
            .map(|raw| capture_path(raw));
        let Some(soak_gets) = soak_gets_from(env, output)? else {
            return Ok(2);
        };
        let prefix = format!("smoke-{}/", uuid::Uuid::new_v4());
        output.result(
            &format!(
                "s3-smoke: endpoint={} bucket={} region={}",
                config.endpoint, config.bucket, config.region
            ),
            true,
        )?;
        let addressing = match config.addressing {
            S3Addressing::PathStyle => "path_style",
            S3Addressing::VirtualHost => "virtual_host",
        };
        output.result(
            &format!("s3-smoke: addressing={addressing} prefix={prefix} runtime=rust"),
            true,
        )?;

        // The command drives its single asynchronous sequence on its own OS thread. The transport
        // still owns TLS, deadlines and name resolution; no server executor is involved.
        let io = Arc::new(ObjectIo::new()?);
        let client = S3ObjectClient::new(config, io)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()?;
        let result = runtime.block_on(run_probes(
            &client,
            &prefix,
            capture_dir.as_deref(),
            soak_gets,
            output,
        ));
        client.close();
        result
    }
}

fn capture_path(raw: &str) -> PathBuf {
    // JVM Path.of collapses separators but preserves dot segments without resolving the path.
    let mut path = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch != '/' || !path.ends_with('/') {
            path.push(ch);
        }
    }
    if path.len() > 1 && path.ends_with('/') {
        path.pop();
    }
    path.into()
}

fn create_capture_directories(dir: &Path) -> Result<(), S3SmokeError> {
    use std::ffi::OsStr;
    use std::io::ErrorKind;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Component;

    fn create_and_check(path: &Path) -> Result<(), S3SmokeError> {
        std::fs::create_dir(path)
            .or_else(|error| {
                if error.kind() == ErrorKind::AlreadyExists && path.is_dir() {
                    Ok(())
                } else {
                    Err(error)
                }
            })
            .map_err(|error| S3SmokeError::CaptureIo {
                path: path.to_owned(),
                error,
            })
    }

    fn parent(path: &Path) -> Option<&Path> {
        let bytes = path.as_os_str().as_bytes();
        if bytes == b"/" {
            return None;
        }
        let at = bytes.iter().rposition(|byte| *byte == b'/')?;
        Some(Path::new(OsStr::from_bytes(&bytes[..at.max(1)])))
    }

    fn normalized(path: &Path) -> Vec<Component<'_>> {
        let mut parts = Vec::new();
        for part in path.components() {
            match part {
                Component::CurDir => {}
                Component::ParentDir => {
                    if parts.len() > 1 {
                        parts.pop();
                    }
                }
                _ => parts.push(part),
            }
        }
        parts
    }

    // Files.createDirectories first tries the original path, then relativizes against an existing ancestor.
    match create_and_check(dir) {
        Ok(()) => return Ok(()),
        Err(S3SmokeError::CaptureIo { ref error, .. })
            if error.kind() != ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let absolute = if dir.is_absolute() {
        dir.to_owned()
    } else {
        std::env::current_dir()?.join(dir)
    };
    let mut ancestor = parent(&absolute);
    let ancestor = loop {
        let Some(path) = ancestor else {
            return Err(S3SmokeError::CaptureIo {
                path: absolute,
                error: std::io::Error::other("Unable to determine if root directory exists"),
            });
        };
        match std::fs::metadata(path) {
            Ok(_) => break path,
            Err(error) if error.kind() == ErrorKind::NotFound => ancestor = parent(path),
            Err(error) => {
                return Err(S3SmokeError::CaptureIo {
                    path: path.to_owned(),
                    error,
                });
            }
        }
    };
    let base = normalized(ancestor);
    let target = normalized(&absolute);
    let common = base.iter().zip(&target).take_while(|(a, b)| a == b).count();
    let mut child = ancestor.to_owned();
    for part in std::iter::repeat_n(OsStr::new(".."), base.len() - common)
        .chain(target[common..].iter().map(|part| part.as_os_str()))
    {
        child.push(part);
        create_and_check(&child)?;
    }
    Ok(())
}

fn write_capture_page(
    path: PathBuf,
    raw: &str,
    write: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
    close: impl FnOnce(File) -> io::Result<()>,
) -> Result<(), S3SmokeError> {
    let mut file = File::create(&path).map_err(|error| S3SmokeError::CaptureIo {
        path: path.clone(),
        error,
    })?;
    let written = write(&mut file, raw.as_bytes());
    let closed = close(file);
    written
        .and(closed)
        .map_err(|error| S3SmokeError::CaptureWriteIo { path, error })
}

async fn run_probes(
    client: &S3ObjectClient,
    prefix: &str,
    capture_dir: Option<&Path>,
    soak_gets: i32,
    output: &dyn CommandOutput,
) -> Result<i32, S3SmokeError> {
    let ops_passed = match probes(client, prefix, capture_dir, output).await {
        Ok(()) => true,
        Err(error) => {
            output.result(&format!("FAIL  {}", error.chain()), true)?;
            false
        }
    };
    if soak_gets > 0 {
        soak(client, prefix, soak_gets, output).await?;
    }
    // A raw re-LIST detects bad decoding even when DELETE of the wrong key returned success.
    // Survivors are a failure, not a best-effort warning; lifecycle expiry is only a backstop.
    let cleaned_up = match cleanup(client, prefix).await {
        Ok(()) => true,
        Err(error) => {
            output.result(
                &format!("FAIL  cleanup left keys under {prefix} ({})", error.chain()),
                true,
            )?;
            false
        }
    };
    if ops_passed && cleaned_up {
        output.result(
            "s3-smoke OK - record the codes above in .crew/plans/sp1-conditional-write-findings.md",
            true,
        )?;
        Ok(0)
    } else {
        Ok(1)
    }
}

async fn probes(
    client: &S3ObjectClient,
    prefix: &str,
    capture_dir: Option<&Path>,
    output: &dyn CommandOutput,
) -> Result<(), S3SmokeError> {
    let key = format!("{prefix}page.md");
    let v1 = b"# smoke v1\n";
    let v2 = b"# smoke v2\n";
    let v3 = b"# smoke v3\n";
    check(client.head(&key).await?.is_none(), || {
        "HEAD of an absent key did not 404".into()
    })?;
    pass("head-missing", "HEAD absent key -> 404 (null)", output)?;
    let created = stored(
        client
            .put(
                &key,
                v1,
                PutCondition::IfAbsent,
                Some("text/markdown"),
                None,
            )
            .await?,
        "If-None-Match:* create",
    )?;
    pass(
        "create-if-absent",
        &format!("PUT If-None-Match:* -> stored, etag={}", created.etag),
        output,
    )?;
    let exists = client
        .put(&key, v2, PutCondition::IfAbsent, None, None)
        .await?;
    pass(
        "create-exists",
        &format!(
            "PUT If-None-Match:* on an EXISTING key -> {}",
            describe_refusal(exists, "second exclusive create")?
        ),
        output,
    )?;
    let fetched = or_fail(client.get(&key, None).await?, "GET after create")?;
    check(fetched.bytes == v1, || {
        "GET returned different bytes than the create wrote".into()
    })?;
    check(fetched.etag == created.etag, || {
        format!("GET etag {} != PUT etag {}", fetched.etag, created.etag)
    })?;
    pass(
        "get-roundtrip",
        &format!("GET -> {} bytes, etag matches the PUT response", v1.len()),
        output,
    )?;
    let stat = or_fail(client.head(&key).await?, "HEAD after create")?;
    check(stat.etag == created.etag, || {
        format!("HEAD etag {} != PUT etag {}", stat.etag, created.etag)
    })?;
    pass(
        "head-etag",
        &format!("HEAD -> etag matches, size={}", stat.size),
        output,
    )?;
    let replaced = stored(
        client
            .put(
                &key,
                v2,
                PutCondition::IfMatch {
                    etag: created.etag.clone(),
                },
                None,
                None,
            )
            .await?,
        "CAS replace with the current etag",
    )?;
    pass(
        "cas-replace",
        &format!("PUT If-Match(current) -> stored, etag={}", replaced.etag),
        output,
    )?;
    let stale = client
        .put(
            &key,
            v3,
            PutCondition::IfMatch { etag: created.etag },
            None,
            None,
        )
        .await?;
    pass(
        "cas-stale",
        &format!(
            "PUT If-Match(STALE) -> {}",
            describe_refusal(stale, "stale CAS")?
        ),
        output,
    )?;
    let after_stale = or_fail(client.get(&key, None).await?, "GET after refused CAS")?;
    check(
        after_stale.bytes == v2 && after_stale.etag == replaced.etag,
        || "a REFUSED CAS mutated the object".into(),
    )?;
    pass(
        "cas-stale-intact",
        "the refused CAS left bytes + etag untouched",
        output,
    )?;
    let unconditional = stored(
        client.put(&key, v3, PutCondition::None, None, None).await?,
        "unconditional PUT",
    )?;
    pass(
        "put-unconditional",
        &format!("PUT (no condition) -> stored, etag={}", unconditional.etag),
        output,
    )?;

    // Space, Unicode, '&', '$' and '+' exercise the provider's URL-encoded LIST keys.
    let hostile_key = format!("{prefix}dir/ünicode & $pecial+key.md");
    stored(
        client
            .put(&hostile_key, v1, PutCondition::IfAbsent, None, None)
            .await?,
        "hostile-key create",
    )?;
    check(
        or_fail(client.get(&hostile_key, None).await?, "hostile-key GET")?.bytes == v1,
        || "hostile-key GET bytes drifted".into(),
    )?;
    pass(
        "hostile-key",
        "PUT+GET round-trip of a space/unicode/&/$/+ key",
        output,
    )?;
    stored(
        client
            .put(
                &format!("{prefix}b.md"),
                v1,
                PutCondition::IfAbsent,
                None,
                None,
            )
            .await?,
        "pagination seed b",
    )?;
    stored(
        client
            .put(
                &format!("{prefix}c.md"),
                v1,
                PutCondition::IfAbsent,
                None,
                None,
            )
            .await?,
        "pagination seed c",
    )?;

    // Raw capture needs bodies and a forced small page size, which the parsed-entry helper hides.
    if let Some(dir) = capture_dir {
        create_capture_directories(dir)?;
    }
    let mut pages = Vec::new();
    let mut token = None;
    loop {
        let raw = client.list_raw(prefix, token.as_deref(), Some(2)).await?;
        pages.push(raw);
        let raw = &pages[pages.len() - 1];
        // Save before parsing so a refusal cannot discard the evidence needed to diagnose it.
        if let Some(dir) = capture_dir {
            let path = dir.join(format!("list-page-{}.xml", pages.len()));
            write_capture_page(path, raw, File::write_all, close_file)?;
        }
        let page = ListResponseParser::parse(raw).map_err(ClientError::from)?;
        if !page.is_truncated {
            break;
        }
        token = page.next_continuation_token;
    }
    if let Some(dir) = capture_dir {
        pass(
            "captures",
            &format!(
                "wrote {} raw LIST bodies to {} (record as ListResponseParser goldens)",
                pages.len(),
                dir.display()
            ),
            output,
        )?;
    }
    let mut listed_keys = Vec::new();
    for raw in &pages {
        listed_keys.extend(
            ListResponseParser::parse(raw)
                .map_err(ClientError::from)?
                .contents
                .into_iter()
                .map(|entry| entry.key),
        );
    }
    check(listed_keys.len() == 4, || {
        format!(
            "LIST pagination saw {} keys, expected 4: {}",
            listed_keys.len(),
            list_text(&listed_keys)
        )
    })?;
    pass(
        "list-paginated",
        &format!(
            "LIST v2 max-keys=2 paginated {} pages, 4 keys (raw): {}",
            pages.len(),
            list_text(&listed_keys)
        ),
        output,
    )?;

    // GET every decoded key: a provider spelling spaces as '+' could otherwise silently hydrate
    // the wrong paths. Qualify this on real AWS as well as R2 before claiming space compatibility.
    // Keep insertion order for diagnostics, matching the JVM server's map and set rendering.
    let expected: Vec<(String, &[u8])> = vec![
        (key.clone(), v3),
        (hostile_key, v1),
        (format!("{prefix}b.md"), v1),
        (format!("{prefix}c.md"), v1),
    ];
    let decoded = listed_keys
        .iter()
        .map(|key| S3WireKey::decode(key))
        .collect::<Result<Vec<_>, _>>()
        .map_err(ClientError::from)?;
    check(
        expected.iter().all(|(key, _)| decoded.contains(key))
            && decoded
                .iter()
                .all(|key| expected.iter().any(|(written, _)| key == written)),
        || {
            format!(
                "LIST-decoded keys {} != the written keys [{}] (space-encoding mismatch?)",
                list_text(&decoded),
                expected
                    .iter()
                    .map(|(key, _)| key.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
    )?;
    for raw_key in &decoded {
        let got = or_fail(
            client.get(raw_key, None).await?,
            &format!("GET of LIST-decoded key '{raw_key}'"),
        )?;
        let wanted = expected
            .iter()
            .find(|(key, _)| key == raw_key)
            .ok_or_else(|| S3SmokeError::Check(format!("Key {raw_key} is missing in the map.")))?
            .1;
        check(got.bytes == wanted, || {
            format!("GET of LIST-decoded key '{raw_key}' returned drifted bytes")
        })?;
    }
    pass(
        "list-decode-get",
        "every LIST-decoded key GET round-tripped (closes LIST->decode->GET for this provider)",
        output,
    )?;
    client.delete(&key).await?;
    check(client.head(&key).await?.is_none(), || {
        "HEAD still finds the key after DELETE".into()
    })?;
    client.delete(&key).await?;
    pass(
        "delete",
        "DELETE -> gone; second DELETE of the same key succeeded (idempotent)",
        output,
    )
}

async fn soak(
    client: &S3ObjectClient,
    prefix: &str,
    gets: i32,
    output: &dyn CommandOutput,
) -> Result<(), S3SmokeError> {
    let key = format!("{prefix}soak.md");
    let body = b"# soak\n";
    let result: Result<Duration, S3SmokeError> = async {
        client
            .put(&key, body, PutCondition::IfAbsent, None, None)
            .await?;
        let start = Instant::now();
        client.list(prefix, None, None).await?;
        for index in 1..=gets {
            let got = or_fail(client.get(&key, None).await?, &format!("soak GET #{index}"))?;
            check(got.bytes == body, || {
                format!("soak GET #{index} returned different bytes")
            })?;
        }
        Ok(start.elapsed())
    }
    .await;
    match result {
        Ok(elapsed) => output.result(
            &format!(
                "soak: OK - LIST + {gets} sequential GETs on one client in {}",
                duration_text(elapsed)
            ),
            true,
        )?,
        Err(error) => output.result(
            &format!(
                "soak: FAILED (non-blocking for v1, record it: TLS instability = C0 FAIL) - {}",
                error.chain()
            ),
            true,
        )?,
    }
    Ok(())
}

async fn cleanup(client: &S3ObjectClient, prefix: &str) -> Result<(), S3SmokeError> {
    // Whole keys encode '/' too. Decode with the shared wire helper, preserving literal '+',
    // rather than a per-segment decoder that would refuse separators and strand every key.
    for_each_listed_object(client, prefix, |entry| async move {
        client.delete(&S3WireKey::decode(&entry.key)?).await
    })
    .await?;
    // Collect raw keys: probing a wrongly decoded key could falsely report that it is absent.
    let mut survivors = Vec::new();
    for_each_listed_object(client, prefix, |entry| {
        survivors.push(entry.key);
        std::future::ready(Ok(()))
    })
    .await?;
    check(survivors.is_empty(), || {
        format!(
            "keys survived delete (wrong LIST-key decode, or the provider ignored the delete): {}",
            list_text(&survivors)
        )
    })
}

fn config_from(
    env: &HashMap<String, String>,
    output: &dyn CommandOutput,
) -> Result<Option<S3ClientConfig>, S3SmokeError> {
    let missing: Vec<_> = REQUIRED
        .iter()
        .filter(|name| env.get(**name).is_none_or(|value| compat::is_blank(value)))
        .copied()
        .collect();
    if !missing.is_empty() {
        output.error(USAGE)?;
        output.error(&format!("missing env: {}", missing.join(", ")))?;
        return Ok(None);
    }
    // Required keys are present after the missing check; get returns a typed error if that changes.
    let get = |name: &str| {
        env.get(name)
            .cloned()
            .ok_or_else(|| S3SmokeError::Check(format!("Key {name} is missing in the map.")))
    };
    let endpoint = get("PLAINBASE_SMOKE_ENDPOINT")?;
    if let Some(error) = endpoint_validation_error(&endpoint, env) {
        output.error(&error)?;
        return Ok(None);
    }
    let raw_addressing = env
        .get("PLAINBASE_SMOKE_ADDRESSING")
        .map_or("path", String::as_str);
    let addressing = match raw_addressing {
        "path" => S3Addressing::PathStyle,
        "virtual-host" => S3Addressing::VirtualHost,
        _ => {
            output.error(&format!("unknown PLAINBASE_SMOKE_ADDRESSING '{raw_addressing}' - legal values: path | virtual-host"))?;
            return Ok(None);
        }
    };
    let mut config = S3ClientConfig::new(
        endpoint,
        get("PLAINBASE_SMOKE_REGION")?,
        get("PLAINBASE_SMOKE_BUCKET")?,
        get("PLAINBASE_SMOKE_ACCESS_KEY_ID")?,
        get("PLAINBASE_SMOKE_SECRET_ACCESS_KEY")?,
    );
    config.addressing = addressing;
    Ok(Some(config))
}

#[must_use]
fn endpoint_validation_error(endpoint: &str, env: &HashMap<String, String>) -> Option<String> {
    // Reuse the established URL acceptance set and the shared plaintext override. A typo must
    // never send SigV4 credentials in cleartext, and TLS validation has no bypass here.
    if !ConfigValuePolicy::is_absolute_http_url(endpoint) {
        Some(format!(
            "PLAINBASE_SMOKE_ENDPOINT is not an absolute http(s) URL: '{endpoint}'"
        ))
    } else if !insecure_http_override(env) && !ConfigValuePolicy::is_https_url(endpoint) {
        Some(format!(
            "PLAINBASE_SMOKE_ENDPOINT must be https to protect S3 credentials in transit: '{endpoint}' (set PLAINBASE_INSECURE_HTTP=1 to knowingly send credentials over plaintext)"
        ))
    } else {
        None
    }
}

fn soak_gets_from(
    env: &HashMap<String, String>,
    output: &dyn CommandOutput,
) -> Result<Option<i32>, S3SmokeError> {
    let Some(raw) = env.get("PLAINBASE_SMOKE_SOAK_GETS") else {
        return Ok(Some(100));
    };
    // Absent means 100; a present value must be a non-negative integer (0 skips the soak) or it is a
    // usage error, the same strict stance as the endpoint and addressing checks: never a silent
    // coerce to 100, and never a negative that quietly skips.
    // Accept the JVM server's optional '+' and BMP decimal digits, with checked i32 overflow.
    if let Some(value) = compat::to_int_or_null(raw).filter(|value| *value >= 0) {
        return Ok(Some(value));
    }
    output.error(&format!(
        "PLAINBASE_SMOKE_SOAK_GETS must be a non-negative integer, got '{raw}'"
    ))?;
    Ok(None)
}

#[must_use]
fn insecure_http_override(env: &HashMap<String, String>) -> bool {
    // The same PLAINBASE_INSECURE_HTTP override the bind guard honors, never a smoke-specific knob;
    // a value that does not trim and lowercase to 1 or true fails safe to false.
    // JVM whitespace and case mapping differ from Rust's for non-ASCII environment values.
    env.get("PLAINBASE_INSECURE_HTTP").is_some_and(|value| {
        matches!(
            compat::lowercase(compat::trim(value)).as_str(),
            "1" | "true"
        )
    })
}

fn pass(name: &str, detail: &str, output: &dyn CommandOutput) -> Result<(), S3SmokeError> {
    // All probe names are ASCII, so this width is also the JVM's UTF-16 width.
    output.result(&format!("PASS  {name:22} {detail}"), true)?;
    Ok(())
}

fn stored(outcome: PutOutcome, what: &str) -> Result<Stored, S3SmokeError> {
    match outcome {
        PutOutcome::Stored(value) => Ok(value),
        PutOutcome::PreconditionFailed { status } => Err(S3SmokeError::Check(format!(
            "{what} was refused: PreconditionFailed(status={status})"
        ))),
    }
}

fn describe_refusal(outcome: PutOutcome, what: &str) -> Result<String, S3SmokeError> {
    // A Stored response here means the provider silently ignored the precondition.
    match outcome {
        PutOutcome::PreconditionFailed { status } => {
            Ok(format!("refused with HTTP {status} (record this code)"))
        }
        PutOutcome::Stored(_) => Err(S3SmokeError::Check(format!(
            "{what} was NOT refused - the provider ignored the precondition"
        ))),
    }
}

fn or_fail<T>(value: Option<T>, what: &str) -> Result<T, S3SmokeError> {
    value.ok_or_else(|| S3SmokeError::Check(format!("{what} found no object")))
}

fn check(ok: bool, message: impl FnOnce() -> String) -> Result<(), S3SmokeError> {
    if ok {
        Ok(())
    } else {
        Err(S3SmokeError::Check(message()))
    }
}

fn list_text(keys: &[String]) -> String {
    format!("[{}]", keys.join(", "))
}

fn duration_text(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let nanos = duration.subsec_nanos();
    let fraction = |whole: u64, part: u32, width: usize, unit: &str| {
        if part == 0 {
            return format!("{whole}{unit}");
        }
        let digits = format!("{part:0width$}");
        let significant = digits.trim_end_matches('0').len();
        format!("{whole}.{}{unit}", &digits[..significant])
    };
    if seconds == 0 {
        if nanos == 0 {
            return "0s".into();
        }
        if nanos < 1_000 {
            return format!("{nanos}ns");
        }
        if nanos < 1_000_000 {
            return fraction(u64::from(nanos / 1_000), nanos % 1_000, 3, "us");
        }
        return fraction(u64::from(nanos / 1_000_000), nanos % 1_000_000, 6, "ms");
    }
    let days = seconds / 86_400;
    let hours = seconds / 3_600 % 24;
    let minutes = seconds / 60 % 60;
    let secs = seconds % 60;
    let mut parts = Vec::new();
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    if hours > 0 || (days > 0 && (minutes > 0 || secs > 0 || nanos > 0)) {
        parts.push(format!("{hours}h"));
    }
    if minutes > 0 || (!parts.is_empty() && (secs > 0 || nanos > 0)) {
        parts.push(format!("{minutes}m"));
    }
    if secs > 0 || nanos > 0 {
        parts.push(fraction(secs, nanos, 9, "s"));
    }
    parts.join(" ")
}

/// Errors retain their capability until the command's probe, soak or cleanup catch consumes them.
#[derive(Debug)]
pub enum S3SmokeError {
    Client(ClientError),
    Check(String),
    Io(std::io::Error),
    CaptureIo {
        path: PathBuf,
        error: std::io::Error,
    },
    CaptureWriteIo {
        path: PathBuf,
        error: std::io::Error,
    },
    Output(CommandOutputError),
}

impl S3SmokeError {
    fn chain(&self) -> String {
        // Check and response-failure class names are part of the existing CLI transcript. Native
        // transport causes have different concrete types; retain their full text and source chain.
        let name = match self {
            Self::Check(_) => "IllegalStateException",
            Self::Client(ClientError::Status { .. } | ClientError::ObjectStore(_)) => {
                "ObjectStoreException"
            }
            Self::Client(ClientError::UrlParser { .. }) => "URLParserException",
            Self::Client(_) => "ClientError",
            Self::Io(_) | Self::CaptureIo { .. } | Self::CaptureWriteIo { .. } => "IOException",
            Self::Output(_) => "CommandOutputError",
        };
        let mut previous = self.to_string();
        let mut chain = format!("{name}: {previous}");
        let mut source = match self {
            Self::Client(ClientError::ObjectStore(error)) => error.source(),
            Self::Client(error) => error.source(),
            Self::Io(error)
            | Self::CaptureIo { error, .. }
            | Self::CaptureWriteIo { error, .. } => error.source(),
            Self::Output(error) => error.source(),
            Self::Check(_) => None,
        };
        while let Some(error) = source {
            use std::fmt::Write;
            let message = error.to_string();
            if message != previous {
                let name = match self {
                    Self::Client(ClientError::UrlParser { cause, .. }) => cause.jvm_class(),
                    _ => "Error",
                };
                let _ = write!(chain, " <- {name}: {message}");
            }
            previous = message;
            source = error.source();
        }
        chain
    }
}

impl fmt::Display for S3SmokeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Client(error) => error.fmt(f),
            Self::Check(message) => f.write_str(message),
            Self::Io(error) => error.fmt(f),
            Self::CaptureIo { error, .. } | Self::CaptureWriteIo { error, .. } => {
                if let Self::CaptureIo { path, .. } = self {
                    path.display().fmt(f)?;
                    // UnixException maps ENOENT, EACCES and EEXIST to subclasses with bare-path messages.
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::AlreadyExists
                    ) || error.raw_os_error() == Some(13)
                    {
                        return Ok(());
                    }
                    if error.raw_os_error() == Some(libc::ELOOP) {
                        // UnixException gives ELOOP its own reason instead of strerror.
                        return f.write_str(
                            ": Too many levels of symbolic links or unable to access attributes of symbolic link",
                        );
                    }
                    f.write_str(": ")?;
                }
                let reason = error.to_string();
                let suffix = error
                    .raw_os_error()
                    .map(|code| format!(" (os error {code})"));
                let reason = suffix
                    .as_deref()
                    .and_then(|suffix| reason.strip_suffix(suffix))
                    .unwrap_or(&reason);
                f.write_str(reason)
            }
            Self::Output(error) => error.fmt(f),
        }
    }
}
impl Error for S3SmokeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Client(error) => Some(error),
            Self::Io(error)
            | Self::CaptureIo { error, .. }
            | Self::CaptureWriteIo { error, .. } => Some(error),
            Self::Output(error) => Some(error),
            Self::Check(_) => None,
        }
    }
}
impl From<ClientError> for S3SmokeError {
    fn from(error: ClientError) -> Self {
        Self::Client(error)
    }
}
impl From<std::io::Error> for S3SmokeError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<CommandOutputError> for S3SmokeError {
    fn from(error: CommandOutputError) -> Self {
        Self::Output(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plainbase_domain::content::PercentCoding;
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread::{self, JoinHandle};

    #[derive(Default)]
    struct Output {
        stdout: Mutex<String>,
        stderr: Mutex<String>,
    }
    impl CommandOutput for Output {
        fn result(&self, text: &str, newline: bool) -> Result<(), CommandOutputError> {
            let mut out = self.stdout.lock().unwrap();
            out.push_str(text);
            if newline {
                out.push('\n');
            }
            Ok(())
        }
        fn error(&self, text: &str) -> Result<(), CommandOutputError> {
            self.stderr.lock().unwrap().push_str(&format!("{text}\n"));
            Ok(())
        }
        fn intent(&self, _: &crate::cli::WriteIntent) -> Result<(), CommandOutputError> {
            panic!("smoke never publishes write intents")
        }
    }
    impl Output {
        fn stdout(&self) -> String {
            self.stdout.lock().unwrap().clone()
        }
        fn stderr(&self) -> String {
            self.stderr.lock().unwrap().clone()
        }
    }
    fn valid_env() -> HashMap<String, String> {
        let env: HashMap<String, String> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/s3-smoke/config.json"
        )))
        .unwrap();
        assert_eq!(env.len(), 5);
        env
    }
    fn usage_with(name: &str, value: &str) -> Output {
        let mut env = valid_env();
        env.insert(name.into(), value.into());
        let output = Output::default();
        assert_eq!(S3SmokeCommand::run(&[], &env, &output).unwrap(), 2);
        assert!(output.stdout().is_empty());
        output
    }

    #[test]
    fn an_http_endpoint_is_refused_as_a_usage_error_never_sigv4_creds_over_cleartext_unless_the_insecure_override_is_set()
     {
        let output = usage_with(
            "PLAINBASE_SMOKE_ENDPOINT",
            "http://acct.r2.cloudflarestorage.com",
        );
        assert!(output.stderr().contains("must be https"));
        assert!(output.stderr().contains("PLAINBASE_INSECURE_HTTP=1"));
    }
    #[test]
    fn a_non_url_endpoint_is_refused_as_a_usage_error() {
        assert!(
            usage_with("PLAINBASE_SMOKE_ENDPOINT", "not-a-url")
                .stderr()
                .contains("not an absolute http(s) URL")
        );
    }
    #[test]
    fn non_numeric_endpoint_ports_are_usage_errors_before_client_construction() {
        for endpoint in [
            "https://h:abc",
            "https://h:8a",
            "https://h:1:2",
            "https://h:999999999999999999999999",
        ] {
            assert!(
                usage_with("PLAINBASE_SMOKE_ENDPOINT", endpoint)
                    .stderr()
                    .contains("not an absolute http(s) URL")
            );
        }
    }
    #[test]
    fn a_negative_plainbase_smoke_soak_gets_is_a_usage_error_never_a_silent_skip() {
        assert!(
            usage_with("PLAINBASE_SMOKE_SOAK_GETS", "-1")
                .stderr()
                .contains("PLAINBASE_SMOKE_SOAK_GETS must be a non-negative integer")
        );
    }
    #[test]
    fn a_non_integer_plainbase_smoke_soak_gets_is_a_usage_error_never_a_silent_coerce_to_100() {
        assert!(
            usage_with("PLAINBASE_SMOKE_SOAK_GETS", "lots")
                .stderr()
                .contains("PLAINBASE_SMOKE_SOAK_GETS must be a non-negative integer")
        );
    }
    #[test]
    fn missing_required_env_is_a_usage_error_naming_the_gaps() {
        let output = Output::default();
        assert_eq!(
            S3SmokeCommand::run(&[], &HashMap::new(), &output).unwrap(),
            2
        );
        assert_eq!(
            output.stderr(),
            format!("{USAGE}\nmissing env: {}\n", REQUIRED.join(", "))
        );
    }
    #[test]
    fn any_argument_is_a_usage_error_config_comes_from_env_never_argv() {
        let output = Output::default();
        assert_eq!(
            S3SmokeCommand::run(&["--bogus".into()], &valid_env(), &output).unwrap(),
            2
        );
        assert!(output.stderr().contains("Usage: plainbase s3-smoke"));
    }
    #[test]
    fn parsing_retains_jvm_acceptance_bounds_whitespace_and_strict_environment_values() {
        let cases: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/s3-smoke/parsing.json"
        )))
        .unwrap();
        assert_eq!(cases["soak"].as_array().unwrap().len(), 10);
        assert_eq!(cases["override"].as_array().unwrap().len(), 5);
        assert_eq!(cases["endpoint"].as_array().unwrap().len(), 6);
        assert_eq!(cases["args"].as_array().unwrap().len(), 4);
        for case in cases["soak"].as_array().unwrap() {
            let mut env = valid_env();
            if let Some(raw) = case["raw"].as_str() {
                env.insert("PLAINBASE_SMOKE_SOAK_GETS".into(), raw.into());
            }
            assert_eq!(
                soak_gets_from(&env, &Output::default())
                    .unwrap()
                    .map(i64::from),
                case["count"].as_i64(),
                "{case}"
            );
        }
        for case in cases["override"].as_array().unwrap() {
            let mut env = valid_env();
            if let Some(raw) = case["raw"].as_str() {
                env.insert("PLAINBASE_INSECURE_HTTP".into(), raw.into());
            }
            assert_eq!(
                insecure_http_override(&env),
                case["accepted"].as_bool().unwrap(),
                "{case}"
            );
        }
        for case in cases["endpoint"].as_array().unwrap() {
            assert_eq!(
                endpoint_validation_error(case["raw"].as_str().unwrap(), &valid_env()).is_none(),
                case["accepted"].as_bool().unwrap(),
                "{case}"
            );
        }
        for case in cases["args"].as_array().unwrap() {
            let args: Vec<_> = case["argv"]
                .as_array()
                .unwrap()
                .iter()
                .map(|arg| OsString::from(arg.as_str().unwrap()))
                .collect();
            let output = Output::default();
            assert_eq!(
                i64::from(S3SmokeCommand::run(&args, &valid_env(), &output).unwrap()),
                case["status"].as_i64().unwrap(),
                "{case}"
            );
            assert!(output.stdout().is_empty());
            assert_eq!(output.stderr(), "Usage: plainbase s3-smoke\n");
        }
        let mut env = valid_env();
        env.insert("PLAINBASE_SMOKE_BUCKET".into(), "\u{001c}".into());
        let output = Output::default();
        assert!(config_from(&env, &output).unwrap().is_none());
        assert_eq!(
            output.stderr(),
            format!("{USAGE}\nmissing env: PLAINBASE_SMOKE_BUCKET\n")
        );
        env = valid_env();
        env.insert("PLAINBASE_SMOKE_ADDRESSING".into(), "virtual-host".into());
        assert_eq!(
            config_from(&env, &Output::default())
                .unwrap()
                .unwrap()
                .addressing,
            S3Addressing::VirtualHost
        );
        env.insert("PLAINBASE_SMOKE_ADDRESSING".into(), "PATH".into());
        let output = Output::default();
        assert!(config_from(&env, &output).unwrap().is_none());
        assert_eq!(
            output.stderr(),
            "unknown PLAINBASE_SMOKE_ADDRESSING 'PATH' - legal values: path | virtual-host\n"
        );
    }
    #[test]
    fn elapsed_duration_uses_the_jvm_cli_spelling() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/s3-smoke/duration.tsv"
        ));
        assert_eq!(corpus.lines().count(), 26);
        for row in corpus.lines() {
            let (nanos, expected) = row.split_once('\t').unwrap();
            assert_eq!(
                duration_text(Duration::from_nanos(nanos.parse().unwrap())),
                expected,
                "{row}"
            );
        }
    }

    #[test]
    fn capture_paths_match_the_jvm_path_of_oracle() {
        for (raw, expected) in [
            ("/tmp/caps/", "/tmp/caps"),
            ("/tmp//a//b/", "/tmp/a/b"),
            ("/tmp/a/./b/", "/tmp/a/./b"),
            ("/", "/"),
            ("///", "/"),
            ("relative//./caps/", "relative/./caps"),
            ("", ""),
        ] {
            assert_eq!(capture_path(raw).display().to_string(), expected, "{raw}");
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Good,
        SoakFailure,
        Survivors,
        MalformedList,
        MutateStale,
        WrongEncoding,
        NoEtag,
    }
    #[derive(Default)]
    struct State {
        objects: BTreeMap<String, (Vec<u8>, String)>,
        writes: usize,
        requests: Vec<(String, String)>,
    }
    struct Peer {
        endpoint: String,
        state: Arc<Mutex<State>>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }
    impl Peer {
        fn new(mode: Mode) -> Self {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let endpoint = format!("http://{}", listener.local_addr().unwrap());
            listener.set_nonblocking(true).unwrap();
            let state = Arc::new(Mutex::new(State::default()));
            let stop = Arc::new(AtomicBool::new(false));
            let peer_state = state.clone();
            let peer_stop = stop.clone();
            let thread = thread::spawn(move || {
                while !peer_stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            stream.set_nonblocking(false).unwrap();
                            stream
                                .set_write_timeout(Some(Duration::from_secs(5)))
                                .unwrap();
                            serve(&mut stream, mode, &mut peer_state.lock().unwrap());
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(1))
                        }
                        Err(error) => panic!("accept failed: {error}"),
                    }
                }
            });
            Self {
                endpoint,
                state,
                stop,
                thread: Some(thread),
            }
        }
        fn env(&self, gets: i32) -> HashMap<String, String> {
            let mut env = valid_env();
            env.insert("PLAINBASE_SMOKE_ENDPOINT".into(), self.endpoint.clone());
            env.insert("PLAINBASE_INSECURE_HTTP".into(), "1".into());
            env.insert("PLAINBASE_SMOKE_SOAK_GETS".into(), gets.to_string());
            env
        }
    }
    impl Drop for Peer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
    fn serve(stream: &mut TcpStream, mode: Mode, state: &mut State) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let read = |stream: &mut TcpStream, chunk: &mut [u8]| {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "peer request deadline exceeded");
            stream.set_read_timeout(Some(remaining)).unwrap();
            stream.read(chunk).unwrap()
        };
        let mut bytes = Vec::new();
        let (header_len, length) = loop {
            let mut chunk = [0; 4096];
            let count = read(stream, &mut chunk);
            assert!(count > 0);
            bytes.extend_from_slice(&chunk[..count]);
            if let Some(at) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                let text = std::str::from_utf8(&bytes[..at]).unwrap();
                let length = text
                    .split("\r\n")
                    .find_map(|line| {
                        line.split_once(':')
                            .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                            .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                break (at + 4, length);
            }
        };
        while bytes.len() < header_len + length {
            let mut chunk = [0; 4096];
            let count = read(stream, &mut chunk);
            assert!(count > 0);
            bytes.extend_from_slice(&chunk[..count]);
        }
        let headers = std::str::from_utf8(&bytes[..header_len]).unwrap();
        let mut words = headers.split("\r\n").next().unwrap().split(' ');
        let method = words.next().unwrap();
        let target = words.next().unwrap();
        let header = |wanted: &str| {
            headers.split("\r\n").find_map(|line| {
                line.split_once(':')
                    .filter(|(name, _)| name.eq_ignore_ascii_case(wanted))
                    .map(|(_, value)| value.trim())
            })
        };
        assert!(
            header("authorization")
                .unwrap()
                .starts_with("AWS4-HMAC-SHA256 ")
        );
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let key = S3WireKey::decode(path.strip_prefix("/scratch/").unwrap_or("")).unwrap();
        state.requests.push((method.into(), key.clone()));
        let mut status = 200;
        let mut etag = None;
        let mut body = Vec::new();
        let mut declared = None;
        if query.contains("list-type=2") {
            let params: HashMap<_, _> = query
                .split('&')
                .map(|part| {
                    let (name, value) = part.split_once('=').unwrap();
                    (name, S3WireKey::decode(value).unwrap())
                })
                .collect();
            let prefix = &params["prefix"];
            let start = params
                .get("continuation-token")
                .map_or(0, |value| value.parse::<usize>().unwrap());
            let max = params
                .get("max-keys")
                .map_or(1000, |value| value.parse::<usize>().unwrap());
            let keys: Vec<_> = state
                .objects
                .keys()
                .filter(|key| key.starts_with(prefix))
                .collect();
            let truncated = keys.len() > start + max;
            let token = if truncated {
                format!(
                    "<NextContinuationToken>{}</NextContinuationToken>",
                    start + max
                )
            } else {
                String::new()
            };
            let contents = keys.iter().skip(start).take(max).map(|key| {
                let encoded = PercentCoding::encode_segment(key);
                let encoded = if mode == Mode::WrongEncoding { encoded.replace("%20", "+") } else { encoded };
                format!("<Contents><Key>{encoded}</Key><ETag>&quot;x&quot;</ETag><Size>11</Size></Contents>")
            }).collect::<String>();
            let xml = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/s3-smoke/list.xml"
            ));
            body = if mode == Mode::MalformedList && max == 2 {
                b"<broken".to_vec()
            } else {
                xml.replace("{truncated}", if truncated { "true" } else { "false" })
                    .replace("{token}", &token)
                    .replace("{contents}", &contents)
                    .into_bytes()
            };
        } else {
            match method {
                "PUT" => {
                    let exists = state.objects.contains_key(&key);
                    let stale = header("if-match").is_some_and(|wanted| {
                        state
                            .objects
                            .get(&key)
                            .is_none_or(|(_, actual)| actual != wanted)
                    });
                    let refused = header("if-none-match") == Some("*") && exists || stale;
                    if refused {
                        status = 412;
                    }
                    if !refused || mode == Mode::MutateStale && stale {
                        state.writes += 1;
                        let tag = format!("\"{}\"", state.writes);
                        if mode != Mode::NoEtag {
                            etag = Some(tag.clone());
                        }
                        state
                            .objects
                            .insert(key, (bytes[header_len..header_len + length].to_vec(), tag));
                    }
                }
                "GET" | "HEAD" => {
                    if mode == Mode::SoakFailure && key.ends_with("soak.md") {
                        status = 404;
                    } else if let Some((content, tag)) = state.objects.get(&key) {
                        etag = Some(tag.clone());
                        declared = Some(content.len());
                        if method == "GET" {
                            body = content.clone();
                        }
                    } else {
                        status = 404;
                    }
                }
                "DELETE" => {
                    if mode != Mode::Survivors {
                        state.objects.remove(&key);
                    }
                    status = 204;
                }
                _ => panic!("unexpected method {method}"),
            }
        }
        let etag = etag.map_or(String::new(), |tag| format!("ETag: {tag}\r\n"));
        let response = format!(
            "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\n{etag}Connection: close\r\n\r\n",
            match status {
                200 => "OK",
                204 => "No Content",
                404 => "Not Found",
                412 => "Precondition Failed",
                _ => "Error",
            },
            declared.unwrap_or(body.len())
        );
        stream.write_all(response.as_bytes()).unwrap();
        stream.write_all(&body).unwrap();
    }
    fn prefix(output: &Output) -> String {
        let stdout = output.stdout();
        let prefix = stdout
            .split(" prefix=")
            .nth(1)
            .unwrap()
            .split(' ')
            .next()
            .unwrap();
        let uuid = prefix
            .strip_prefix("smoke-")
            .unwrap()
            .strip_suffix('/')
            .unwrap();
        assert_eq!(uuid::Uuid::parse_str(uuid).unwrap().get_version_num(), 4);
        prefix.into()
    }
    #[test]
    fn local_peer_pins_the_complete_transcript_pagination_captures_and_cleanup() {
        let peer = Peer::new(Mode::Good);
        let capture = tempfile::tempdir().unwrap();
        let mut env = peer.env(0);
        env.insert(
            "PLAINBASE_SMOKE_CAPTURE_DIR".into(),
            format!("{}//./", capture.path().display()),
        );
        let output = Output::default();
        assert_eq!(S3SmokeCommand::run(&[], &env, &output).unwrap(), 0);
        let prefix = prefix(&output);
        let actual = output
            .stdout()
            .replace(&peer.endpoint, "<endpoint>")
            .replace(&format!("{}/.", capture.path().display()), "<capture>")
            .replace(&PercentCoding::encode_segment(&prefix), "<prefix-encoded>")
            .replace(&prefix, "<prefix>");
        let expected = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/s3-smoke/success.txt"
        ));
        assert_eq!(expected.lines().count(), 17);
        assert_eq!(actual, expected);
        assert!(output.stderr().is_empty());
        assert!(peer.state.lock().unwrap().objects.is_empty());
        for page in 1..=2 {
            let raw = std::fs::read_to_string(capture.path().join(format!("list-page-{page}.xml")))
                .unwrap();
            assert_eq!(ListResponseParser::parse(&raw).unwrap().contents.len(), 2);
        }
        assert_eq!(std::fs::read_dir(capture.path()).unwrap().count(), 2);
        assert!(
            !peer
                .state
                .lock()
                .unwrap()
                .requests
                .iter()
                .any(|(_, key)| key.ends_with("soak.md"))
        );
    }
    #[test]
    fn soak_failures_are_non_blocking_and_successful_soaks_get_exactly_the_requested_count() {
        let peer = Peer::new(Mode::SoakFailure);
        let output = Output::default();
        assert_eq!(S3SmokeCommand::run(&[], &peer.env(2), &output).unwrap(), 0);
        assert!(output.stdout().contains("soak: FAILED (non-blocking for v1, record it: TLS instability = C0 FAIL) - IllegalStateException: soak GET #1 found no object"));
        assert!(peer.state.lock().unwrap().objects.is_empty());
        let peer = Peer::new(Mode::Good);
        let output = Output::default();
        assert_eq!(S3SmokeCommand::run(&[], &peer.env(2), &output).unwrap(), 0);
        assert!(
            output
                .stdout()
                .contains("soak: OK - LIST + 2 sequential GETs on one client in ")
        );
        assert_eq!(
            peer.state
                .lock()
                .unwrap()
                .requests
                .iter()
                .filter(|(method, key)| method == "GET" && key.ends_with("soak.md"))
                .count(),
            2
        );
    }
    #[test]
    fn cleanup_survivors_fail_the_run_even_when_the_provider_accepts_deletes() {
        let peer = Peer::new(Mode::Survivors);
        let output = Output::default();
        assert_eq!(S3SmokeCommand::run(&[], &peer.env(0), &output).unwrap(), 1);
        assert!(output.stdout().contains("FAIL  cleanup left keys under "));
        assert!(output.stdout().contains(
            "keys survived delete (wrong LIST-key decode, or the provider ignored the delete): ["
        ));
        assert!(!output.stdout().contains("s3-smoke OK"));
    }
    #[test]
    fn raw_capture_precedes_parse_refusal_and_cleanup_still_runs() {
        let peer = Peer::new(Mode::MalformedList);
        let capture = tempfile::tempdir().unwrap();
        let mut env = peer.env(0);
        env.insert(
            "PLAINBASE_SMOKE_CAPTURE_DIR".into(),
            capture.path().display().to_string(),
        );
        let output = Output::default();
        assert_eq!(S3SmokeCommand::run(&[], &env, &output).unwrap(), 1);
        assert_eq!(
            std::fs::read_to_string(capture.path().join("list-page-1.xml")).unwrap(),
            "<broken"
        );
        assert!(peer.state.lock().unwrap().objects.is_empty());
        assert!(output.stdout().contains("FAIL  ObjectStoreException:"));
    }
    #[test]
    fn a_put_without_an_etag_prints_the_exact_kotlin_failure_class() {
        let peer = Peer::new(Mode::NoEtag);
        let output = Output::default();
        assert_eq!(S3SmokeCommand::run(&[], &peer.env(0), &output).unwrap(), 1);
        assert_eq!(
            output
                .stdout()
                .lines()
                .find(|line| line.starts_with("FAIL  ")),
            Some("FAIL  ObjectStoreException: PUT returned no ETag")
        );
        assert!(peer.state.lock().unwrap().objects.is_empty());
    }
    #[test]
    fn an_out_of_range_endpoint_port_fails_construction_after_the_headers() {
        let mut env = valid_env();
        env.insert(
            "PLAINBASE_SMOKE_ENDPOINT".into(),
            "https://127.0.0.1:99999".into(),
        );
        env.insert("PLAINBASE_SMOKE_SOAK_GETS".into(), "0".into());
        let output = Output::default();
        let error = S3SmokeCommand::run(&[], &env, &output).unwrap_err();
        assert!(matches!(
            error,
            S3SmokeError::Client(ClientError::Protocol(_))
        ));
        assert_eq!(
            error.to_string(),
            "Port must be between 0 and 65535, or 0 if not set. Provided: 99999"
        );
        assert_eq!(output.stdout().lines().count(), 2);
        assert!(
            output
                .stdout()
                .lines()
                .all(|line| line.starts_with("s3-smoke: "))
        );
        assert!(output.stderr().is_empty());
    }
    #[test]
    fn transport_chains_skip_duplicate_messages_and_keep_distinct_causes() {
        let error = S3SmokeError::from(ClientError::Connect(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "Connection refused",
        )));
        assert_eq!(error.chain(), "ClientError: Connection refused");
        let error = S3SmokeError::from(ClientError::ObjectStore(
            plainbase_objectstore::ObjectStoreException::with_source(
                "outer",
                plainbase_objectstore::ObjectStoreException::with_source(
                    "outer",
                    std::io::Error::other("inner"),
                ),
            ),
        ));
        assert_eq!(error.chain(), "ObjectStoreException: outer <- Error: inner");
    }
    #[test]
    fn url_parser_failures_keep_the_kotlin_class_and_port_cause() {
        let error = S3SmokeError::Client(ClientError::UrlParser {
            url: "http://127.0.0.1:99999/x".into(),
            cause: plainbase_objectstore::UrlPortError::OutOfRange(99999),
        });
        assert_eq!(
            error.chain(),
            "URLParserException: Fail to parse url: http://127.0.0.1:99999/x <- IllegalArgumentException: Port must be between 0 and 65535, or 0 if not set. Provided: 99999"
        );
        let error = S3SmokeError::Client(ClientError::UrlParser {
            url: "http://h:1:2/x".into(),
            cause: plainbase_objectstore::UrlPortError::NotANumber("1:2".into()),
        });
        assert_eq!(
            error.chain(),
            "URLParserException: Fail to parse url: http://h:1:2/x <- NumberFormatException: For input string: \"1:2\""
        );
    }

    #[test]
    fn capture_io_messages_follow_jdk_bare_path_and_reason_rules() {
        for (errno, suffix) in [
            (2, ""),
            (13, ""),
            (17, ""),
            (1, ": Operation not permitted"),
            (20, ": Not a directory"),
            (21, ": Is a directory"),
            (
                libc::ELOOP,
                ": Too many levels of symbolic links or unable to access attributes of symbolic link",
            ),
        ] {
            let error = S3SmokeError::CaptureIo {
                path: PathBuf::from("capture"),
                error: std::io::Error::from_raw_os_error(errno),
            };
            assert_eq!(error.chain(), format!("IOException: capture{suffix}"));
        }
    }

    #[test]
    fn capture_missing_parent_segment_creates_only_the_normalized_destination_then_refuses_the_write()
     {
        let peer = Peer::new(Mode::Good);
        let base = tempfile::tempdir().unwrap();
        let mut env = peer.env(0);
        env.insert(
            "PLAINBASE_SMOKE_CAPTURE_DIR".into(),
            format!("{}/newpar/../after/", base.path().display()),
        );
        let output = Output::default();
        assert_eq!(
            S3SmokeCommand::run(&[], &env, &output).unwrap(),
            1,
            "{}",
            output.stdout()
        );
        assert!(base.path().join("after").is_dir());
        assert!(!base.path().join("newpar").exists());
        assert!(
            output
                .stdout()
                .contains("/newpar/../after/list-page-1.xml\n")
        );
        assert!(peer.state.lock().unwrap().objects.is_empty());
    }

    #[test]
    fn capture_missing_and_existing_dot_paths_match_jdk_creation_and_writes() {
        for (tail, existing, succeeds) in [
            ("cap//Good-dots//./", false, true),
            ("newdot/.", false, true),
            ("newint/./sub/", false, true),
            ("newpar/../after/", false, false),
            ("newpar/../after/", true, true),
            ("existing/./", true, true),
        ] {
            let peer = Peer::new(Mode::Good);
            let base = tempfile::tempdir().unwrap();
            if existing {
                for name in ["newpar", "after", "existing"] {
                    std::fs::create_dir(base.path().join(name)).unwrap();
                }
            }
            let raw = format!("{}//{tail}", base.path().display());
            let path = capture_path(&raw);
            let mut env = peer.env(0);
            env.insert("PLAINBASE_SMOKE_CAPTURE_DIR".into(), raw);
            let output = Output::default();
            assert_eq!(
                S3SmokeCommand::run(&[], &env, &output).unwrap(),
                i32::from(!succeeds),
                "{tail}: {}",
                output.stdout()
            );
            if succeeds {
                for page in 1..=2 {
                    assert!(
                        std::fs::read_to_string(path.join(format!("list-page-{page}.xml")))
                            .unwrap()
                            .contains("<ListBucketResult>")
                    );
                }
                assert!(
                    output
                        .stdout()
                        .contains(&format!("raw LIST bodies to {} (", path.display()))
                );
            } else {
                assert!(base.path().join("after").is_dir());
                assert!(!base.path().join("newpar").exists());
                assert_eq!(
                    output
                        .stdout()
                        .lines()
                        .find(|line| line.starts_with("FAIL  ")),
                    Some(format!("FAIL  IOException: {}/list-page-1.xml", path.display()).as_str())
                );
            }
            assert!(peer.state.lock().unwrap().objects.is_empty());
        }
    }

    #[test]
    fn capture_directory_and_file_failures_keep_the_path_and_still_cleanup() {
        for failure in ["directory", "page", "parent"] {
            let peer = Peer::new(Mode::Good);
            let capture = tempfile::tempdir().unwrap();
            let (dir, failed_path, reason) = if failure != "page" {
                let path = capture.path().join("blocked");
                std::fs::write(&path, b"file").unwrap();
                if failure == "parent" {
                    let path = path.join("sub");
                    (path.clone(), path, ": Not a directory")
                } else {
                    (path.clone(), path, "")
                }
            } else {
                let path = capture.path().join("list-page-1.xml");
                std::fs::create_dir(&path).unwrap();
                (capture.path().to_owned(), path, ": Is a directory")
            };
            let mut env = peer.env(0);
            env.insert(
                "PLAINBASE_SMOKE_CAPTURE_DIR".into(),
                dir.display().to_string(),
            );
            let output = Output::default();
            assert_eq!(S3SmokeCommand::run(&[], &env, &output).unwrap(), 1);
            assert_eq!(
                output
                    .stdout()
                    .lines()
                    .find(|line| line.starts_with("FAIL  ")),
                Some(format!("FAIL  IOException: {}{reason}", failed_path.display()).as_str()),
            );
            assert!(peer.state.lock().unwrap().objects.is_empty());
        }
    }
    #[test]
    fn a_refused_cas_that_mutates_bytes_is_detected_and_cleaned() {
        let peer = Peer::new(Mode::MutateStale);
        let output = Output::default();
        assert_eq!(S3SmokeCommand::run(&[], &peer.env(0), &output).unwrap(), 1);
        assert!(
            output
                .stdout()
                .contains("FAIL  IllegalStateException: a REFUSED CAS mutated the object\n")
        );
        assert!(peer.state.lock().unwrap().objects.is_empty());
    }
    #[test]
    fn wrong_list_space_encoding_fails_get_back_and_the_raw_survivor_check() {
        let peer = Peer::new(Mode::WrongEncoding);
        let output = Output::default();
        assert_eq!(S3SmokeCommand::run(&[], &peer.env(0), &output).unwrap(), 1);
        assert!(output.stdout().contains("(space-encoding mismatch?)"));
        assert!(output.stdout().contains("FAIL  cleanup left keys under "));
        assert_eq!(peer.state.lock().unwrap().objects.len(), 1);
    }
    #[test]
    fn condition_helpers_keep_exact_refusal_text_and_checks_are_typed_errors() {
        assert_eq!(
            stored(PutOutcome::PreconditionFailed { status: 409 }, "create")
                .unwrap_err()
                .chain(),
            "IllegalStateException: create was refused: PreconditionFailed(status=409)"
        );
        assert_eq!(
            describe_refusal(
                PutOutcome::Stored(Stored {
                    etag: "opaque".into()
                }),
                "stale CAS"
            )
            .unwrap_err()
            .to_string(),
            "stale CAS was NOT refused - the provider ignored the precondition"
        );
        assert_eq!(
            describe_refusal(PutOutcome::PreconditionFailed { status: 409 }, "create").unwrap(),
            "refused with HTTP 409 (record this code)"
        );
    }

    #[test]
    fn capture_close_failure_reports_the_page_and_leaves_its_bytes_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let earlier = dir.path().join("list-page-1.xml");
        let path = dir.path().join("list-page-2.xml");
        std::fs::write(&earlier, "<earlier/>").unwrap();
        std::fs::write(&path, "<stale-longer-page/>").unwrap();
        let raw = "<page>ü</page>";

        let error = write_capture_page(path.clone(), raw, File::write_all, |file| {
            close_file(file)?;
            Err(io::Error::from_raw_os_error(libc::EIO))
        })
        .unwrap_err();

        assert!(matches!(
            &error,
            S3SmokeError::CaptureWriteIo { path: failed_path, error }
                if failed_path == &path && error.raw_os_error() == Some(libc::EIO)
        ));
        assert_eq!(error.chain(), "IOException: Input/output error");
        assert_eq!(std::fs::read(&path).unwrap(), raw.as_bytes());
        assert_eq!(std::fs::read(&earlier).unwrap(), b"<earlier/>");
    }

    #[test]
    fn capture_write_failure_reports_only_the_os_reason() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("list-page-1.xml");

        let error = write_capture_page(
            path,
            "<page/>",
            |_, _| Err(io::Error::from_raw_os_error(libc::EIO)),
            close_file,
        )
        .unwrap_err();

        assert_eq!(error.chain(), "IOException: Input/output error");
    }
}
