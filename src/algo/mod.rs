//! Assembles the modules into SZ3's algorithms (SZAlgo*.hpp).

pub mod sample;

use crate::api::check_len;
use crate::compressor::GenericCompressor;
use crate::config::{Config, SZ3_DATA_VER, algo, interp, version_int};
use crate::decomposition::{
    BIOMD_NUM_STREAMS, BioMdDecomposition, BlockwiseDecomposition, Decomposition, InterpolationDecomposition,
    NoPredictionDecomposition,
};
use crate::encoder::{Encoder, HuffmanEncoder, SegmentedEncoder};
use crate::error::{Error, Result, corrupt};
use crate::lossless::{Bypass, Lossless, Zstd};
use crate::predictor::{ComposedPredictor, LorenzoPredictor, Predictor, RegressionPredictor};
use crate::quantizer::LinearQuantizer;
use crate::stats::{cal_abs_error_bound, factorial};
use crate::types::SzFloat;

/// For the functions called on their own; the API has checked more.
fn prepare(conf: &mut Config, len: usize) -> Result<()> {
    check_len(conf, len)?;
    conf.sz3_data_ver = version_int(SZ3_DATA_VER);
    Ok(())
}

fn prepare_dims<const N: usize>(conf: &mut Config, len: usize) -> Result<()> {
    if conf.dims.len() != N {
        return Err(Error::InvalidArgument(format!(
            "{} dimensions in the configuration, not {N}",
            conf.dims.len()
        )));
    }
    prepare(conf, len)
}

type Q<T> = LinearQuantizer<T>;

fn quantizer<T: SzFloat>(conf: &Config) -> Q<T> {
    LinearQuantizer::new(conf.abs_error_bound, conf.quantbin_cnt / 2)
}

// ---------------------------------------------------------------- no prediction

/// Appends the stream to `out`. `data` becomes what decompression gives, and `conf` changes as in
/// [`crate::compress_with`].
pub fn compress_nopred<T: SzFloat>(conf: &mut Config, data: &mut [T], out: &mut Vec<u8>, cap: usize) -> Result<usize> {
    prepare(conf, data.len())?;
    cal_abs_error_bound(conf, data, None)?;
    let mut c = GenericCompressor::new(
        NoPredictionDecomposition::new(quantizer::<T>(conf)),
        HuffmanEncoder::new(),
        Zstd::default(),
    );
    c.compress(conf, data, out, cap)
}

pub fn decompress_nopred<T: SzFloat>(conf: &Config, cmp: &[u8], out: &mut [T]) -> Result<()> {
    let mut c = GenericCompressor::new(
        NoPredictionDecomposition::new(quantizer::<T>(conf)),
        HuffmanEncoder::new(),
        Zstd::default(),
    );
    c.decompress(conf, cmp, out)
}

// ---------------------------------------------------------------- Lorenzo + regression

/// The blockwise decomposition for `ALGO_LORENZO_REG`: one predictor, or a composed one choosing
/// per block among the enabled predictors. Streams of SZ3 3.3.2 with regression alone were padded
/// otherwise; [`decompress_lorenzo_reg`] reads them.
pub fn lorenzo_regression<T: SzFloat, const N: usize, E: Encoder + Default + 'static>(
    conf: &Config,
    q: Q<T>,
) -> Result<Box<dyn Decomposition<T>>> {
    lorenzo_regression_of::<T, N, E>(conf, q, false)
}

