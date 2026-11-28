//! The binary: `main`, operator commands, the composition root and server-specific lifecycle.

#![forbid(unsafe_code)]

use std::ffi::OsString;
use std::io::{self, Write};
use std::panic::{UnwindSafe, catch_unwind};

use plainbase_cli::bootstrap;
use plainbase_cli::cli::{
    AdminCommand, AdoptCommand, CommandOutput, PathsCommand, ReindexCommand, RootCommand,
    S3SmokeCommand, system_command_output, system_paths_byte_output,
};
use plainbase_domain::kt::error_chain;

fn main() {
    exit_at_process_boundary(|| {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        run(&args)
    });
}

fn exit_at_process_boundary(run: impl FnOnce() -> i32 + UnwindSafe) -> ! {
    std::process::exit(catch_unwind(run).unwrap_or(1));
}

fn run(args: &[OsString]) -> i32 {
    let command = args
        .first()
        .map_or_else(|| "serve".into(), |arg| arg.to_string_lossy());
    let intake = match bootstrap() {
        Ok(intake) => intake,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "{command}: {error}");
            return 1;
        }
    };
    let status = dispatch(args);
    let _ = intake.close();
    status
}

fn dispatch(args: &[OsString]) -> i32 {
    // The path inspection protocol has its own byte streams and skips the command-event setting.
    if let Some((first, tail)) = args.split_first()
        && first == "paths"
    {
        return PathsCommand::run_as_main(tail, &system_paths_byte_output());
    }

    let mode = std::env::var_os("PLAINBASE_COMMAND_EVENTS");
    let mode = mode
        .as_deref()
        .map_or("plain", |value| value.to_str().unwrap_or_default());
    let output = match system_command_output(mode) {
        Ok(output) => output,
        Err(_) => {
            let _ = writeln!(
                io::stderr().lock(),
                "PLAINBASE_COMMAND_EVENTS must be plain or json"
            );
            return 1;
        }
    };

    let Some((first, tail)) = args.split_first() else {
        return 1;
    };
    let outcome = match first.to_str() {
        Some("adopt") => AdoptCommand::run_as_main(tail, &output),
        Some("reindex") => ReindexCommand::run_as_main(tail, &output),
        Some("admin") => AdminCommand::run_as_main(tail, &output),
        Some("root") => return RootCommand::run_as_main(tail, &output),
        // The credentialed object-store probe is intentionally omitted from operator usage.
        Some("s3-smoke") => {
            return S3SmokeCommand::run_as_main(tail, &output).unwrap_or_else(|error| {
                let _ = output.error(&format!("s3-smoke failed: {}", error_chain(&error)));
                1
            });
        }
        _ => {
            let command = first.to_string_lossy();
            let message = format!(
                "Unknown command: {command} (expected: serve | adopt | reindex | admin | root | paths)"
            );
            return output.error(&message).map_or(1, |()| 2);
        }
    };
    outcome.unwrap_or_else(|error| {
        tracing::error!(error = %error_chain(&*error), "{} failed", first.to_string_lossy());
        1
    })
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn pre_serve_panic_exits_one() {
        const CHILD: &str = "PLAINBASE_PRE_SERVE_PANIC_CHILD";
        const PANIC_MESSAGE: &str = "pre-serve panic sentinel";
        if std::env::var_os(CHILD).is_some() {
            exit_at_process_boundary(|| {
                let _intake = bootstrap().expect("start boot signal intake");
                panic!("{PANIC_MESSAGE}");
            });
        }

        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::pre_serve_panic_exits_one"])
            .env_clear()
            .env(CHILD, "1")
            .env("PLAINBASE_LOG_FORMAT", "json")
            .output()
            .unwrap();
        let stderr = std::str::from_utf8(&child.stderr).unwrap();
        assert_eq!(child.status.code(), Some(1), "{stderr}");
        let event: serde_json::Value = serde_json::from_str(stderr).unwrap();
        assert_eq!(event["level"], "ERROR");
        assert_eq!(event["fields"]["message"], "panic");
        let error = event["fields"]["error"].as_str().unwrap();
        assert!(error.contains(PANIC_MESSAGE));
        assert!(error.contains("main.rs"));
        let backtrace = event["fields"]["backtrace"].as_str().unwrap();
        assert!(!backtrace.is_empty());
    }
}
