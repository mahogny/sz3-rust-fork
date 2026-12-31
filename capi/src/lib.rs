#![allow(non_snake_case)]
//! SZ3's C API (`sz3c.h`) over sz3-rust: the same symbols and semantics, so C, Fortran and other
//! callers of `libSZ3c` can switch libraries by linking again.
//!
//! Errors return NULL with a message on stderr. Buffers are `malloc`ed; free them with
//! `free_buf()` (or `free()`).

use std::ffi::{c_int, c_void};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};

use sz3::config::eb;
use sz3::{Config, SzData};

const SZ_FLOAT: c_int = 0;
const SZ_DOUBLE: c_int = 1;
// SZ2's error-bound modes, as sz3c.h numbers them
const ABS: c_int = 0;
const REL: c_int = 1;
const ABS_AND_REL: c_int = 2;
const ABS_OR_REL: c_int = 3;

/// Copies `v` into a `malloc`ed buffer.
fn to_malloc(v: &[u8]) -> Result<*mut u8, String> {
    // SAFETY: a fresh allocation of v.len() bytes (at least 1), filled before it is returned.
    unsafe {
        let p = libc::malloc(v.len().max(1)) as *mut u8;
        if p.is_null() {
            return Err("out of memory".into());
        }
        std::ptr::copy_nonoverlapping(v.as_ptr(), p, v.len());
        Ok(p)
    }
}

/// Prints an error, ignoring a stderr that cannot be written: `eprintln!` would panic, which must
/// not cross into C.
fn report(msg: &str) {
    let _ = writeln!(std::io::stderr(), "SZ3: {msg}");
}

fn guard<R>(null: R, f: impl FnOnce() -> Result<R, String>) -> R {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            report(&e);
            null
        }
        Err(_) => {
            report("internal error");
            null
        }
    }
}

fn compress_typed<T: SzData>(conf: &Config, data: *const c_void, out_size: *mut usize) -> Result<*mut u8, String> {
    if data.is_null() || out_size.is_null() {
        return Err("null argument".into());
    }
    if conf.num.checked_mul(T::SIZE).is_none_or(|n| n > isize::MAX as usize) {
        return Err("the dimensions exceed the address space".into());
    }
    let data = data as *const T;
    let copy;
    let values = if data.is_aligned() {
        // SAFETY: the caller passes conf.num values of T, as sz3c.h requires; aligned and within
        // isize::MAX bytes as checked above.
        unsafe { std::slice::from_raw_parts(data, conf.num) }
    } else {
        let mut v = Vec::new();
        v.try_reserve_exact(conf.num).map_err(|_| "out of memory")?;
        // SAFETY: as above, but for alignment, which read_unaligned does not need.
        v.extend((0..conf.num).map(|i| unsafe { data.add(i).read_unaligned() }));
        copy = v;
        &copy[..]
    };
    let bytes = sz3::compress(conf, values).map_err(|e| e.to_string())?;
    // SAFETY: checked non-null above.
    unsafe { *out_size = bytes.len() };
    to_malloc(&bytes)
}

/// Compresses `data` of `dataType` with dimensions `r5..r1` (r1 fastest; trailing zeros unused).
///
/// # Safety
/// `data` must hold the values the dimensions give; `outSize` must be writable.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn SZ_compress_args(
    data_type: c_int,
    data: *mut c_void,
    out_size: *mut usize,
    err_bound_mode: c_int,
    abs_err_bound: f64,
    rel_bound_ratio: f64,
    _pwr_bound_ratio: f64,
    r5: usize,
    r4: usize,
    r3: usize,
    r2: usize,
    r1: usize,
) -> *mut u8 {
    guard(std::ptr::null_mut(), || {
        let dims: Vec<usize> = if r2 == 0 {
            vec![r1]
        } else if r3 == 0 {
            vec![r2, r1]
        } else if r4 == 0 {
            vec![r3, r2, r1]
        } else if r5 == 0 {
            vec![r4, r3, r2, r1]
        } else {
            let r = r5.checked_mul(r4).ok_or("the element count overflows")?;
            vec![r, r3, r2, r1]
        };
        let mut conf = Config::new(&dims).map_err(|e| e.to_string())?;
        conf.abs_error_bound = abs_err_bound;
        conf.rel_error_bound = rel_bound_ratio;
        conf.error_bound_mode = match err_bound_mode {
            ABS => eb::ABS,
            REL => eb::REL,
            ABS_AND_REL => eb::ABS_AND_REL,
            ABS_OR_REL => eb::ABS_OR_REL,
            m => return Err(format!("errBoundMode {m} not supported")),
        };
        match data_type {
            SZ_FLOAT => compress_typed::<f32>(&conf, data, out_size),
            SZ_DOUBLE => compress_typed::<f64>(&conf, data, out_size),
            t => Err(format!("dataType {t} not supported")),
        }
    })
}

fn decompress_typed<T: SzData>(bytes: &[u8], n: usize) -> Result<*mut c_void, String> {
    // before decompressing, which may take much more memory than the caller expects
    let stored = sz3::api::stream_config(bytes).map_err(|e| e.to_string())?.num;
    if stored != n {
        return Err(format!(
            "the data holds {stored} values, not the {n} the dimensions give"
        ));
    }
    let (_, out) = sz3::decompress::<T>(bytes).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    raw.try_reserve_exact(n * T::SIZE).map_err(|_| "out of memory")?;
    for v in out {
        v.write_le(&mut raw);
    }
    to_malloc(&raw).map(|p| p as *mut c_void)
}

/// Decompresses `byteLength` bytes; the dimensions must match the stream's.
///
/// # Safety
/// `bytes` must point to `byteLength` readable bytes.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn SZ_decompress(
    data_type: c_int,
    bytes: *mut u8,
    byte_length: usize,
    r5: usize,
    r4: usize,
    r3: usize,
    r2: usize,
    r1: usize,
) -> *mut c_void {
    guard(std::ptr::null_mut(), || {
        // r1 always counts; the others up to the first zero.
        let n = [r2, r3, r4, r5]
            .iter()
            .take_while(|&&r| r != 0)
            .try_fold(r1, |n, &r| n.checked_mul(r))
            .ok_or("the element count overflows")?;
        if bytes.is_null() {
            return Err("null argument".into());
        }
        if byte_length > isize::MAX as usize {
            return Err("byteLength is larger than memory".into());
        }
        // SAFETY: the caller passes byteLength readable bytes, which a slice can hold as checked above.
        let b = unsafe { std::slice::from_raw_parts(bytes, byte_length) };
        match data_type {
            SZ_FLOAT => decompress_typed::<f32>(b, n),
            SZ_DOUBLE => decompress_typed::<f64>(b, n),
            t => Err(format!("dataType {t} not supported")),
        }
    })
}

/// Frees a buffer returned by this library.
///
/// # Safety
/// `p` must come from `SZ_compress_args` or `SZ_decompress`, or be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn free_buf(p: *mut c_void) {
    // SAFETY: p was malloc'ed by this library, or is NULL.
    unsafe { libc::free(p) }
}
