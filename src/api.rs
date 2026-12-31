//! The SZ3 stream: a 16-byte header, the algorithm's payload, then the configuration.
//!
//! ```text
//! [ magic u32 | data version u32 | payload size u64 | payload | config ]
//! ```

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::algo;
use crate::bytes::{ByteWriter, Pod, Reader};
use crate::config::{
    ALGO_MAP, Config, SZ3_DATA_VER, SZ3_DATA_VER_OLDEST, SZ3_MAGIC_NUMBER, SZ3_VERSION, algo as A, enum_to_string,
    version_int, version_str,
};
use crate::encoder::{HuffmanEncoder, HuffmanEncoderV1};
use crate::error::{Error, Result, corrupt, with_room, zeros};
use crate::lossless::{Lossless, Zstd};
use crate::stats::cal_abs_error_bound;
use crate::types::{Fused, SzData, SzFloat};
use bytemuck::TransparentWrapper;

macro_rules! with_n {
    ($n:expr, $N:ident => $body:expr) => {
        match $n {
            1 => {
                const $N: usize = 1;
                $body
            }
            2 => {
                const $N: usize = 2;
                $body
            }
            3 => {
                const $N: usize = 3;
                $body
            }
            4 => {
                const $N: usize = 4;
                $body
            }
            _ => Err(too_many_dimensions()),
        }
    };
}

fn too_many_dimensions() -> Error {
    Error::InvalidArgument("Data dimension higher than 4 is not supported.".into())
}

/// Whether a dimension of 1 accompanies others. `set_dims` drops these, in SZ3 too; each would triple
/// the memory that blockwise decompression pads its grid to.
fn has_idle_dimension(dims: &[usize]) -> bool {
    dims.len() > 1 && dims.contains(&1)
}

/// The shape fields are public, so check that they agree before anything divides by or indexes
/// with them.
pub(crate) fn check_shape(conf: &Config) -> Result<()> {
    if conf.dims.is_empty() {
        return Err(Error::InvalidArgument("the configuration has no dimensions".into()));
    }
    if conf.dims.contains(&0) {
        return Err(Error::InvalidArgument("dimensions must be positive".into()));
    }
    // Not all algorithms look at the shape, but no stream can store more dimensions.
    if conf.dims.len() > 4 {
        return Err(too_many_dimensions());
    }
    if has_idle_dimension(&conf.dims) {
        return Err(Error::InvalidArgument(
            "dimensions of 1 must be left out, as set_dims does".into(),
        ));
    }
    let num = conf.dims.iter().try_fold(1usize, |n, &d| n.checked_mul(d));
    if conf.n as usize != conf.dims.len() || num != Some(conf.num) {
        return Err(Error::InvalidArgument(
            "the dimensions do not match their count or the element count; set them with set_dims".into(),
        ));
    }
    Ok(())
}

/// For the parts of the library that are used on their own, which leave extra values alone.
/// They take dimensions of 1, but have the same need of fields that agree.
pub(crate) fn check_len(conf: &Config, len: usize) -> Result<()> {
    let num = conf.dims.iter().try_fold(1usize, |n, &d| n.checked_mul(d));
    if conf.dims.is_empty() || conf.dims.contains(&0) || conf.n as usize != conf.dims.len() || num != Some(conf.num) {
        return Err(Error::InvalidArgument(
            "the dimensions do not match their count or the element count; set them with set_dims".into(),
        ));
    }
    if len < conf.num {
        return Err(Error::InvalidArgument("the data is shorter than the dimensions".into()));
    }
    Ok(())
}

fn check_data(conf: &Config, len: usize) -> Result<()> {
    check_shape(conf)?;
    if len != conf.num {
        return Err(Error::InvalidArgument("the data does not match the dimensions".into()));
    }
    Ok(())
}

fn to_bytes<F: Pod>(data: &[F]) -> Result<Vec<u8>> {
    let mut v = with_room(data.len() * F::SIZE)?;
    v.put_slice(data);
    Ok(v)
}

