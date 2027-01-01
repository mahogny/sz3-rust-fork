//! `sz3` command line tool, argument-compatible with SZ3's C++ `sz3`.

#[macro_use]
mod common;

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use sz3::bytes::ByteWriter;
use sz3::config::{EB_MAP, SZ3_DATA_VER, SZ3_VERSION, algo, eb, enum_to_string, fmt_g_prec, match_enum, strtod};
use sz3::{Config, SzData, compress, decompress_with, stats};

fn usage() -> ! {
    out!(
        "Note: SZ3 command line arguments are backward compatible with SZ2, \n\
         \x20     use -h2 to show the supported SZ2 command line arguments. \n\
         Usage: sz3 <options>\n\
         Options:\n\
         * general options:\n\
         \t-h: print the help information\n\
         \t-h2: print the help information for SZ2 style command line\n\
         \t-v: print the version number\n\
         \t-a : print compression results such as distortions\n\
         * input and output:\n\
         \t-i <path> : original input file in binary format\n\
         \t-o <path> : decompressed file in binary format\n\
         \t-z <path> : compressed file\n\
         \t-t : store decompressed file in text format\n\
         * data type:\n\
         \t-f: single precision (float type)\n\
         \t-d: double precision (double type)\n\
         \t-I <width>: integer type (width = 32 or 64)\n\
         * configuration file: \n\
         \t-c <configuration file> : configuration file sz.config\n\
         * error control: (the error control parameters here will overwrite the setting in sz.config)\n\
         \t-M <error control mode> <error bound (optional)> \n\
         \terror control mode as follows: \n\
         \t\tABS (absolute error bound)\n\
         \t\tREL (value range based error bound, so a.k.a., VR_REL)\n\
         \t\tPSNR (peak signal-to-noise ratio)\n\
         \t\tNORM (norm2 error : sqrt(sum(xi-xi')^2)\n\
         \t\tABS_AND_REL (using min{{ABS, REL}})\n\
         \t\tABS_OR_REL (using max{{ABS, REL}})\n\
         \terror bound can be set directly after the error control mode, or separately with the following options:\n\
         \t\t-A <absolute error bound>: specifying absolute error bound\n\
         \t\t-R <value_range based relative error bound>: specifying relative error bound\n\
         \t\t-S <PSNR>: specifying PSNR\n\
         \t\t-N <normErr>: specifying normErr\n\
         * dimensions: \n\
         \t-1 <nx> : dimension for 1D data such as data[nx]\n\
         \t-2 <nx> <ny> : dimensions for 2D data such as data[ny][nx]\n\
         \t-3 <nx> <ny> <nz> : dimensions for 3D data such as data[nz][ny][nx] \n\
         \t-4 <nx> <ny> <nz> <np>: dimensions for 4D data such as data[np][nz][ny][nx] \n\
         * examples: \n\
         \tsz3 -f -i test.dat    -z test.dat.sz     -3 8 8 128 -M ABS 1e-3 \n\
         \tsz3 -f -s test.dat.sz -o test.dat.sz.out -i test.dat -a \n\
         \tsz3 -f -i test.dat    -o test.dat.sz.out -3 8 8 128 -M ABS_AND_REL -A 1 -R 1e-3 -a \n\
         \tsz3 -f -i test.dat    -o test.dat.sz.out -3 8 8 128 -c sz.config \n\
         \tsz3 -f -i test.dat    -o test.dat.sz.out -3 8 8 128 -c sz.config -M ABS 1e-3 -a\n"
    );
    std::process::exit(0);
}

#[derive(Clone, Copy, PartialEq)]
enum DType {
    F32,
    F64,
    I32,
    I64,
}

struct Args {
    binary_output: bool,
    print_cmp_results: bool,
    print_meta: bool,
    compression: bool,
    decompression: bool,
    dtype: DType,
    in_path: Option<OsString>,
    cmp_path: Option<OsString>,
    con_path: Option<OsString>,
    dec_path: Option<OsString>,
    /// `-i in -o out`: the compressed data is not kept.
    in_memory: bool,
    eb_mode: Option<String>,
    eb: Option<f64>,
    abs: Option<f64>,
    rel: Option<f64>,
    psnr: Option<f64>,
    norm: Option<f64>,
    dims: Vec<usize>,
}

