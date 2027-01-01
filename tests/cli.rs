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

#[test]
fn the_file_must_have_the_size_the_dimensions_give() {
    let dir = work_dir("cli_file_size");
    let z = dir.join("z.sz");
    let _ = std::fs::remove_file(&z);
    let z = z.to_str().unwrap();
    for n in ["8191", "8193"] {
        assert!(
            !sz3(&["-f", "-i", INPUT, "-1", n, "-M", "ABS", "1e-3", "-z", z])
                .status
                .success()
        );
        assert!(!Path::new(z).exists());
    }
    // bytes after the last whole value do not count
    let input = dir.join("odd.dat");
    let mut bytes = std::fs::read(INPUT).unwrap();
    bytes.extend([1, 2]);
    std::fs::write(&input, bytes).unwrap();
    ok(&[
        "-f",
        "-i",
        input.to_str().unwrap(),
        "-1",
        "8192",
        "-M",
        "ABS",
        "1e-3",
        "-z",
        z,
    ]);
}

#[test]
fn error_bounds_are_numbers() {
    let dir = work_dir("cli_bounds");
    let compress = |bound: &str| {
        let z = dir.join(format!("{}.sz", bound.replace('.', "_")));
        let args = [
            "-f",
            "-i",
            INPUT,
            "-1",
            "8192",
            "-M",
            "ABS",
            bound,
            "-z",
            z.to_str().unwrap(),
        ];
        sz3(&args).status.success().then(|| std::fs::read(&z).unwrap())
    };
    assert_eq!(compress("0x1p-4").unwrap(), compress("0.0625").unwrap());
    assert!(compress("abc").is_none());
}

#[cfg(target_os = "linux")]
#[test]
fn file_names_need_not_be_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let input = work_dir("cli_names").join(std::ffi::OsStr::from_bytes(b"\xe9.dat"));
    std::fs::copy(INPUT, &input).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_sz3"))
        .args(["-f", "-1", "8192", "-M", "ABS", "1e-3", "-i"])
        .arg(&input)
        .output()
        .unwrap();
    assert!(out.status.success());
}