/// Upper bound on the compressed size (`SZ_compress_size_bound`).
///
/// A configuration without dimensions cannot be compressed; its bound is that of no data. The bound
/// of a shape too large for the address space saturates.
pub fn compress_size_bound<T: SzData>(conf: &Config) -> usize {
    if conf.openmp && check_shape(conf).is_ok() {
        size_bound_omp(conf, T::FLOAT_SIZE).saturating_add(4096)
    } else {
        Zstd::compress_bound(conf.num.saturating_mul(T::FLOAT_SIZE)).saturating_add(4096 + conf.size_est())
    }
}

/// Threads for `openmp = true`: `OMP_NUM_THREADS`, else one per core, and at most
/// `OMP_THREAD_LIMIT`. Values that are not positive numbers are ignored.
pub fn num_threads() -> usize {
    let var = |name: &str| {
        let v = std::env::var(name).ok()?;
        v.split(',').next()?.trim().parse::<usize>().ok().filter(|&n| n > 0)
    };
    var("OMP_NUM_THREADS")
        .unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1))
        .min(var("OMP_THREAD_LIMIT").unwrap_or(usize::MAX))
}

/// The dimension the chunked layout splits, the chunk count, and (outer, extent, inner) sizes.
///
/// The shape must have passed [`check_shape`].
fn omp_split(conf: &Config) -> (usize, usize, usize, usize) {
    let split = (conf.cmpr_algo == A::BIOMD && conf.n == 3) as usize;
    let ext = conf.dims[split];
    let outer = if split == 1 { conf.dims[0] } else { 1 };
    (split, outer, ext, conf.num / (outer * ext))
}

fn size_bound_omp(conf: &Config, float_size: usize) -> usize {
    let (_, _, ext, _) = omp_split(conf);
    let nt = num_threads().min(ext);
    let chunk = ext.div_ceil(nt).saturating_mul(conf.num / ext);
    Zstd::compress_bound(chunk.saturating_mul(float_size))
        .saturating_mul(nt)
        .saturating_add(nt.saturating_mul(conf.size_est() + 16).saturating_add(4))
}

/// Compresses `data` (at least `conf.num` values, slowest dimension first) into an SZ3 stream.
pub fn compress<T: SzData>(conf: &Config, data: &[T]) -> Result<Vec<u8>> {
    let mut conf = conf.clone();
    compress_with(&mut conf, data)
}

/// As [`compress`], leaving in `conf` the configuration that was stored (absolute error bound,
/// chosen algorithm and settings).
///
/// The bound is then an absolute one for this data, and the algorithm may be the lossless one: start
/// from the original configuration for other data.
pub fn compress_with<T: SzData>(conf: &mut Config, data: &[T]) -> Result<Vec<u8>> {
    let bound = compress_size_bound::<T>(conf);
    compress_with_capacity(conf, data, bound)
}

/// As [`compress_with`] into at most `capacity` bytes, which must be at least
/// [`compress_size_bound`] (`SZ_compress(conf, data, buf, capacity)`). The capacity steers the
/// fallback to lossless compression, so passing what a C++ caller passes gives the same bytes.
pub fn compress_with_capacity<T: SzData>(conf: &mut Config, data: &[T], capacity: usize) -> Result<Vec<u8>> {
    check_shape(conf)?;
    if data.len() < conf.num {
        return Err(Error::InvalidArgument(format!(
            "{} values given for {} elements",
            data.len(),
            conf.num
        )));
    }
    let data = &data[..conf.num];
    // as stored, also if the configuration comes from an older stream
    conf.sz3_data_ver = version_int(SZ3_DATA_VER);
    let bound = compress_size_bound::<T>(conf);
    if capacity < bound {
        return Err(Error::BufferTooSmall);
    }
    let cap = capacity - 16 - conf.size_est() * 2;

    let mut out = with_room(bound / 2)?;
    out.put_u32(SZ3_MAGIC_NUMBER);
    out.put_u32(version_int(SZ3_DATA_VER));
    out.put_u64(0);
    let size = compress_impl(conf, data, &mut out, cap)?;
    out[8..16].copy_from_slice(&(size as u64).to_le_bytes());
    conf.save(&mut out)?;
    Ok(out)
}

