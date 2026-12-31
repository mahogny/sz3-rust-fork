//! What the command line tools share: reading values, and output that survives a reader who stops
//! reading, where `print!` and `eprintln!` would panic.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use sz3::SzData;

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

/// Reads a compressed file. Of one that is no SZ3 stream only the start, which decompressing refuses.
#[allow(dead_code)] // each tool compiles this module
pub fn read_stream(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut file).take(16).read_to_end(&mut bytes)?;
    if bytes.starts_with(&sz3::config::SZ3_MAGIC_NUMBER.to_le_bytes()) {
        file.read_to_end(&mut bytes)?;
    }
    Ok(bytes)
}

/// Reads the first `num` values of a file. If `all`, it must hold no more; as in C++, bytes after the
/// last whole value are ignored. Reads no more than it needs, as the file may be large or endless.
pub fn read_values<T: SzData>(path: &Path, num: usize, all: bool) -> Result<Vec<T>, String> {
    let name = path.display();
    let failed = |e: std::io::Error| format!("cannot read {name}: {e}");
    let wrong = |have: usize| have < num || (all && have > num);
    let file = File::open(path).map_err(failed)?;
    let info = file.metadata().map_err(failed)?;
    let mut values = Vec::new();
    if info.is_file() {
        let have = (info.len() / T::SIZE as u64) as usize;
        if wrong(have) {
            return Err(format!("{name}: {have} values, but the dimensions need {num}"));
        }
        values
            .try_reserve_exact(num)
            .map_err(|_| format!("{name}: not enough memory"))?;
    }
    let limit = (num as u64 + all as u64).saturating_mul(T::SIZE as u64);
    let mut file = file.take(limit);
    let mut piece = Vec::new();
    loop {
        piece.clear();
        let size = T::SIZE << 16;
        if file
            .by_ref()
            .take(size as u64)
            .read_to_end(&mut piece)
            .map_err(failed)?
            == 0
        {
            break;
        }
        values.extend(piece.chunks_exact(T::SIZE).map(T::read_le));
    }
    if wrong(values.len()) {
        let more = if values.len() > num { "more" } else { "fewer" };
        return Err(format!("{name}: {more} values than the {num} the dimensions need"));
    }
    Ok(values)
}

macro_rules! out {
    ($($a:tt)*) => { $crate::common::put(format_args!($($a)*)) };
}

macro_rules! outln {
    ($($a:tt)*) => { $crate::common::put(format_args!("{}\n", format_args!($($a)*))) };
}