#[test]
fn decompression_without_a_compressed_file() {
    let dir = work_dir("cli_no_compressed");
    let input = dir.join("in.dat");
    std::fs::copy(INPUT, &input).unwrap();
    let i = input.to_str().unwrap();
    let out = sz3(&["-f", "-1", "8192", "-i", i, "-x"]);
    assert_eq!(out.status.code(), Some(1));
    // -z without a name writes <input>.sz, which -x then reads
    ok(&["-f", "-1", "8192", "-i", i, "-z", "-x", "-M", "ABS", "1e-3"]);
    assert_eq!(std::fs::metadata(dir.join("in.dat.sz.out")).unwrap().len(), 32768);
    let bad = dir.join("missing/out");
    let out = sz3(&[
        "-f",
        "-1",
        "8192",
        "-i",
        i,
        "-o",
        bad.to_str().unwrap(),
        "-M",
        "ABS",
        "1e-3",
    ]);
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn printing_the_configuration_keeps_the_requested_bound() {
    let out = work_dir("cli_print").join("out");
    let r = sz3(&[
        "-f",
        "-1",
        "8192",
        "-i",
        INPUT,
        "-o",
        out.to_str().unwrap(),
        "-M",
        "REL",
        "1e-3",
        "-p",
    ]);
    assert!(r.status.success());
    assert!(String::from_utf8_lossy(&r.stdout).contains("RelErrorBound = 0.001"));
}

#[test]
fn compressing_and_decompressing_at_once_leaves_other_files_alone() {
    let dir = work_dir("cli_tmp");
    let input = dir.join("in.dat");
    std::fs::copy(INPUT, &input).unwrap();
    let (i, tmp, out) = (input.to_str().unwrap(), dir.join("in.dat.sz.tmp"), dir.join("out"));
    let o = out.to_str().unwrap();
    // where SZ3 keeps the compressed data meanwhile
    std::fs::write(&tmp, b"mine").unwrap();
    let bound = ["-M", "ABS", "1e-3"];
    ok(&[&["-f", "-1", "8192", "-i", i, "-o", o][..], &bound].concat());
    // no error bound
    assert_eq!(sz3(&["-f", "-1", "8192", "-i", i, "-o", o]).status.code(), Some(1));
    assert_eq!(std::fs::read(&tmp).unwrap(), b"mine");
    ok(&[&["-f", "-1", "8192", "-i", i, "-o", tmp.to_str().unwrap()][..], &bound].concat());
    assert_eq!(std::fs::read(&tmp).unwrap(), std::fs::read(&out).unwrap());
    // nobody reads the output: the files are still written, and the run fails
    std::fs::remove_file(&out).unwrap();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_sz3"))
        .args(["-f", "-1", "8192", "-i", i, "-o", o, "-a"])
        .args(bound)
        .stdout(writer)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
    assert_eq!(std::fs::metadata(&out).unwrap().len(), 32768);
}

#[test]
fn statistics_are_right_when_the_output_replaces_the_input() {
    let dir = std::env::temp_dir().join(format!("sz3-same-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a");
    let data: Vec<u8> = (0..20000).flat_map(|i| (i as f32 * 0.37).to_le_bytes()).collect();
    std::fs::write(&file, data).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_sz3"))
        .args(["-f", "-1", "20000", "-M", "ABS", "0.5", "-a", "-i"])
        .arg(&file)
        .arg("-o")
        .arg(&file)
        .output()
        .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success(), "{text}");
    assert!(!text.contains("PSNR = inf"), "{text}");
}

/// Endless input: reading stops at what the dimensions need.
#[cfg(unix)]
#[test]
fn input_is_not_read_beyond_the_dimensions() {
    let out = sz3(&[
        "-f",
        "-1",
        "300",
        "-M",
        "ABS",
        "1",
        "-i",
        "/dev/zero",
        "-z",
        "/dev/null",
    ]);
    assert!(!out.status.success());
    let out = Command::new(env!("CARGO_BIN_EXE_mdz"))
        .args(["/dev/zero", "-2", "10", "300", "-a", "1e-3"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[cfg(unix)]
#[test]
fn endless_files_are_not_read_whole() {
    let dir = work_dir("cli_endless");
    let out = dir.join("out");
    let out = out.to_str().unwrap();
    let limits = ["-c", "/dev/zero", "-M", "ABS", "0.001", "-z", out];
    let cases = [
        (vec!["-f", "-s", "/dev/zero", "-o", out], "magic number"),
        (
            [&["-f", "-i", INPUT, "-3", "128", "8", "8"][..], &limits].concat(),
            "too large",
        ),
    ];
    for (args, message) in cases {
        let r = sz3(&args);
        assert!(!r.status.success());
        assert!(String::from_utf8_lossy(&r.stderr).contains(message), "{args:?}");
    }
}

#[test]
fn bounds_are_given_or_refused() {
    let dir = work_dir("cli_bounds");
    let path = |name: &str| dir.join(name).to_str().unwrap().to_string();
    let (z, conf) = (path("a.sz"), path("a.config"));
    std::fs::write(&conf, "[GlobalSettings]\nRelErrorBound = 1e-4\nAbsErrorBound = 1e-2\n").unwrap();
    let run = |extra: &[&str]| {
        let base = ["-f", "-i", INPUT, "-3", "128", "8", "8", "-z", &z];
        sz3(&[&base[..], extra].concat())
    };
    let refused = [
        &["-M", "ABS_OR_REL", "1e-5"][..],
        &["-M", "ABS_AND_REL", "1e-5", "-A", "1", "-R", "1e-3"],
        &["-M", "ABS_OR_REL", "-R", "1e-5"],
        &["-M", "ABS_AND_REL", "-A", "1e-5"],
        &["-M", "ABS"],
        &["-M", "REL"],
        &["-M", "PSNR"],
        &["-M", "NORM", "-A", "1"],
        &["-M", "REL", "1e-4", "-R", "1e-6"],
        &["-M", "REL", "1e-4", "-A", "1e-6"],
        &["-M", "ABS", "1e-4", "-M", "REL"],
        &["-A", "1e-6"],
        &["-c", &conf, "-R", "1e-6"],
        &["-c", &conf, "-M", "PSNR"],
        &["-c", &conf, "-M", "ABS", "-R", "1e-6"],
    ];
    for args in refused {
        let r = run(args);
        assert!(!r.status.success(), "{args:?}");
        assert!(String::from_utf8_lossy(&r.stderr).contains("bound"), "{args:?}");
    }
    let taken = [
        &["-M", "ABS_OR_REL", "-A", "1e-3", "-R", "1e-5"][..],
        &["-M", "ABS_AND_REL", "-c", &conf],
        &["-M", "REL", "-c", &conf],
        &["-M", "ABS", "-A", "1e-3"],
        &["-M", "PSNR", "-S", "60"],
        &["-M", "NORM", "1"],
        &["-c", &conf],
        &["-c", &conf, "-A", "1e-6"],
    ];
    for args in taken {
        assert!(run(args).status.success(), "{args:?}");
    }
    // without the original, so only decompressing: the mode does not matter
    let out = path("a.out");
    ok(&["-f", "-s", &z, "-o", &out, "-M", "ABS_AND_REL", "1e-3"]);
    let far = std::fs::read(&out)
        .unwrap()
        .chunks(4)
        .zip(std::fs::read(INPUT).unwrap().chunks(4))
        .any(|(a, b)| {
            let v = |c: &[u8]| f32::from_le_bytes(c.try_into().unwrap());
            (v(a) - v(b)).abs() > 1.1e-6
        });
    assert!(!far, "-A counts without -M");
    // a bound without a mode is not taken for decompressing the file from before
    let r = sz3(&[
        "-f", "-i", INPUT, "-z", &z, "-o", &out, "-3", "8", "8", "128", "-A", "1e-6",
    ]);
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("needs its mode"));
    ok(&["-f", "-i", INPUT, "-z", &z, "-o", &out, "-3", "8", "8", "128", "-a"]);
    let global = |line: &str| format!("[GlobalSettings]\n{line}\n");
    for (text, message) in [
        (global("ErrorBoundMode = VR_REL"), "bad value"),
        (global("CmprAlgo = LOSSLESS"), "bad value"),
        (global("OpenMP = maybe"), "bad value"),
        (global("ErrorBoundMode = PSNR"), "needs a bound"),
        (global("RelErrorBound = 1e-6"), "needs a bound"),
        (global("ErrorBoundMode = ABS\nPSNRErrorBound = 90"), "needs a bound"),
        ("ErrorBoundMode = ABS\n".into(), "outside of its section"),
        (
            "[Global Settings]\nAbsErrorBound = 1\n".into(),
            "outside of its section",
        ),
    ] {
        std::fs::write(&conf, &text).unwrap();
        let r = run(&["-c", &conf]);
        assert!(!r.status.success());
        assert!(String::from_utf8_lossy(&r.stderr).contains(message), "{text}");
    }
    let mut c = sz3::Config::default();
    let text = "\u{feff}[GlobalSettings]\nErrorBoundMode = rel ; range\nOther = 1\n[AlgoSettings]\nLorenzo2ndOrder = Yes # on\n";
    c.load_ini(text).unwrap();
    assert!(c.error_bound_mode == sz3::config::eb::REL && c.lorenzo2);
    let before = c.clone();
    assert!(
        c.load_ini("[GlobalSettings]\nAbsErrorBound = 5\nCmprAlgo = x\n")
            .is_err()
    );
    assert!(c == before);
}

#[test]
fn analysis_keeps_the_original() {
    let dir = work_dir("cli_original");
    let path = |name: &str| dir.join(name).to_str().unwrap().to_string();
    let (data, link, out) = (path("data"), path("link"), path("out"));
    std::fs::copy(INPUT, &data).unwrap();
    let _ = std::fs::remove_file(&link);
    std::fs::hard_link(&data, &link).unwrap();
    for z in [&data, &link] {
        let r = sz3(&[
            "-f", "-i", &data, "-3", "128", "8", "8", "-M", "ABS", "1e-3", "-z", z, "-o", &out, "-a",
        ]);
        assert!(!r.status.success());
        assert!(std::fs::read(&data).unwrap() == std::fs::read(INPUT).unwrap());
    }
}