/// The bound for integers coded as floats: floor(bound) + 0.49, so rounding each decompressed value
/// lands within the bound. From 2^47 that sum can round to a half, which must stay out of reach.
fn integer_bound(bound: f64) -> f64 {
    let whole = bound.floor();
    let b = whole + 0.49;
    if b - whole == 0.5 { b.next_down() } else { b }
}

fn compress_impl<T: SzData>(conf: &mut Config, data: &[T], out: &mut Vec<u8>, cap: usize) -> Result<usize> {
    if let Some(f) = T::as_f32_slice(data) {
        return compress_float(conf, f, out, cap);
    }
    if let Some(f) = T::as_f64_slice(data) {
        return compress_float(conf, f, out, cap);
    }
    // Integers go through the float type that holds them.
    if T::FLOAT_SIZE == 4 {
        let mut v: Vec<f32> = with_room(data.len())?;
        v.extend(data.iter().map(|x| x.to_f64() as f32));
        cal_abs_error_bound(conf, &v, None)?;
        conf.abs_error_bound = integer_bound(conf.abs_error_bound);
        compress_float(conf, &v, out, cap)
    } else {
        let mut v: Vec<f64> = with_room(data.len())?;
        v.extend(data.iter().map(|x| x.to_f64()));
        if T::SIZE == 8 && v.iter().any(|x| x.abs() >= 9007199254740992.0) {
            return Err(Error::InvalidArgument(
                "8-byte integers must lie within +-2^53, where doubles hold them exactly".into(),
            ));
        }
        cal_abs_error_bound(conf, &v, None)?;
        conf.abs_error_bound = integer_bound(conf.abs_error_bound);
        compress_float(conf, &v, out, cap)
    }
}

fn compress_float<F: SzFloat>(conf: &mut Config, data: &[F], out: &mut Vec<u8>, cap: usize) -> Result<usize> {
    if conf.openmp {
        compress_omp(conf, data, out, cap, num_threads())
    } else {
        dispatch_compress(conf, data, out, cap)
    }
}

/// The smallest and largest value of a slice that is not empty, compared in the order of
/// `std::minmax_element`: NaN makes the result depend on it.
fn minmax_element<F: SzFloat>(v: &[F]) -> (F, F) {
    let (mut mn, mut mx) = (v[0], v[0]);
    let Some(&second) = v.get(1) else {
        return (mn, mx);
    };
    if second < mn {
        mn = second;
    } else {
        mx = second;
    }
    let (pairs, last) = v[2..].as_chunks::<2>();
    for &[x, y] in pairs {
        let (lo, hi) = if y < x { (y, x) } else { (x, y) };
        if lo < mn {
            mn = lo;
        }
        if !(hi < mx) {
            mx = hi;
        }
    }
    if let &[x] = last {
        if x < mn {
            mn = x;
        } else if !(x < mx) {
            mx = x;
        }
    }
    (mn, mx)
}

/// The interpolation direction for a chunk of shape `dims`, of which those of 1 are dropped and `left`
/// remain. A direction is the index of a permutation of the dimensions, in lexicographic order. If
/// there are not as many for what remains, this is that of the remaining dimensions in the same order.
fn chunk_direction(direction: u8, dims: &[usize], left: usize) -> u8 {
    let count = |n: usize| (1..=n).product::<usize>();
    let mut rest = direction as usize;
    if rest < count(left) || rest >= count(dims.len()) {
        return direction;
    }
    let mut unused: Vec<usize> = (0..dims.len()).collect();
    let mut order = Vec::with_capacity(dims.len());
    while !unused.is_empty() {
        let below = count(unused.len() - 1);
        order.push(unused.remove(rest / below));
        rest %= below;
    }
    order.retain(|&d| dims[d] > 1);
    let rank = |i: usize| order[i + 1..].iter().filter(|&&d| d < order[i]).count() * count(order.len() - 1 - i);
    (0..order.len()).map(rank).sum::<usize>() as u8
}

