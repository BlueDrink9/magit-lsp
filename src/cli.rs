//! Command line: the stdio server by default, plus the `keymap` subcommand.
//!
//! Subcommand output goes through [`run`] so there is exactly one place that
//! writes to stdout. The server path never uses this module's writers.

use crate::config::{self, LoadOptions, Profile};
use crate::manifest::{self, Format};
use crate::server::ServerOptions;
use std::io::Write;
use std::path::PathBuf;

/// What the process should do after the command line is parsed.
pub enum Outcome {
    /// Run the LSP server on stdio with these options.
    Server(ServerOptions),
    /// A subcommand ran; exit with this status.
    Done(i32),
}

/// Whether this build accepts test-only command-line options and environment
/// overrides.
///
/// Debug and test builds accept them; a release build must not, so a shipped
/// server exposes no testing knobs (`--open-promise-ms`, the draft deadline and
/// watcher-debounce overrides). See `test_only_env` and the inventory in
/// `docs/evidence/test-only-surface-gating.md`.
pub const TEST_ONLY_KNOBS: bool = cfg!(debug_assertions);

const USAGE: &str = "\
Usage: magit-lsp [--config <path>]
       magit-lsp keymap [--format json|vscode|neovim|markdown] [--profile standard|vim] [--config <path>] [--check]
       magit-lsp parity [--format markdown|json]
       magit-lsp --editor-helper <path>
       magit-lsp --sequence-editor-helper <prepared|preserve> <todo-path>
       magit-lsp --askpass <prompt>
       magit-lsp --version | --help

With no subcommand, run the LSP server on stdio. The keymap and parity
subcommands print generated tables and never speak LSP. `--editor-helper` is
Git's editor: it forwards the file to the running server and blocks until the
client confirms or cancels. `--askpass` is Git's credential prompt: it asks the
running server for a secret and prints it on stdout.
";

const PARITY_USAGE: &str = "\
Usage: magit-lsp parity [--format markdown|json]

Print the Magit command parity table. `cargo xtask parity` is the same
command through the cargo alias.
";

const KEYMAP_USAGE: &str = "\
Usage: magit-lsp keymap [--format json|vscode|neovim|markdown] [--profile standard|vim] [--config <path>] [--check]

Without --profile, emit every shipped profile. --check validates the merged
keymap and prints OK; combine it with --format to emit only when valid.
";

/// Parse the command line and run any subcommand, writing to `out` and `err`.
pub fn run(
    args: impl Iterator<Item = String>,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Outcome {
    let outcome = dispatch(args.collect(), out, err);
    let _ = out.flush();
    let _ = err.flush();
    outcome
}

fn dispatch(args: Vec<String>, out: &mut impl Write, err: &mut impl Write) -> Outcome {
    match args.first().map(String::as_str) {
        None => Outcome::Server(ServerOptions::default()),
        Some("keymap") => run_keymap(&args[1..], out, err),
        Some("parity") => run_parity(&args[1..], out, err),
        Some("--editor-helper") => run_editor_helper(&args[1..], err),
        Some("--sequence-editor-helper") => run_sequence_editor_helper(&args[1..], err),
        Some("--askpass") => run_askpass(&args[1..], out, err),
        Some("--version") | Some("-V") => {
            let _ = writeln!(out, "magit-lsp {}", env!("CARGO_PKG_VERSION"));
            Outcome::Done(0)
        }
        Some("--help") | Some("-h") => {
            let _ = write!(out, "{USAGE}");
            Outcome::Done(0)
        }
        Some(flag) if flag.starts_with('-') => match parse_server_args(&args, TEST_ONLY_KNOBS) {
            Ok(options) => Outcome::Server(options),
            Err(message) => {
                let _ = writeln!(err, "{message}\n\n{USAGE}");
                Outcome::Done(2)
            }
        },
        Some(other) => {
            let _ = writeln!(err, "unknown subcommand `{other}`\n\n{USAGE}");
            Outcome::Done(2)
        }
    }
}

/// Read an environment variable that exists only for tests.
///
/// Debug and test builds return the variable's value; a release build always
/// returns `None`, so a shipped server exposes no test-only tuning knobs.
pub(crate) fn test_only_env(name: &str) -> Option<String> {
    if TEST_ONLY_KNOBS {
        std::env::var(name).ok()
    } else {
        None
    }
}

/// The server accepts `--config`; `--open-promise-ms` is a test-only seam that
/// only a debug or test build (`test_only`) accepts. Anything else is a usage
/// error.
pub fn parse_server_args(args: &[String], test_only: bool) -> Result<ServerOptions, String> {
    let mut options = ServerOptions::default();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--config" {
            let value = iter.next().ok_or("`--config` needs a path")?;
            options.config_path = Some(PathBuf::from(value));
        } else if let Some(value) = arg.strip_prefix("--config=") {
            options.config_path = Some(PathBuf::from(value));
        } else if test_only {
            if arg == "--open-promise-ms" {
                let value = iter.next().ok_or("`--open-promise-ms` needs a value")?;
                options.open_promise_ms = Some(parse_promise_ms(value)?);
            } else if let Some(value) = arg.strip_prefix("--open-promise-ms=") {
                options.open_promise_ms = Some(parse_promise_ms(value)?);
            } else {
                return Err(format!("unknown option `{arg}`"));
            }
        } else {
            return Err(format!("unknown option `{arg}`"));
        }
    }
    Ok(options)
}