fn parse_dim(s: &str) -> Result<usize, String> {
    match s.parse::<usize>() {
        Ok(v) if v > 0 && s.as_bytes()[0].is_ascii_digit() => Ok(v),
        _ => Err(format!("invalid dimension '{s}'")),
    }
}

/// An error bound: the number at the start of `s`. C++ takes text without one as 0, which stores
/// the data losslessly.
fn parse_bound(s: &str) -> Result<f64, String> {
    strtod(s).ok_or_else(|| format!("invalid error bound '{s}'"))
}

/// `path` with `suffix` appended.
fn with_suffix(path: &OsStr, suffix: &str) -> OsString {
    let mut p = path.to_owned();
    p.push(suffix);
    p
}

fn parse_args(argv: &[OsString]) -> Result<Args, String> {
    let mut a = Args {
        binary_output: true,
        print_cmp_results: false,
        print_meta: false,
        compression: false,
        decompression: false,
        dtype: DType::F32,
        in_path: None,
        cmp_path: None,
        con_path: None,
        dec_path: None,
        in_memory: false,
        eb_mode: None,
        eb: None,
        abs: None,
        rel: None,
        psnr: None,
        norm: None,
        dims: Vec::new(),
    };
    if argv.len() == 1 {
        usage();
    }
    let mut sz2mode = false;
    let mut i = 1;
    let next_path = |i: &mut usize, what: &str| -> Result<OsString, String> {
        *i += 1;
        argv.get(*i).cloned().ok_or_else(|| format!("missing value for {what}"))
    };
    let next = |i: &mut usize, what: &str| next_path(i, what).map(|s| s.to_string_lossy().into_owned());
    // The next argument, unless it is an option.
    let optional = |i: usize| {
        argv.get(i + 1)
            .filter(|p| !p.as_encoded_bytes().starts_with(b"-"))
            .cloned()
    };
    while i < argv.len() {
        let arg = &*argv[i].to_string_lossy();
        let b = arg.as_bytes();
        if b.first() != Some(&b'-') || b.len() != 2 {
            if arg == "-h2" {
                out!("{}", include_str!("sz2_usage.txt"));
                std::process::exit(0);
            } else if arg == "--help" {
                usage();
            }
            return Err(format!("unrecognized argument: {arg}"));
        }
        match b[1] {
            b'h' => usage(),
            b'v' => {
                outln!("SZ3 Version: {SZ3_VERSION}");
                outln!("SZ3 Data Format Version: {SZ3_DATA_VER}");
                std::process::exit(0);
            }
            b'b' => a.binary_output = true,
            b't' => a.binary_output = false,
            b'a' => a.print_cmp_results = true,
            b'p' => a.print_meta = true,
            b'z' => {
                a.compression = true;
                if let Some(p) = optional(i) {
                    a.cmp_path = Some(p);
                    i += 1;
                }
            }
            b'x' => {
                sz2mode = true;
                a.decompression = true;
                if let Some(p) = optional(i) {
                    a.dec_path = Some(p);
                    i += 1;
                }
            }
            b'f' => a.dtype = DType::F32,
            b'd' => a.dtype = DType::F64,
            b'I' => {
                let w = next(&mut i, "-I")?;
                a.dtype = match w.parse::<i32>() {
                    Ok(32) => DType::I32,
                    Ok(64) => DType::I64,
                    _ => return Err(format!("integer width must be 32 or 64, got '{w}'")),
                };
            }
            b'i' => a.in_path = Some(next_path(&mut i, "-i")?),
            b'o' => a.dec_path = Some(next_path(&mut i, "-o")?),
            b's' => {
                sz2mode = true;
                a.cmp_path = Some(next_path(&mut i, "-s")?);
            }
            b'c' => a.con_path = Some(next_path(&mut i, "-c")?),
            c @ b'1'..=b'4' => {
                let n = (c - b'0') as usize;
                a.dims.clear();
                for _ in 0..n {
                    a.dims.push(parse_dim(&next(&mut i, "dimension")?)?);
                }
            }
            b'M' => {
                let mode = next(&mut i, "-M")?;
                // match_enum keeps the default for an unknown name, which would take a typo as ABS.
                if mode != "VR_REL" && !EB_MAP.iter().any(|(k, _)| k.eq_ignore_ascii_case(&mode)) {
                    return Err(format!("unknown error bound mode: {mode}"));
                }
                a.eb_mode = Some(mode);
                // The last -M counts, and not with the bound of one before.
                a.eb = None;
                if let Some(p) = optional(i) {
                    a.eb = Some(parse_bound(&p.to_string_lossy())?);
                    i += 1;
                }
            }
            b'A' => a.abs = Some(parse_bound(&next(&mut i, "-A")?)?),
            b'R' => a.rel = Some(parse_bound(&next(&mut i, "-R")?)?),
            b'N' => a.norm = Some(parse_bound(&next(&mut i, "-N")?)?),
            b'S' => a.psnr = Some(parse_bound(&next(&mut i, "-S")?)?),
            _ => return Err(format!("unknown option: {arg}")),
        }
        i += 1;
    }
    if a.in_path.is_none() && a.cmp_path.is_none() {
        return Err(
            "you need to specify either a raw binary data file (-i) or a compressed data file (-s/-z) as input".into(),
        );
    }
    if !sz2mode && a.in_path.is_some() && a.cmp_path.is_some() {
        a.compression = true;
    }
    if a.cmp_path.is_some() && a.dec_path.is_some() {
        a.decompression = true;
    }
    if let (Some(_), None, Some(_)) = (&a.in_path, &a.cmp_path, &a.dec_path) {
        a.compression = true;
        a.decompression = true;
        a.in_memory = true;
    }
    let bound = [a.abs, a.rel, a.psnr, a.norm].iter().any(Option::is_some);
    if a.compression && a.in_path.is_some() && a.eb_mode.is_none() && a.con_path.is_none() && bound {
        // Not taken for decompressing and comparing with the input, which needs no bound.
        return Err("an error bound (-A, -R, -S, -N) needs its mode (-M) or a configuration file (-c)".into());
    }
    if a.in_path.is_none() || (a.eb_mode.is_none() && a.con_path.is_none()) {
        a.compression = false;
    }
    if a.in_memory && !a.compression {
        return Err("compression needs an error bound (-M or -c)".into());
    }
    if a.decompression && a.cmp_path.is_none() && !a.in_memory {
        // -z without a name writes <input>.sz
        match &a.in_path {
            Some(inp) if a.compression => a.cmp_path = Some(with_suffix(inp, ".sz")),
            _ => return Err("decompression needs the compressed file (-s/-z)".into()),
        }
    }
    if !a.compression && !a.decompression {
        return Err(
            "nothing to do: specify compression (-i with -z/-o, and an error bound with -M or -c) or decompression (-s/-x)".into(),
        );
    }
    Ok(a)
}