/// SZ3's OpenMP layout (`SZ_compress_OMP`): the data is split into `threads` chunks along the first
/// dimension (the atoms for BioMD 3-D data), compressed in parallel; written as the chunk count
/// (i32), each chunk's config, each chunk's size (u64), then the chunks. Changes `conf` as
/// [`compress_with`] does.
pub fn compress_omp<F: SzFloat>(
    conf: &mut Config,
    data: &[F],
    out: &mut Vec<u8>,
    cap: usize,
    threads: usize,
) -> Result<usize> {
    check_data(conf, data.len())?;
    let (split, outer, ext, inner) = omp_split(conf);
    // {1, 1, 3} drops to its xyz axis alone, which BioMD needs whole.
    let nt = if conf.cmpr_algo == A::BIOMD && conf.n == 1 {
        1
    } else {
        threads.max(1).min(ext)
    };
    if conf.error_bound_mode != crate::config::eb::ABS {
        // Range from per-chunk extremes, as SZ3 computes it.
        let mut lo_v = Vec::with_capacity(nt);
        let mut hi_v = Vec::with_capacity(nt);
        for i in 0..nt {
            let (mn, mx) = minmax_element(&data[i * conf.num / nt..(i + 1) * conf.num / nt]);
            lo_v.push(mn);
            hi_v.push(mx);
        }
        let mx = hi_v.iter().copied().fold(hi_v[0], |a, b| if a < b { b } else { a });
        let mn = lo_v.iter().copied().fold(lo_v[0], |a, b| if b < a { b } else { a });
        cal_abs_error_bound(conf, data, Some(mx - mn))?;
    }
    let base = conf.clone();
    let compress_chunk = |i: usize| -> Result<(Config, Vec<u8>)> {
        let lo = i * ext / nt;
        let hi = (i + 1) * ext / nt;
        let mut dims = base.dims.clone();
        dims[split] = hi - lo;
        let mut c = base.clone();
        c.set_dims(&dims)?;
        c.interp_direction = chunk_direction(base.interp_direction, &dims, c.dims.len());
        let cap = 8 + Zstd::compress_bound(c.num * F::SIZE);
        let mut gathered;
        let chunk: &[F] = if outer > 1 {
            gathered = with_room(c.num)?;
            for o in 0..outer {
                gathered.extend_from_slice(&data[(o * ext + lo) * inner..][..(hi - lo) * inner]);
            }
            &gathered
        } else {
            &data[lo * inner..hi * inner]
        };
        let mut buf = Vec::new();
        dispatch_compress(&mut c, chunk, &mut buf, cap)?;
        Ok((c, buf))
    };
    let mut chunks: Vec<Option<(Config, Vec<u8>)>> = with_room(nt)?;
    chunks.resize_with(nt, || None);
    let jobs = chunks.iter_mut().enumerate().collect();
    run_parallel(jobs, nt, |(i, slot)| {
        *slot = Some(compress_chunk(i).map_err(|e| (i, e))?);
        Ok(())
    })?;
    let chunks: Vec<_> = chunks.into_iter().flatten().collect();
    let header: usize = 4 + nt * 8 + chunks.iter().map(|(c, _)| c.size_est()).sum::<usize>();
    let total: usize = chunks.iter().map(|(_, b)| b.len()).sum();
    if header + total > cap {
        return Err(Error::InvalidArgument(
            "The buffer for compressed data is not large enough.".into(),
        ));
    }
    let start = out.len();
    out.put_i32(nt as i32);
    for (c, _) in &chunks {
        c.save(out)?;
    }
    for (_, b) in &chunks {
        out.put_u64(b.len() as u64);
    }
    out.try_reserve(total).map_err(|_| Error::OutOfMemory(total))?;
    for (_, b) in &chunks {
        out.extend_from_slice(b);
    }
    Ok(out.len() - start)
}