fn parse_promise_ms(value: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .map_err(|_| format!("`--open-promise-ms` needs a non-negative integer, got `{value}`"))
}

struct KeymapArgs {
    format: Option<Format>,
    profile: Option<Profile>,
    config_path: Option<PathBuf>,
    check: bool,
}

fn parse_keymap_args(args: &[String]) -> Result<KeymapArgs, String> {
    let mut parsed = KeymapArgs {
        format: None,
        profile: None,
        config_path: None,
        check: false,
    };
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--check" {
            parsed.check = true;
        } else if arg == "--format" {
            let value = iter.next().ok_or("`--format` needs a value")?;
            parsed.format = Some(Format::parse(value)?);
        } else if let Some(value) = arg.strip_prefix("--format=") {
            parsed.format = Some(Format::parse(value)?);
        } else if arg == "--profile" {
            let value = iter.next().ok_or("`--profile` needs a value")?;
            parsed.profile = Some(Profile::parse(value)?);
        } else if let Some(value) = arg.strip_prefix("--profile=") {
            parsed.profile = Some(Profile::parse(value)?);
        } else if arg == "--config" {
            let value = iter.next().ok_or("`--config` needs a path")?;
            parsed.config_path = Some(PathBuf::from(value));
        } else if let Some(value) = arg.strip_prefix("--config=") {
            parsed.config_path = Some(PathBuf::from(value));
        } else {
            return Err(format!("unknown option `{arg}`"));
        }
    }
    Ok(parsed)
}

fn run_keymap(args: &[String], out: &mut impl Write, err: &mut impl Write) -> Outcome {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        let _ = write!(out, "{KEYMAP_USAGE}");
        return Outcome::Done(0);
    }
    let parsed = match parse_keymap_args(args) {
        Ok(parsed) => parsed,
        Err(message) => {
            let _ = writeln!(err, "{message}\n\n{KEYMAP_USAGE}");
            return Outcome::Done(2);
        }
    };

    let profiles = match parsed.profile {
        Some(profile) => vec![profile],
        None => vec![Profile::Standard, Profile::Vim],
    };

    let options = LoadOptions {
        config_path: parsed.config_path,
        ..Default::default()
    };
    let config = match config::load_config(&options) {
        Ok(config) => config,
        Err(error) => {
            let _ = writeln!(err, "{error}");
            return Outcome::Done(1);
        }
    };

    if parsed.check {
        if let Err(error) = manifest::check(&profiles, &config) {
            let _ = writeln!(err, "{error}");
            return Outcome::Done(1);
        }
        // `--check` alone is a validator; with an explicit `--format` it gates
        // the emission.
        if parsed.format.is_none() {
            let _ = writeln!(out, "OK");
            return Outcome::Done(0);
        }
    }

    let format = parsed.format.unwrap_or(Format::Json);
    if let Err(error) = manifest::render(format, &profiles, &config, out) {
        let _ = writeln!(err, "{error}");
        return Outcome::Done(1);
    }
    Outcome::Done(0)
}

