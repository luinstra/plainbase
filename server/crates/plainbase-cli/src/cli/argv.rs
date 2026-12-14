//! Argument parsing shared by the command tails.

use std::ffi::{OsStr, OsString};

use clap::{Command, Parser, error::ErrorKind};
use plainbase_config::PlainbaseConfig;

use super::{AdminCommand, AdoptCommand, PathsCommand, ReindexCommand, RootCommand};

/// Help for the public operator CLI, before command events or state are consulted.
pub fn operator_help(args: &[OsString]) -> Option<String> {
    let (first, tail) = match args {
        [] => return None,
        [flag] if is_help_flag(flag) || flag == "help" => return Some(top_level_help()),
        [first, tail @ ..] => (first, tail),
    };
    let command: fn() -> Command = match first.to_str()? {
        "serve" => serve_command,
        "adopt" => AdoptCommand::help_command,
        "reindex" => ReindexCommand::help_command,
        "admin" => AdminCommand::help_command,
        "root" => RootCommand::help_command,
        _ => return None,
    };
    render_command_help(command, tail)
}

fn top_level_help() -> String {
    Command::new("plainbase")
        .about("Manage and run a Plainbase server. With no arguments, start the server.")
        .version(PlainbaseConfig::VERSION)
        .disable_help_subcommand(true)
        .subcommands([
            serve_command(),
            AdoptCommand::help_command().name("adopt"),
            ReindexCommand::help_command().name("reindex"),
            AdminCommand::help_command(),
            RootCommand::help_command().name("root"),
            PathsCommand::help_command().name("paths"),
            Command::new("help").about("Print this usage."),
        ])
        .render_help()
        .to_string()
}

fn serve_command() -> Command {
    Command::new("serve")
        .bin_name("plainbase serve")
        .about("Start the Plainbase server.")
}

pub(super) fn is_help_flag(arg: &OsStr) -> bool {
    arg == "--help" || arg == "-h"
}

pub(super) fn render_command_help(
    command: impl FnOnce() -> Command,
    args: &[OsString],
) -> Option<String> {
    let leaf = match args {
        [flag] if is_help_flag(flag) || flag == "help" => None,
        [help, leaf] if help == "help" => Some(leaf),
        [leaf, flag] if is_help_flag(flag) => Some(leaf),
        _ => return None,
    };
    let mut command = command().disable_version_flag(true);
    if command.is_disable_help_flag_set() || (args[0] == "help" && !command.has_subcommands()) {
        return None;
    }
    let selected = if let Some(leaf) = leaf {
        command.find_subcommand(leaf)?;
        command.build();
        command.find_subcommand_mut(leaf)?
    } else {
        &mut command
    };
    Some(selected.render_help().to_string())
}

/// How the selected command treats its tail, after any subcommand name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailKind {
    /// All tokens are positional values, including flags and the option terminator.
    Flagless,
    /// No arguments are accepted, including a lone option terminator.
    Empty,
    /// The command accepts flags but has no option terminator. Only root add's path stays OS-native
    /// so its managed-root validator can report the path error in the established order.
    Flagged { native_path: Option<usize> },
}

/// Parses a command's original `args_os` tokens at the caller's chosen validation boundary.
/// `leaf` names a subcommand in the parser when the caller has already selected it.
pub fn parse_tail<P: Parser>(
    leaf: Option<&str>,
    tail: &[OsString],
    kind: TailKind,
) -> Result<P, clap::Error> {
    if leaf.is_none()
        && kind != TailKind::Flagless
        && let Some(help) = render_command_help(P::command, tail)
    {
        return Err(clap::Error::raw(ErrorKind::DisplayHelp, help));
    }

    let native_path = match kind {
        TailKind::Flagged { native_path } => native_path,
        _ => None,
    };
    if tail
        .iter()
        .enumerate()
        .any(|(index, token)| native_path != Some(index) && token.to_str().is_none())
    {
        return Err(clap::Error::raw(
            ErrorKind::InvalidUtf8,
            "argument is not UTF-8",
        ));
    }
    if kind == TailKind::Empty && !tail.is_empty() {
        return Err(clap::Error::raw(
            ErrorKind::UnknownArgument,
            "command takes no arguments",
        ));
    }
    let marker = OsStr::new("--");
    if matches!(kind, TailKind::Flagged { .. }) && tail.iter().any(|token| token == marker) {
        return Err(clap::Error::raw(
            ErrorKind::UnknownArgument,
            "unexpected argument '--'",
        ));
    }

    // After exact help forms, preserve literal operands and the existing usage diagnostics.
    let arguments = leaf
        .map(OsStr::new)
        .into_iter()
        .chain((kind == TailKind::Flagless).then_some(marker))
        .chain(tail.iter().map(OsString::as_os_str));
    let mut matches = P::command()
        .disable_help_flag(true)
        .disable_help_subcommand(true)
        .disable_version_flag(true)
        .no_binary_name(true)
        .try_get_matches_from(arguments)?;
    P::from_arg_matches_mut(&mut matches)
}