fn lorenzo_regression_of<T: SzFloat, const N: usize, E: Encoder + Default + 'static>(
    conf: &Config,
    q: Q<T>,
    of_3_3_2: bool,
) -> Result<Box<dyn Decomposition<T>>> {
    let eb = conf.abs_error_bound;
    let mut preds: Vec<Box<dyn Predictor<T, N>>> = Vec::new();
    if conf.lorenzo {
        preds.push(Box::new(LorenzoPredictor::<T, N, 1>::new(eb)));
    }
    if conf.lorenzo2 {
        preds.push(Box::new(LorenzoPredictor::<T, N, 2>::new(eb)));
    }
    if conf.regression {
        if conf.block_size <= 0 {
            return Err(Error::InvalidArgument("block size must be positive".into()));
        }
        preds.push(Box::new(RegressionPredictor::<T, N, E>::new(
            conf.block_size as usize,
            eb,
        )));
    }
    Ok(match preds.len() {
        0 => {
            return Err(Error::InvalidArgument(
                "All lorenzo and regression methods are disabled.".into(),
            ));
        }
        1 => {
            // A lone predictor is used directly (statically dispatched in SZ3), not composed.
            let p = preds.pop().unwrap();
            let d = BlockwiseDecomposition::<T, N, _, _>::new(conf, BoxedPredictor(p), q);
            Box::new(if of_3_3_2 { d.of_3_3_2() } else { d })
        }
        _ => {
            let p = ComposedPredictor::<T, N, E>::new(preds);
            let d = BlockwiseDecomposition::<T, N, _, _>::new(conf, p, q);
            Box::new(if of_3_3_2 { d.of_3_3_2() } else { d })
        }
    })
}

/// A boxed predictor used as a predictor.
pub struct BoxedPredictor<T: SzFloat, const N: usize>(pub Box<dyn Predictor<T, N>>);

impl<T: SzFloat, const N: usize> Predictor<T, N> for BoxedPredictor<T, N> {
    fn precompress(&mut self, b: &crate::blockwise::Block<N>, d: &[T]) -> bool {
        self.0.precompress(b, d)
    }
    fn precompress_block_commit(&mut self) {
        self.0.precompress_block_commit()
    }
    fn precompress_block_decline(&mut self) {
        self.0.precompress_block_decline()
    }
    fn predecompress(&mut self, b: &crate::blockwise::Block<N>) -> Result<bool> {
        self.0.predecompress(b)
    }
    #[inline(always)]
    fn predict(&self, d: &[T], p: usize, i: &[usize; N], s: &[usize; N]) -> T {
        self.0.predict(d, p, i, s)
    }
    fn estimate_error(&self, d: &[T], p: usize, i: &[usize; N], s: &[usize; N]) -> T {
        self.0.estimate_error(d, p, i, s)
    }
    fn save(&mut self, out: &mut Vec<u8>) -> Result<()> {
        self.0.save(out)
    }
    fn load(&mut self, r: &mut crate::bytes::Reader, blocks: crate::blockwise::BlockCount) -> Result<()> {
        self.0.load(r, blocks)
    }
    fn padding(&self) -> usize {
        self.0.padding()
    }
    fn size_est(&self) -> usize {
        self.0.size_est()
    }
    fn kernel(&self) -> crate::predictor::Kernel<T> {
        self.0.kernel()
    }
}

/// Appends the stream to `out`. `data` becomes what decompression gives, and `conf` changes as in
/// [`crate::compress_with`].
pub fn compress_lorenzo_reg<T: SzFloat, const N: usize>(
    conf: &mut Config,
    data: &mut [T],
    out: &mut Vec<u8>,
    cap: usize,
) -> Result<usize> {
    prepare_dims::<N>(conf, data.len())?;
    cal_abs_error_bound(conf, data, None)?;
    let d = lorenzo_regression::<T, N, HuffmanEncoder>(conf, quantizer(conf))?;
    GenericCompressor::new(d, HuffmanEncoder::new(), Zstd::default()).compress(conf, data, out, cap)
}

/// `E` is the Huffman coder of the stream's data version, which `conf` holds.
pub fn decompress_lorenzo_reg<T: SzFloat, const N: usize, E: Encoder + Default + 'static>(
    conf: &Config,
    cmp: &[u8],
    out: &mut [T],
) -> Result<()> {
    let old = conf.sz3_data_ver < version_int("3.4.0");
    let d = lorenzo_regression_of::<T, N, E>(conf, LinearQuantizer::default(), old)?;
    GenericCompressor::new(d, E::default(), Zstd::default()).decompress(conf, cmp, out)
}