fn write_values<T: SzData + std::fmt::Display>(path: &Path, v: &[T], binary: bool) -> Result<(), String> {
    let err = |e: std::io::Error| format!("cannot write {}: {e}", path.display());
    let mut f = std::fs::File::create(path).map_err(err)?;
    // in pieces, so the output is never held twice
    if binary {
        let mut b = Vec::new();
        for c in v.chunks(1 << 16) {
            b.clear();
            b.put_slice(c);
            f.write_all(&b).map_err(err)?;
        }
        return Ok(());
    }
    let mut f = std::io::BufWriter::new(f);
    for x in v {
        writeln!(f, "{}", fmt_text(x)).map_err(err)?;
    }
    f.flush().map_err(err)
}

/// `ostream << value`: integers as is, floats in `%g`.
fn fmt_text<T: SzData + std::fmt::Display>(x: &T) -> String {
    if T::IS_FLOAT {
        fmt_g_prec(x.to_f64(), 6)
    } else {
        x.to_string()
    }
}

/// Whether two paths lead to one file, also by a link.
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let id = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()));
        id(a).is_some() && id(a) == id(b)
    }
    #[cfg(not(unix))]
    {
        let id = |p: &Path| std::fs::canonicalize(p).ok();
        id(a).is_some() && id(a) == id(b)
    }
}