/// Git's editor: forward the file to the running server, then wait for a reply.
fn run_editor_helper(args: &[String], err: &mut impl Write) -> Outcome {
    let path = match args {
        [path] => path,
        _ => {
            let _ = writeln!(
                err,
                "`--editor-helper` needs exactly one file path\n\n{USAGE}"
            );
            return Outcome::Done(2);
        }
    };
    match crate::editor::run_helper(path) {
        Ok(true) => Outcome::Done(0),
        // `false` lets Git abort the operation, which is what cancel means.
        Ok(false) => Outcome::Done(1),
        Err(error) => {
            let _ = writeln!(err, "{error}");
            Outcome::Done(1)
        }
    }
}

/// Git's sequence editor: copy the external prepared plan into its todo file.
fn run_sequence_editor_helper(args: &[String], err: &mut impl Write) -> Outcome {
    let (mode, path) = match args {
        [mode, path] => (mode.as_str(), path),
        _ => {
            let _ = writeln!(
                err,
                "`--sequence-editor-helper` needs a mode and todo path\n\n{USAGE}"
            );
            return Outcome::Done(2);
        }
    };
    let policy = match mode {
        "prepared" => crate::rebase_sequence_editor::SequenceEditorPolicy::PreparedReplacement,
        "preserve" => crate::rebase_sequence_editor::SequenceEditorPolicy::PreserveAutosquash,
        _ => {
            let _ = writeln!(err, "unknown sequence-editor mode `{mode}`");
            return Outcome::Done(2);
        }
    };
    match crate::rebase_sequence_editor::apply_policy(std::path::Path::new(path), policy) {
        Ok(()) => Outcome::Done(0),
        Err(error) => {
            let _ = writeln!(err, "{error}");
            Outcome::Done(1)
        }
    }
}

/// Git's askpass: ask the running server for a secret and print it.
fn run_askpass(args: &[String], out: &mut impl Write, err: &mut impl Write) -> Outcome {
    let prompt = match args {
        [prompt] => prompt,
        _ => {
            let _ = writeln!(err, "`--askpass` needs exactly one prompt\n\n{USAGE}");
            return Outcome::Done(2);
        }
    };
    match crate::editor::run_askpass(prompt) {
        Ok(Some(secret)) => {
            // The secret is the helper's whole output; never log it.
            let _ = writeln!(out, "{secret}");
            Outcome::Done(0)
        }
        // A cancelled prompt must make Git abort instead of retrying forever.
        Ok(None) => Outcome::Done(1),
        Err(error) => {
            let _ = writeln!(err, "{error}");
            Outcome::Done(1)
        }
    }
}

/// Print the Magit parity table.
fn run_parity(args: &[String], out: &mut impl Write, err: &mut impl Write) -> Outcome {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        let _ = write!(out, "{PARITY_USAGE}");
        return Outcome::Done(0);
    }
    let mut format = "markdown";
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--format" {
            match iter.next() {
                Some(value) => format = value,
                None => {
                    let _ = writeln!(err, "`--format` needs a value\n\n{PARITY_USAGE}");
                    return Outcome::Done(2);
                }
            }
        } else if let Some(value) = arg.strip_prefix("--format=") {
            format = value;
        } else {
            let _ = writeln!(err, "unknown option `{arg}`\n\n{PARITY_USAGE}");
            return Outcome::Done(2);
        }
    }
    let text = match format {
        "markdown" => crate::parity::markdown(),
        "json" => crate::parity::json(),
        other => {
            let _ = writeln!(
                err,
                "unknown format `{other}`; expected markdown or json\n\n{PARITY_USAGE}"
            );
            return Outcome::Done(2);
        }
    };
    let _ = out.write_all(text.as_bytes());
    Outcome::Done(0)
}