// ---------------------------------------------------------------- molecular dynamics

fn biomd_compressor<T: SzFloat>(
    conf: &Config,
) -> Result<GenericCompressor<T, BioMdDecomposition<T>, SegmentedEncoder<HuffmanEncoder>, Bypass>> {
    Ok(GenericCompressor::new(
        BioMdDecomposition::new(conf)?,
        SegmentedEncoder::new(BIOMD_NUM_STREAMS as u32),
        Bypass,
    ))
}

/// `ALGO_BIOMD` for `(atoms, 3)` or `(frames, atoms, 3)` coordinates; data it cannot code (NaN or
/// Inf before trailing fill frames, coordinates beyond its lattice) is stored losslessly.
pub fn compress_biomd<T: SzFloat>(conf: &mut Config, data: &[T], out: &mut Vec<u8>, cap: usize) -> Result<usize> {
    prepare(conf, data.len())?;
    cal_abs_error_bound(conf, data, None)?;
    let n = conf.dims.len();
    if n > 3 || conf.dims[n - 1] != 3 {
        return Err(Error::InvalidArgument(
            "ALGO_BIOMD: data must be of shape (atoms, 3) or (frames, atoms, 3)".into(),
        ));
    }
    if conf.num > i32::MAX as usize {
        return Err(Error::InvalidArgument(
            "ALGO_BIOMD: more values than an int counts; compress fewer frames at a time".into(),
        ));
    }
    let mut c = biomd_compressor::<T>(conf)?;
    let bins = c.decomposition.compress_ref(&data[..conf.num]);
    match bins
        .and_then(|b| c.encode_bins(b))
        .and_then(|buf| c.lossless.compress(&buf, out, cap))
    {
        Err(Error::Fallback(_)) => {
            conf.cmpr_algo = algo::LOSSLESS;
            let mut raw = Vec::new();
            crate::bytes::ByteWriter::put_slice(&mut raw, &data[..conf.num]);
            Zstd::default().compress(&raw, out, cap)
        }
        r => r,
    }
}

pub fn decompress_biomd<T: SzFloat>(conf: &Config, cmp: &[u8], out: &mut [T]) -> Result<()> {
    if conf.num > i32::MAX as usize {
        // as compress_biomd never writes
        return corrupt("BioMD: more values than an int counts");
    }
    biomd_compressor::<T>(conf)?.decompress(conf, cmp, out)
}

// ---------------------------------------------------------------- interpolation

const ANCHOR_STRIDES: [i32; 4] = [4096, 128, 32, 16];

/// Appends the stream to `out`. `data` becomes what decompression gives, and `conf` changes as in
/// [`crate::compress_with`].
pub fn compress_interp<T: SzFloat, const N: usize>(
    conf: &mut Config,
    data: &mut [T],
    out: &mut Vec<u8>,
    cap: usize,
) -> Result<usize> {
    prepare_dims::<N>(conf, data.len())?;
    cal_abs_error_bound(conf, data, None)?;
    if conf.interp_anchor_stride < 0 {
        conf.interp_anchor_stride = ANCHOR_STRIDES[N - 1];
    }
    let d = InterpolationDecomposition::<T, N, _>::new(quantizer::<T>(conf));
    GenericCompressor::new(d, HuffmanEncoder::new(), Zstd::default()).compress(conf, data, out, cap)
}

pub fn decompress_interp<T: SzFloat, const N: usize, E: Encoder + Default>(
    conf: &Config,
    cmp: &[u8],
    out: &mut [T],
) -> Result<()> {
    let d = InterpolationDecomposition::<T, N, _>::new(quantizer::<T>(conf));
    GenericCompressor::new(d, E::default(), Zstd::default()).decompress(conf, cmp, out)
}