#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStringExt;

    use clap::Subcommand;
    use serde::Deserialize;

    use super::*;

    const CASES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/argv/tails.json"
    ));

    #[derive(Debug, Deserialize)]
    struct Cases {
        non_utf8: Vec<u8>,
        flagless_values: Vec<String>,
        flagged: Vec<String>,
        help_options: Vec<Vec<String>>,
        disabled_options: Vec<Vec<String>>,
    }

    #[derive(Debug, Parser, PartialEq, Eq)]
    struct FlatTail {
        value: OsString,
    }

    #[derive(Debug, Parser)]
    #[command(version = "1.0")]
    struct RootTail {
        #[command(subcommand)]
        subcommand: RootLeaf,
    }

    #[derive(Debug, Subcommand, PartialEq, Eq)]
    enum RootLeaf {
        Add {
            #[arg(long)]
            editable: bool,
        },
        List,
        Remove {
            name: OsString,
        },
    }

    #[test]
    fn command_tails_preserve_existing_argument_acceptance() {
        let cases: Cases = serde_json::from_str(CASES).unwrap();
        assert_eq!(cases.non_utf8.len(), 1);
        assert_eq!(cases.flagless_values.len(), 2);
        assert_eq!(cases.flagged.len(), 1);
        assert_eq!(cases.help_options.len(), 5);
        assert_eq!(cases.disabled_options.len(), 2);
        let flagged = TailKind::Flagged { native_path: None };

        let native_token = OsString::from_vec(cases.non_utf8);
        assert!(native_token.to_str().is_none());
        // Even an OsString positional refuses invalid UTF-8 at the shared usage boundary.
        let error = parse_tail::<FlatTail>(None, &[native_token], TailKind::Flagless).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidUtf8);
        assert_eq!(error.exit_code(), 2);

        for value in cases.flagless_values.into_iter().map(OsString::from) {
            let tail = std::slice::from_ref(&value);
            let flat = parse_tail::<FlatTail>(None, tail, TailKind::Flagless).unwrap();
            assert_eq!(flat.value, value);
            let leaf = parse_tail::<RootTail>(Some("remove"), tail, TailKind::Flagless).unwrap();
            assert_eq!(leaf.subcommand, RootLeaf::Remove { name: value });
        }

        let list = parse_tail::<RootTail>(Some("list"), &[], TailKind::Empty).unwrap();
        assert_eq!(list.subcommand, RootLeaf::List);
        let add_tail: Vec<_> = cases.flagged.into_iter().map(OsString::from).collect();
        let add = parse_tail::<RootTail>(Some("add"), &add_tail, flagged).unwrap();
        assert_eq!(add.subcommand, RootLeaf::Add { editable: true });

        let marker = [OsString::from("--")];
        let error = parse_tail::<RootTail>(Some("list"), &marker, TailKind::Empty).unwrap_err();
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains("command takes no arguments"));
        let error = parse_tail::<RootTail>(Some("add"), &marker, flagged).unwrap_err();
        assert_eq!(error.exit_code(), 2);
        assert!(error.to_string().contains("unexpected argument '--'"));

        for tail in cases.disabled_options {
            let tail: Vec<_> = tail.into_iter().map(OsString::from).collect();
            let error = parse_tail::<RootTail>(None, &tail, flagged).unwrap_err();
            assert_eq!(error.exit_code(), 2, "{tail:?}: {error}");
        }

        let mut mismatches = Vec::new();
        for tail in cases.help_options {
            let tail: Vec<_> = tail.into_iter().map(OsString::from).collect();
            let error = parse_tail::<RootTail>(None, &tail, flagged).unwrap_err();
            if error.kind() != ErrorKind::DisplayHelp || error.exit_code() != 0 {
                mismatches.push((tail, error.kind(), error.exit_code()));
            }
        }
        assert!(mismatches.is_empty(), "{mismatches:?}");
    }
}