/// Returns the compressed data if it was not written to a file.
fn run_compress<T: SzData>(a: &Args, conf: &Config) -> Result<Option<Vec<u8>>, String> {
    let inp = Path::new(a.in_path.as_deref().unwrap());
    let data = common::read_values::<T>(inp, conf.num, true)?;
    let t = Instant::now();
    let bytes = compress(conf, &data).map_err(|e| e.to_string())?;
    let secs = t.elapsed().as_secs_f64();
    let ratio = (conf.num * T::SIZE) as f64 / bytes.len() as f64;
    let report = || {
        outln!("compression ratio = {ratio:.2} ");
        outln!("compression time = {secs:.6}");
    };
    if a.in_memory {
        report();
        return Ok(Some(bytes));
    }
    let out = a
        .cmp_path
        .clone()
        .unwrap_or_else(|| with_suffix(inp.as_os_str(), ".sz"));
    let path = Path::new(&out);
    let out = path.display();
    if a.print_cmp_results && a.decompression && same_file(path, inp) {
        return Err(format!("-a needs the original data, which {out} would replace"));
    }
    std::fs::write(path, &bytes).map_err(|e| format!("cannot write {out}: {e}"))?;
    report();
    outln!("compressed data file = {out}");
    Ok(None)
}

/// Decompresses `cmp`, or the compressed file.
fn run_decompress<T: SzData + std::fmt::Display>(
    a: &Args,
    conf: &mut Config,
    cmp: Option<Vec<u8>>,
) -> Result<(), String> {
    let cmp_path = Path::new(a.cmp_path.as_deref().unwrap_or_default());
    let cmp = match cmp {
        Some(cmp) => cmp,
        None => common::read_stream(cmp_path).map_err(|e| format!("cannot read {}: {e}", cmp_path.display()))?,
    };
    let t = Instant::now();
    let dec = decompress_with::<T>(conf, &cmp).map_err(|e| e.to_string())?;
    let secs = t.elapsed().as_secs_f64();
    let out = a
        .dec_path
        .clone()
        .unwrap_or_else(|| with_suffix(cmp_path.as_os_str(), ".out"));
    let out = Path::new(&out);
    // Before writing, as the output may replace the original.
    let ori = a
        .print_cmp_results
        .then(|| common::read_values::<T>(Path::new(a.in_path.as_deref().unwrap()), dec.len(), true));
    write_values(out, &dec, a.binary_output)?;
    if let Some(ori) = ori {
        let ori = ori?;
        out!("{}", stats::verify(&ori, &dec).report());
    }
    outln!(
        "compression ratio = {:.6}",
        (conf.num * T::SIZE) as f64 / cmp.len() as f64
    );
    outln!("decompression time = {secs:.6} seconds.");
    outln!("decompressed file = {}", out.display());
    Ok(())
}

fn run(argv: &[OsString]) -> Result<(), String> {
    let a = parse_args(argv)?;
    process(&a)
}

/// Marks a bound that neither the command line nor the configuration file gave.
const UNSET: f64 = f64::from_bits(0x7ff8_0000_dead_beef);

