//! The binary: `main`, operator commands, the composition root and server-specific lifecycle.

#![forbid(unsafe_code)]

use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::panic::{UnwindSafe, catch_unwind};

use plainbase_cli::cli::{
    AdminCommand, AdoptCommand, CommandOutput, DesktopServeCommand, PathsCommand, ReindexCommand,
    RootCommand, S3SmokeCommand, StreamCommandOutput, operator_help, system_command_output,
    system_paths_byte_output,
};
use plainbase_cli::{bootstrap, report_and_exit, run_server_process};
use plainbase_config::{ConfigLoader, InvocationInputs, PlainbaseConfig};
use plainbase_domain::compat::error_chain;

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
    if matches!(args, [flag] if flag == "--version" || flag == "-V") {
        return i32::from(
            writeln!(
                io::stdout().lock(),
                "plainbase {}",
                PlainbaseConfig::VERSION
            )
            .is_err(),
        );
    }
    if let [name, flag] = args
        && name == "paths"
        && (flag == "-h" || flag == "--help")
    {
        return PathsCommand::run_as_main(&args[1..], &system_paths_byte_output());
    }
    if let Some(help) = operator_help(args) {
        return i32::from(io::stdout().lock().write_all(help.as_bytes()).is_err());
    }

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
    let status = match args.split_first() {
        // Path inspection has its own byte streams and skips the command-event setting.
        Some((first, tail)) if first == "paths" => {
            PathsCommand::run_as_main(tail, &system_paths_byte_output())
        }
        // The private protocol chooses its own streams before ordinary event-mode validation.
        Some((first, tail)) if first == "desktop-serve" => {
            return DesktopServeCommand::run_process(tail, intake);
        }
        first_and_tail => match command_output() {
            Some(output) => match first_and_tail {
                Some((first, tail)) if first != "serve" => dispatch(first, tail, &output),
                _ => match serve_config(&output) {
                    Ok(Some(config)) => report_and_exit(run_server_process(
                        &config,
                        &output,
                        intake,
                        Default::default(),
                    )),
                    Ok(None) => 1,
                    Err(error) => {
                        tracing::error!(error = %error_chain(&*error), "serve failed");
                        1
                    }
                },
            },
            None => 1,
        },
    };
    let _ = intake.close();
    status
}

fn serve_config(
    output: &dyn CommandOutput,
) -> Result<Option<PlainbaseConfig>, Box<dyn Error + Send + Sync>> {
    let inputs = InvocationInputs::capture()?;
    let mut publication = Ok(());
    let config = ConfigLoader::load_for_command(
        "serve",
        |message| publication = output.error(&message),
        || inputs.load(),
    )?;
    publication?;
    Ok(config)
}

fn command_output() -> Option<StreamCommandOutput> {
    let mode = std::env::var_os("PLAINBASE_COMMAND_EVENTS");
    let mode = mode
        .as_deref()
        .map_or("plain", |value| value.to_str().unwrap_or_default());
    match system_command_output(mode) {
        Ok(output) => Some(output),
        Err(_) => {
            let _ = writeln!(
                io::stderr().lock(),
                "PLAINBASE_COMMAND_EVENTS must be plain or json"
            );
            None
        }
    }
}

fn dispatch(first: &OsStr, tail: &[OsString], output: &dyn CommandOutput) -> i32 {
    let outcome = match first.to_str() {
        Some("adopt") => AdoptCommand::run_as_main(tail, output),
        Some("reindex") => ReindexCommand::run_as_main(tail, output),
        Some("admin") => AdminCommand::run_as_main(tail, output),
        Some("root") => return RootCommand::run_as_main(tail, output),
        // The credentialed object-store probe is intentionally omitted from operator usage.
        Some("s3-smoke") => {
            return S3SmokeCommand::run_as_main(tail, output).unwrap_or_else(|error| {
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