/// `SZ_compress_dispatcher`: picks the algorithm, falls back to lossless when the bound is not
/// positive and finite, the output does not fit, or lossless compresses better. Changes `conf` as
/// [`compress_with`] does.
pub fn dispatch_compress<F: SzFloat>(conf: &mut Config, data: &[F], out: &mut Vec<u8>, cap: usize) -> Result<usize> {
    check_data(conf, data.len())?;
    conf.sz3_data_ver = version_int(SZ3_DATA_VER);
    if conf.cmpr_algo == A::BIOMDXTC {
        return Err(Error::InvalidArgument(
            "ALGO_BIOMDXTC was removed in 3.4.0; use ALGO_BIOMD".into(),
        ));
    }
    cal_abs_error_bound(conf, data, None)?;
    if !(conf.abs_error_bound > 0.0) || !conf.abs_error_bound.is_finite() {
        conf.cmpr_algo = A::LOSSLESS;
    }
    let start = out.len();
    let mut lossy: Option<usize> = None;
    if conf.cmpr_algo != A::LOSSLESS {
        let n = conf.n as usize;
        // Decompositions overwrite their input; BioMD only reads it.
        let mut copy = Vec::new();
        if conf.cmpr_algo != A::BIOMD {
            copy = with_room(data.len())?;
            copy.extend_from_slice(data);
        }
        let r = match conf.cmpr_algo {
            // BioMD only reads its input and makes no lossless-ratio check.
            A::BIOMD => match algo::compress_biomd::<F>(conf, data, out, cap) {
                Err(Error::BufferTooSmall) => {
                    out.truncate(start);
                    conf.cmpr_algo = A::LOSSLESS;
                    return Zstd::default().compress(&to_bytes(data)?, out, cap);
                }
                r => return r,
            },
            A::LORENZO_REG => with_n!(n, N => algo::compress_lorenzo_reg::<F, N>(conf, &mut copy, out, cap)),
            A::INTERP => with_n!(n, N => algo::compress_interp::<F, N>(conf, &mut copy, out, cap)),
            A::INTERP_LORENZO => with_n!(n, N => algo::compress_interp_lorenzo::<F, N>(conf, &mut copy, out, cap)),
            A::NOPRED => algo::compress_nopred::<F>(conf, &mut copy, out, cap),
            _ => Err(Error::InvalidArgument("Unknown compression algorithm".into())),
        };
        match r {
            Ok(s) => lossy = Some(s),
            Err(Error::BufferTooSmall) => out.truncate(start),
            Err(e) => return Err(e),
        }
    }
    let Some(size) = lossy else {
        conf.cmpr_algo = A::LOSSLESS;
        return Zstd::default().compress(&to_bytes(data)?, out, cap);
    };
    // A lossy ratio under 3: keep lossless if it is smaller.
    if (conf.num * F::SIZE) as f64 / size as f64 / 1.0 < 3.0 {
        let mut z = Vec::new();
        if let Ok(zs) = Zstd::default().compress(&to_bytes(data)?, &mut z, size)
            && zs < size
        {
            conf.cmpr_algo = A::LOSSLESS;
            out.truncate(start);
            out.extend_from_slice(&z);
            return Ok(zs);
        }
    }
    Ok(size)
}

/// Reads the header and the configuration of a stream; returns them with the payload.
///
/// Settings the stream does not store keep their value in `conf`.
fn read_stream(mut conf: Config, cmp: &[u8]) -> Result<(Config, &[u8])> {
    let mut r = Reader::new(cmp);
    if cmp.len() < 16 {
        return corrupt("compressed data is smaller than the header");
    }
    conf.sz3_magic_number = r.u32()?;
    if conf.sz3_magic_number != SZ3_MAGIC_NUMBER {
        return Err(Error::InvalidArgument(
            "magic number mismatch, the input data is not compressed by SZ3".into(),
        ));
    }
    conf.sz3_data_ver = r.u32()?;
    if conf.sz3_data_ver < version_int(SZ3_DATA_VER_OLDEST) || conf.sz3_data_ver > version_int(SZ3_DATA_VER) {
        let ver = version_str(conf.sz3_data_ver);
        let advice = if conf.sz3_data_ver > version_int(SZ3_DATA_VER) {
            "Upgrade SZ3 to decompress it.".to_string()
        } else {
            format!("Use SZ3 v{ver} to decompress it.")
        };
        return Err(Error::Unsupported(format!(
            "SZ3 {SZ3_VERSION} reads data versions {SZ3_DATA_VER_OLDEST} to {SZ3_DATA_VER}, but this data is version {ver}. {advice}"
        )));
    }
    let size = r.u64()?;
    if size > (cmp.len() - 16) as u64 {
        return corrupt("compressed payload size exceeds the buffer");
    }
    let payload = r.take(size as usize)?;
    load_config(&mut conf, &mut r)?;
    Ok((conf, payload))
}