/// Sets the error bound mode and its bounds, after the configuration file was read into `conf`. No
/// bound that was given is left out, and no default taken in its place, without an error.
fn set_bounds(a: &Args, conf: &mut Config) -> Result<(), String> {
    if let Some(mode) = &a.eb_mode {
        match_enum(mode, EB_MAP, &mut conf.error_bound_mode);
        if mode == "VR_REL" {
            conf.error_bound_mode = eb::REL;
        }
    }
    let mode = enum_to_string(conf.error_bound_mode, EB_MAP);
    let (abs, rel) = (0, 1);
    let used = match conf.error_bound_mode {
        eb::ABS => &[abs][..],
        eb::REL => &[rel],
        eb::PSNR => &[2],
        eb::L2NORM => &[3],
        eb::ABS_AND_REL | eb::ABS_OR_REL => &[abs, rel],
        _ => return Err("wrong error bound mode setting by using the option '-M'".into()),
    };
    let options = ["-A", "-R", "-S", "-N"];
    let mut given = [a.abs, a.rel, a.psnr, a.norm];
    if let Some(v) = a.eb {
        let &[i] = used else {
            return Err(format!("{mode} takes two bounds: give them with -A and -R"));
        };
        if given[i].replace(v).is_some() {
            return Err(format!("two error bounds: after -M and with {}", options[i]));
        }
    }
    let defaults = Config::default();
    let bounds = [
        (&mut conf.abs_error_bound, defaults.abs_error_bound),
        (&mut conf.rel_error_bound, defaults.rel_error_bound),
        (&mut conf.psnr_error_bound, defaults.psnr_error_bound),
        (&mut conf.l2norm_error_bound, defaults.l2norm_error_bound),
    ];
    // A file that says nothing of bounds means ABS 1e-3, as sz3.config documents.
    let nothing_said = a.eb_mode.is_none()
        && conf.error_bound_mode == eb::ABS
        && bounds.iter().all(|(bound, _)| bound.to_bits() == UNSET.to_bits());
    let lossless = conf.cmpr_algo == algo::LOSSLESS;
    for (i, (bound, default)) in bounds.into_iter().enumerate() {
        let option = options[i];
        if given[i].is_some() && !used.contains(&i) {
            return Err(format!("the error bound mode {mode} does not use the bound {option}"));
        }
        if let Some(v) = given[i] {
            *bound = v;
        } else if bound.to_bits() == UNSET.to_bits() {
            if used.contains(&i) && !nothing_said && !lossless {
                return Err(format!("the error bound mode {mode} needs a bound: {option}"));
            }
            *bound = default;
        }
    }
    Ok(())
}

fn process(a: &Args) -> Result<(), String> {
    // -1 nx / -2 nx ny / ...: the fastest dimension comes first on the command line.
    let rev: Vec<usize> = a.dims.iter().rev().copied().collect();
    // Without dimensions only decompression runs, and it takes them from the stream.
    let mut conf = if rev.is_empty() {
        Config::default()
    } else {
        Config::new(&rev).map_err(|e| e.to_string())?
    };
    if a.compression {
        conf.abs_error_bound = UNSET;
        conf.rel_error_bound = UNSET;
        conf.psnr_error_bound = UNSET;
        conf.l2norm_error_bound = UNSET;
        if let Some(p) = &a.con_path {
            conf.load_cfg(p).map_err(|e| e.to_string())?;
        }
        set_bounds(a, &mut conf)?;
    }
    let mut cmp = None;
    if a.compression {
        if a.dims.is_empty() {
            return Err("compression needs the dimensions (-1/-2/-3/-4)".into());
        }
        match a.dtype {
            DType::F32 => cmp = run_compress::<f32>(a, &conf)?,
            DType::F64 => cmp = run_compress::<f64>(a, &conf)?,
            DType::I32 => cmp = run_compress::<i32>(a, &conf)?,
            DType::I64 => cmp = run_compress::<i64>(a, &conf)?,
        }
    }
    if a.decompression {
        if a.print_cmp_results && a.in_path.is_none() {
            return Err("the -a option (analysis) needs the original data path, specify it with -i <path>".into());
        }
        match a.dtype {
            DType::F32 => run_decompress::<f32>(a, &mut conf, cmp)?,
            DType::F64 => run_decompress::<f64>(a, &mut conf, cmp)?,
            DType::I32 => run_decompress::<i32>(a, &mut conf, cmp)?,
            DType::I64 => run_decompress::<i64>(a, &mut conf, cmp)?,
        }
    }
    if a.print_meta {
        out!("{}", conf.description());
    }
    Ok(())
}

fn main() -> ExitCode {
    let argv: Vec<OsString> = std::env::args_os().collect();
    common::exit_code("sz3", run(&argv))
}
