//! Output of the command line tools that survives a reader who stops reading, where `print!` and
//! `eprintln!` would panic.

use std::io::Write;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

static LOST: AtomicBool = AtomicBool::new(false);

/// Writes to standard output. After a failure the rest is dropped, so the work itself is still
/// finished; [`exit_code`] reports it.
pub fn put(args: std::fmt::Arguments) {
    if !LOST.load(Ordering::Relaxed) && std::io::stdout().write_fmt(args).is_err() {
        LOST.store(true, Ordering::Relaxed);
    }
}

/// The exit code of a tool, after printing its error.
pub fn exit_code(tool: &str, result: Result<(), String>) -> ExitCode {
    if let Err(e) = &result {
        let _ = writeln!(std::io::stderr(), "{tool}: {e}");
    }
    if std::io::stdout().flush().is_err() {
        LOST.store(true, Ordering::Relaxed);
    }
    if result.is_err() || LOST.load(Ordering::Relaxed) {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

macro_rules! out {
    ($($a:tt)*) => { $crate::common::put(format_args!($($a)*)) };
}

macro_rules! outln {
    ($($a:tt)*) => { $crate::common::put(format_args!("{}\n", format_args!($($a)*))) };
}