/// [`Config::load`] for data to decompress, which has at least one dimension.
fn load_config(conf: &mut Config, r: &mut Reader) -> Result<()> {
    conf.load(r)?;
    if conf.dims.is_empty() {
        return corrupt("the stream has no dimensions");
    }
    if has_idle_dimension(&conf.dims) {
        return corrupt("the stream stores a dimension of 1, which SZ3 leaves out");
    }
    Ok(())
}

/// Decompresses an SZ3 stream; returns its configuration and the values.
///
/// `T` must be the type that was compressed. SZ3's streams do not store it (`data_type` is only set in
/// the chunks of the HDF5 filter), so another type gives wrong values or an error.
pub fn decompress<T: SzData>(cmp: &[u8]) -> Result<(Config, Vec<T>)> {
    let mut conf = Config::default();
    let out = decompress_with(&mut conf, cmp)?;
    Ok((conf, out))
}

/// As [`decompress`], loading the stream's configuration over `conf`, which keeps the settings the
/// stream does not store. An error leaves `conf` as it was. `T` must be the type that was compressed.
pub fn decompress_with<T: SzData>(conf: &mut Config, cmp: &[u8]) -> Result<Vec<T>> {
    let (mut c, payload) = read_stream(conf.clone(), cmp)?;
    let out = decompress_payload::<T>(&mut c, payload)?;
    *conf = c;
    Ok(out)
}

/// The configuration stored in a stream, without decompressing it.
pub fn stream_config(cmp: &[u8]) -> Result<Config> {
    Ok(read_stream(Config::default(), cmp)?.0)
}

fn decompress_payload<T: SzData>(conf: &mut Config, payload: &[u8]) -> Result<Vec<T>> {
    if T::IS_FLOAT {
        return if T::FLOAT_SIZE == 4 {
            let mut v = zeros::<f32>(conf.num)?;
            if fused(conf) {
                decompress_impl(conf, payload, Fused::<f32>::wrap_slice_mut(&mut v))?;
            } else {
                decompress_impl(conf, payload, &mut v)?;
            }
            Ok(T::from_f32_vec(v).unwrap())
        } else {
            let mut v = zeros::<f64>(conf.num)?;
            if fused(conf) {
                decompress_impl(conf, payload, Fused::<f64>::wrap_slice_mut(&mut v))?;
            } else {
                decompress_impl(conf, payload, &mut v)?;
            }
            Ok(T::from_f64_vec(v).unwrap())
        };
    }
    // Before 3.4.0 integers were coded as such. Read as today's, most give wrong values, not errors.
    if conf.sz3_data_ver < version_int("3.4.0") {
        if conf.cmpr_algo == A::LOSSLESS && !conf.openmp {
            return lossless_values(conf, payload);
        }
        let ver = version_str(conf.sz3_data_ver);
        return Err(Error::Unsupported(format!(
            "integers in data version {ver} can only be decompressed with SZ3 v{ver}"
        )));
    }
    // The floats are read straight from the bytes: a second array of them would double the memory.
    if conf.cmpr_algo == A::LOSSLESS && !conf.openmp {
        check_data(conf, conf.num)?;
        let bytes = lossless_bytes(payload, conf.num.checked_mul(T::FLOAT_SIZE))?;
        let mut out = with_room(conf.num)?;
        if T::FLOAT_SIZE == 4 {
            out.extend(
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| T::from_f64_rounded(f32::read_le(c) as f64)),
            );
        } else {
            out.extend(
                bytes
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|c| T::from_f64_rounded(f64::read_le(c))),
            );
        }
        return Ok(out);
    }
    if T::FLOAT_SIZE == 4 {
        let mut v = zeros::<f32>(conf.num)?;
        decompress_impl(conf, payload, &mut v)?;
        let mut out = with_room(v.len())?;
        out.extend(v.into_iter().map(|x| T::from_f64_rounded(x as f64)));
        Ok(out)
    } else {
        let mut v = zeros::<f64>(conf.num)?;
        decompress_impl(conf, payload, &mut v)?;
        let mut out = with_room(v.len())?;
        out.extend(v.into_iter().map(T::from_f64_rounded));
        Ok(out)
    }
}

