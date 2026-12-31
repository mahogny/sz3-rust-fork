//! SZ3's command line test (tools/test/cli_no_dimensions.cmake).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn sz3(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sz3")).args(args).output().unwrap()
}

fn ok(args: &[&str]) {
    let out = sz3(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn work_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

const INPUT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/testfloat_8_8_128.dat");

#[test]
fn decompression_reads_the_dimensions_from_the_stream() {
    let dir = work_dir("cli_no_dimensions");
    let path = |name: &str| dir.join(name).to_str().unwrap().to_string();
    let (z, reference) = (path("input.sz3"), path("reference.dat"));
    ok(&[
        "-f", "-i", INPUT, "-3", "128", "8", "8", "-M", "ABS", "0.001", "-z", &z, "-o", &reference,
    ]);
    let expected = std::fs::read(&reference).unwrap();
    for (name, flags) in [("modern", ["-z", "-o"]), ("sz2", ["-s", "-x"])] {
        for analysis in [false, true] {
            let out = path(&format!("{name}_{analysis}.dat"));
            let mut args = vec!["-f", flags[0], &z, flags[1], &out];
            if analysis {
                args.extend(["-i", INPUT, "-a"]);
            }
            ok(&args);
            assert!(std::fs::read(&out).unwrap() == expected, "{args:?}");
        }
    }
}

#[test]
fn compression_requires_positive_dimensions() {
    let dir = work_dir("cli_bad_dimensions");
    let z = dir.join("invalid.sz3");
    let base = ["-f", "-i", INPUT, "-M", "ABS", "0.001", "-z", z.to_str().unwrap()];
    for extra in [&[][..], &["-1", "0"]] {
        let out = sz3(&[&base[..], extra].concat());
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("dimension"), "{extra:?}");
    }
}

// A misspelt mode must not compress with some other bound.
#[test]
fn unknown_error_bound_mode_is_an_error() {
    let z = work_dir("cli_bad_mode").join("out.sz3");
    let out = sz3(&[
        "-f",
        "-i",
        INPUT,
        "-3",
        "128",
        "8",
        "8",
        "-M",
        "RELL",
        "1e-3",
        "-z",
        z.to_str().unwrap(),
    ]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("RELL"));
}