/// Compression ratio of a decomposition over the sampled blocks, one decomposition reused for all
/// blocks as SZ3 does (its unpredictable values accumulate).
fn sampled_ratio<T: SzFloat, D: Decomposition<T>>(
    d: &mut D,
    blocks: &[Vec<T>],
    conf: &Config,
    state_num: Option<i32>,
    cap: usize,
) -> Result<f64> {
    let mut bins = Vec::new();
    for b in blocks {
        let mut cur = b.clone();
        bins.extend(d.compress(conf, &mut cur)?);
    }
    let mut enc = HuffmanEncoder::new();
    enc.preprocess_encode(&bins, state_num.unwrap_or(d.out_range().1))?;
    let mut buf = Vec::new();
    d.save(&mut buf)?;
    enc.save(&mut buf);
    crate::bytes::ByteWriter::put_u64(&mut buf, bins.len() as u64);
    enc.encode(&bins, &mut buf)?;
    let mut out = Vec::new();
    let n = Zstd::default().compress(&buf, &mut out, cap)?;
    Ok((conf.num * blocks.len() * T::SIZE) as f64 / n as f64)
}

fn interp_test<T: SzFloat, const N: usize>(blocks: &[Vec<T>], conf: &Config, cap: usize) -> Result<f64> {
    let mut d = InterpolationDecomposition::<T, N, _>::new(quantizer::<T>(conf));
    sampled_ratio(&mut d, blocks, conf, None, cap)
}

fn lorenzo_test<T: SzFloat, const N: usize>(blocks: &[Vec<T>], conf: &Config, cap: usize) -> Result<f64> {
    let preds: Vec<Box<dyn Predictor<T, N>>> = vec![
        Box::new(LorenzoPredictor::<T, N, 1>::new(conf.abs_error_bound)),
        Box::new(LorenzoPredictor::<T, N, 2>::new(conf.abs_error_bound)),
    ];
    let mut d = BlockwiseDecomposition::<T, N, _, _>::new(
        conf,
        ComposedPredictor::<T, N, HuffmanEncoder>::new(preds),
        quantizer::<T>(conf),
    );
    sampled_ratio(&mut d, blocks, conf, Some(conf.quantbin_cnt), cap)
}