/// Whether to decompress as a program that fuses multiply-adds; see [`Config::fused`].
fn fused(conf: &Config) -> bool {
    conf.sz3_data_ver < version_int("3.4.0") && (conf.fused || std::env::var_os("SZ3_FUSED").is_some_and(|v| v == "1"))
}

fn decompress_impl<F: SzFloat>(conf: &Config, payload: &[u8], out: &mut [F]) -> Result<()> {
    if conf.openmp {
        decompress_omp(conf, payload, out)
    } else {
        dispatch_decompress(conf, payload, out)
    }
}

/// `SZ_decompress_dispatcher`. [`Config::fused`] does not apply: pass values of [`Fused`] for that.
pub fn dispatch_decompress<F: SzFloat>(conf: &Config, cmp: &[u8], out: &mut [F]) -> Result<()> {
    check_data(conf, out.len())?;
    let n = conf.n as usize;
    // Data version 3.3.2: its Huffman streams are HuffmanEncoderV1's.
    if conf.sz3_data_ver < version_int("3.4.0") {
        return match conf.cmpr_algo {
            A::LORENZO_REG => {
                with_n!(n, N => algo::decompress_lorenzo_reg::<F, N, HuffmanEncoderV1>(conf, cmp, out))
            }
            A::INTERP => with_n!(n, N => algo::decompress_interp::<F, N, HuffmanEncoderV1>(conf, cmp, out)),
            A::LOSSLESS => decompress_lossless(conf, cmp, out),
            a => Err(Error::InvalidArgument(format!(
                "{} data of version {} is not supported; use SZ3 v{} to decompress it",
                enum_to_string(a, ALGO_MAP),
                version_str(conf.sz3_data_ver),
                version_str(conf.sz3_data_ver)
            ))),
        };
    }
    let n = conf.n as usize;
    match conf.cmpr_algo {
        A::LOSSLESS => decompress_lossless(conf, cmp, out),
        A::LORENZO_REG => with_n!(n, N => algo::decompress_lorenzo_reg::<F, N, HuffmanEncoder>(conf, cmp, out)),
        A::INTERP => with_n!(n, N => algo::decompress_interp::<F, N, HuffmanEncoder>(conf, cmp, out)),
        A::NOPRED => algo::decompress_nopred::<F>(conf, cmp, out),
        A::BIOMD => algo::decompress_biomd::<F>(conf, cmp, out),
        _ => Err(Error::InvalidArgument("Unknown compression algorithm".into())),
    }
}

fn decompress_lossless<F: SzFloat>(conf: &Config, cmp: &[u8], out: &mut [F]) -> Result<()> {
    let bytes = lossless_bytes(cmp, conf.num.checked_mul(F::SIZE))?;
    for (o, c) in out.iter_mut().zip(bytes.chunks_exact(F::SIZE)) {
        *o = F::read_le(c);
    }
    Ok(())
}

/// Values of any type stored losslessly.
fn lossless_values<T: SzData>(conf: &Config, cmp: &[u8]) -> Result<Vec<T>> {
    let bytes = lossless_bytes(cmp, conf.num.checked_mul(T::SIZE))?;
    let mut out = with_room(conf.num)?;
    out.extend(bytes.chunks_exact(T::SIZE).map(T::read_le));
    Ok(out)
}

fn lossless_bytes(cmp: &[u8], size: Option<usize>) -> Result<Vec<u8>> {
    let size = size.ok_or(Error::OutOfMemory(usize::MAX))?;
    let bytes = Zstd::default().decompress(cmp, size)?;
    if bytes.len() != size {
        return corrupt("Decompressed data size does not match the original data size");
    }
    Ok(bytes)
}

/// Reads the chunked layout SZ3 writes with OpenMP: a chunk count, each chunk's config, each
/// chunk's size, then the chunks, split along the first dimension (the atoms for BioMD 3-D data).
fn decompress_omp<F: SzFloat>(conf: &Config, cmp: &[u8], out: &mut [F]) -> Result<()> {
    let mut r = Reader::new(cmp);
    let nthreads = r.i32()?;
    if nthreads <= 0 || nthreads as usize > cmp.len() {
        return corrupt("OMP: invalid thread count");
    }
    let nt = nthreads as usize;
    let split = (conf.cmpr_algo == A::BIOMD && conf.n == 3) as usize;
    let ext = conf.dims[split];
    let outer = if split == 1 { conf.dims[0] } else { 1 };
    let inner = conf.num / (outer * ext);
    if nt > ext || nt > cmp.len() / 8 {
        return corrupt("OMP: more chunks than the data can have");
    }
    let mut confs = with_room(nt)?;
    for _ in 0..nt {
        let mut c = Config::default();
        load_config(&mut c, &mut r)?;
        c.sz3_data_ver = conf.sz3_data_ver;
        confs.push(c);
    }
    let sizes: Vec<u64> = r.vec(nt as u64)?;
    // Without an outer dimension the chunks lie one after the other in the output.
    let mut gathered = Vec::new();
    let mut rest = if outer > 1 {
        gathered = zeros::<F>(conf.num)?;
        &mut gathered[..]
    } else {
        &mut out[..conf.num]
    };
    let bounds = |t: usize| (t * ext / nt, (t + 1) * ext / nt);
    let mut jobs = with_room(nt)?;
    for (t, c) in confs.iter().enumerate() {
        let (lo, hi) = bounds(t);
        // The shape too: before 3.4.0 was released, BioMD data was split along the frames.
        let mut dims = conf.dims.clone();
        dims[split] = hi - lo;
        let mut share = Config::default();
        share.set_dims(&dims)?;
        if c.num != share.num || c.dims != share.dims {
            return Err(Error::Corrupt(
                "a chunk of the OpenMP stream does not match its share of the data".into(),
            ));
        }
        let chunk = r.take(usize::try_from(sizes[t]).or_else(|_| corrupt("chunk size overflows"))?)?;
        let (dst, tail) = rest.split_at_mut(c.num);
        rest = tail;
        jobs.push((t, c, chunk, dst));
    }
    run_parallel(jobs, num_threads(), |(t, c, chunk, dst)| {
        dispatch_decompress(c, chunk, dst).map_err(|e| (t, e))
    })?;
    if outer > 1 {
        let mut src = &gathered[..];
        for t in 0..nt {
            let (lo, hi) = bounds(t);
            let run = (hi - lo) * inner;
            for o in 0..outer {
                let (row, tail) = src.split_at(run);
                out[(o * ext + lo) * inner..][..run].copy_from_slice(row);
                src = tail;
            }
        }
    }
    Ok(())
}

/// Runs the jobs in order on up to `threads` threads, this one included, and no more than there are cores.
/// After an error no more are started; the error of the first job that failed is returned.
fn run_parallel<J: Send>(
    jobs: Vec<J>,
    threads: usize,
    run: impl Fn(J) -> std::result::Result<(), (usize, Error)> + Sync,
) -> Result<()> {
    let cores = std::thread::available_parallelism().map_or(threads, |n| n.get());
    let extra = threads.min(cores).min(jobs.len()).saturating_sub(1);
    let queue = Mutex::new(jobs.into_iter());
    let next = || queue.lock().unwrap_or_else(|e| e.into_inner()).next();
    let failed = AtomicBool::new(false);
    let work = || {
        while !failed.load(Ordering::Relaxed)
            && let Some(job) = next()
        {
            if let Err(e) = run(job) {
                failed.store(true, Ordering::Relaxed);
                return Some(e);
            }
        }
        None
    };
    let first = std::thread::scope(|s| {
        // Where the system refuses a thread, the others do its work.
        let others: Vec<_> = (0..extra)
            .map_while(|_| std::thread::Builder::new().spawn_scoped(s, work).ok())
            .collect();
        let mine = work();
        others
            .into_iter()
            .map(|h| h.join().unwrap_or_else(|p| std::panic::resume_unwind(p)))
            .chain([mine])
            .flatten()
            .min_by_key(|e| e.0)
    });
    first.map_or(Ok(()), |(_, e)| Err(e))
}