/// `ALGO_INTERP_LORENZO`: tunes interpolation (kernel, direction, level error bounds) on sampled
/// blocks, and for 1-D data tries Lorenzo, then compresses with the winner.
///
/// Appends the stream to `out`. `data` becomes what decompression gives, and `conf` changes as in
/// [`crate::compress_with`].
pub fn compress_interp_lorenzo<T: SzFloat, const N: usize>(
    conf: &mut Config,
    data: &mut [T],
    out: &mut Vec<u8>,
    cap: usize,
) -> Result<usize> {
    prepare_dims::<N>(conf, data.len())?;
    cal_abs_error_bound(conf, data, None)?;
    if conf.interp_anchor_stride < 0 {
        conf.interp_anchor_stride = ANCHOR_STRIDES[N - 1];
    }
    let sample_rate = 0.005;
    let mut sbs: usize = [4096, 128, 32, 16][N - 1];
    let shortest = conf.dims.iter().copied().min().unwrap();
    while sbs >= shortest {
        sbs /= 2;
    }
    while sbs >= 16 && ((sbs + 1) as f64).powf(N as f64) / conf.num as f64 > 1.5 * sample_rate {
        sbs /= 2;
    }
    if sbs < 8 {
        sbs = 8;
    }
    let mut to_tune = ((sbs + 1) as f64).powf(N as f64) <= 0.05 * conf.num as f64;
    if conf.dims.iter().any(|&d| d < sbs) {
        to_tune = false;
    }
    if !to_tune {
        conf.cmpr_algo = algo::INTERP;
        return compress_interp::<T, N>(conf, data, out, cap);
    }
    let per_block = ((sbs + 1) as f64).powf(N as f64) as usize;
    let starts = sample::profiling_block::<T, N>(data, &conf.dims, sbs, conf.abs_error_bound, sbs / 4);
    let profiling = (starts.len() * per_block) as f64 >= 0.5 * sample_rate * conf.num as f64;
    let blocks = sample::sample_blocks::<T, N>(data, &conf.dims, sbs, sample_rate, profiling, &starts);
    let sampling_num = blocks.len() * per_block;
    if sampling_num == 0 || sampling_num as f64 >= conf.num as f64 * 0.2 {
        conf.cmpr_algo = algo::INTERP;
        return compress_interp::<T, N>(conf, data, out, cap);
    }

    let cap_test = conf.num * T::SIZE;
    let mut best_lorenzo = 0f64;
    let mut best_interp = 0f64;
    let mut lorenzo_conf = conf.clone();
    {
        conf.interp_direction = 0;
        conf.interp_alpha = 1.25;
        conf.interp_beta = 2.0;
        let mut test = conf.clone();
        test.set_dims(&vec![sbs + 1; N])?;
        for op in [interp::LINEAR, interp::CUBIC] {
            test.interp_algo = op;
            let r = interp_test::<T, N>(&blocks, &test, cap_test)?;
            if r > best_interp {
                best_interp = r;
                conf.interp_algo = op;
            }
        }
        test.interp_algo = conf.interp_algo;
        test.interp_direction = (factorial(N) - 1) as u8;
        let r = interp_test::<T, N>(&blocks, &test, cap_test)?;
        if r > best_interp * 1.02 {
            best_interp = r;
            conf.interp_direction = test.interp_direction;
        }
        test.interp_direction = conf.interp_direction;
        for (alpha, beta) in [(1.0, 1.0), (1.5, 2.5), (2.0, 3.0)] {
            test.interp_alpha = alpha;
            test.interp_beta = beta;
            let r = interp_test::<T, N>(&blocks, &test, cap_test)?;
            if r > best_interp * 1.02 {
                best_interp = r;
                conf.interp_alpha = alpha;
                conf.interp_beta = beta;
            }
        }
    }
    if N == 1 && best_interp < 50.0 {
        lorenzo_conf.cmpr_algo = algo::LORENZO_REG;
        lorenzo_conf.set_dims(&vec![sbs + 1; N])?;
        lorenzo_conf.lorenzo = true;
        lorenzo_conf.lorenzo2 = true;
        lorenzo_conf.regression = false;
        lorenzo_conf.regression2 = false;
        lorenzo_conf.openmp = false;
        lorenzo_conf.block_size = 5;
        best_lorenzo = lorenzo_test::<T, N>(&blocks, &lorenzo_conf, cap_test)?;
    }
    let use_interp = !(best_lorenzo >= best_interp * 1.1 && best_lorenzo < 50.0 && best_interp < 50.0);
    if use_interp {
        conf.cmpr_algo = algo::INTERP;
        compress_interp::<T, N>(conf, data, out, cap)
    } else {
        if conf.rel_error_bound < 1.01e-6 && best_lorenzo > 5.0 && lorenzo_conf.quantbin_cnt != 16384 {
            let quant_num = lorenzo_conf.quantbin_cnt;
            lorenzo_conf.quantbin_cnt = 16384;
            let r = lorenzo_test::<T, N>(&blocks, &lorenzo_conf, cap_test)?;
            if r > best_lorenzo * 1.02 {
                best_lorenzo = r;
            } else {
                lorenzo_conf.quantbin_cnt = quant_num;
            }
        }
        let _ = best_lorenzo;
        let dims = conf.dims.clone();
        lorenzo_conf.set_dims(&dims)?;
        *conf = lorenzo_conf;
        compress_lorenzo_reg::<T, N>(conf, data, out, cap)
    }
}
