//! Damaged streams, odd configurations and extreme values: errors instead of panics, and nothing
//! compressed that cannot be read back.

use sz3::bytes::{ByteWriter, Reader};
use sz3::config::{Config, algo as A, eb};
use sz3::decomposition::{BioMdDecomposition, Decomposition};
use sz3::encoder::{BinStream, Encoder, HuffmanEncoder, HuffmanEncoderV1, SegmentedEncoder};
use sz3::lossless::{Lossless, Zstd};
use sz3::mdz::{MdzReport, mdz_compress_2d};
use sz3::{Error, SzData, compress, compress_size_bound, compress_with, decompress};

fn abs_conf(dims: &[usize], algo: u8) -> Config {
    let mut c = Config::new(dims).unwrap();
    c.cmpr_algo = algo;
    c.error_bound_mode = eb::ABS;
    c.abs_error_bound = 1e-3;
    c
}

fn wave(n: usize) -> Vec<f32> {
    (0..n).map(|i| (i as f32 * 0.05).sin()).collect()
}

fn check<T: SzData>(conf: &Config, data: &[T]) {
    let z = compress(conf, data).unwrap();
    let (_, out) = decompress::<T>(&z).unwrap();
    for (a, b) in data.iter().zip(&out) {
        let (a, b) = (a.to_f64(), b.to_f64());
        assert!(a == b || (a - b).abs() <= 1e-3 || a.is_nan() && b.is_nan(), "{a} {b}");
    }
}

/// A stream around the given payload.
fn stream(conf: &Config, payload: &[u8]) -> Vec<u8> {
    let mut z = compress(&abs_conf(&[8], A::LOSSLESS), &[0f32; 8]).unwrap()[..8].to_vec();
    z.put_u64(payload.len() as u64);
    z.extend_from_slice(payload);
    conf.save(&mut z).unwrap();
    z
}

#[test]
fn five_dimensions_are_refused_by_every_algorithm() {
    let data = vec![1f32; 720];
    for algo in [A::LOSSLESS, A::NOPRED, A::INTERP_LORENZO, A::INTERP, A::LORENZO_REG] {
        for openmp in [false, true] {
            let mut c = abs_conf(&[2, 3, 4, 5, 6], algo);
            c.openmp = openmp;
            assert!(matches!(compress(&c, &data), Err(Error::InvalidArgument(_))));
            // constant data and a relative bound fall back to lossless
            c.error_bound_mode = eb::REL;
            assert!(compress(&c, &data).is_err());
        }
    }
}

#[test]
fn a_block_whose_error_overflows_can_be_decompressed() {
    // Blocks one value thick, which regression declines.
    for dims in [&[7usize, 7, 7][..], &[17, 33], &[129]] {
        let n: usize = dims.iter().product();
        let mut data = wave(n);
        data[n - 1] = f32::INFINITY;
        check(&abs_conf(dims, A::LORENZO_REG), &data);
        (data[n - 2], data[n - 1]) = (-3e38, 3e38);
        check(&abs_conf(dims, A::LORENZO_REG), &data);
        let mut data: Vec<f64> = data.iter().map(|&x| x as f64).collect();
        (data[n - 2], data[n - 1]) = (-1.5e308, 1.5e308);
        check(&abs_conf(dims, A::LORENZO_REG), &data);
    }
}

#[test]
fn streams_without_dimensions_are_corrupt() {
    for algo in [A::LOSSLESS, A::NOPRED, A::BIOMD, A::INTERP, A::LORENZO_REG] {
        for openmp in [false, true] {
            let mut c = Config {
                cmpr_algo: algo,
                openmp,
                ..Config::default()
            };
            (c.n, c.num, c.dims) = (0, 0, Vec::new());
            let mut payload = 1i32.to_le_bytes().to_vec();
            payload.extend([0; 40]);
            assert!(matches!(
                decompress::<f32>(&stream(&c, &payload)),
                Err(Error::Corrupt(_))
            ));
        }
    }
}

#[test]
fn a_bin_stream_error_is_permanent() {
    let mut calls = 0;
    let mut s = BinStream::new(
        3,
        Box::new(|_: &mut [i32]| {
            calls += 1;
            Err(Error::Corrupt("damaged".into()))
        }),
    );
    assert!(s.take_all().is_err());
    assert!(s.finish().is_err());
    assert_eq!(calls, 1);

    // The payload claims more bits than its codes take.
    let bins = [1, 2, 1];
    let mut enc = HuffmanEncoder::new();
    enc.preprocess_encode(&bins, 0).unwrap();
    let mut buf = Vec::new();
    enc.encode(&bins, &mut buf).unwrap();
    assert_eq!(buf[0], 3);
    buf[0] = 4;
    // decoding needs the table save writes
    assert!(enc.decode(&mut Reader::new(&buf), 3).is_err());
    assert!(enc.decode_stream(&mut Reader::new(&buf), 3).is_err());
    let mut table = Vec::new();
    enc.save(&mut table);
    enc.load(&mut Reader::new(&table), 1000).unwrap();
    let mut s = enc.decode_stream(&mut Reader::new(&buf), 3).unwrap();
    assert!(s.take_all().is_err());
    assert!(s.finish().is_err());
    // or bits without any bins
    assert!(enc.decode_stream(&mut Reader::new(&buf), 0).is_err());
}

#[test]
fn encoding_other_bins_than_counted_is_an_error() {
    let mut bins = vec![2; 1000];
    bins.extend([1, 3]);
    let mut enc = HuffmanEncoder::new();
    enc.preprocess_encode(&bins, 0).unwrap();
    assert!(enc.encode(&vec![1; 1002], &mut Vec::new()).is_err());
    assert!(enc.encode(&bins, &mut Vec::new()).is_ok());
    let mut enc = SegmentedEncoder::<HuffmanEncoder>::new(4);
    for bad in [&[5, 1][..], &[-1], &[1, 7, 1]] {
        enc.preprocess_encode(bad, 0).unwrap();
        assert!(enc.encode(bad, &mut Vec::new()).is_err());
    }
    enc.preprocess_encode(&[1, 7], 0).unwrap();
    assert!(enc.encode(&[1, 7], &mut Vec::new()).is_ok());
}

/// The payload of a compressed stream without its lossless layer.
fn inner_payload(z: &[u8]) -> Vec<u8> {
    let len = u64::from_le_bytes(z[8..16].try_into().unwrap()) as usize;
    Zstd::default().decompress(&z[16..16 + len], 1 << 24).unwrap()
}

#[test]
fn a_small_stream_claiming_many_values_fails_early() {
    // An interpolation stream whose dimension is raised to 2^36: each claimed value would need one
    // stored value, of which there are none left.
    let mut c = abs_conf(&[64], A::INTERP);
    let z = compress_with(&mut c, &[0f32; 64]).unwrap();
    assert_eq!(c.cmpr_algo, A::INTERP);
    let mut inner = inner_payload(&z);
    let huge = 1usize << 36;
    inner[..8].copy_from_slice(&(huge as u64).to_le_bytes());
    let mut payload = Vec::new();
    Zstd::default().compress(&inner, &mut payload, 1 << 20).unwrap();
    c.set_dims(&[huge]).unwrap();
    let t = std::time::Instant::now();
    assert!(decompress::<f32>(&stream(&c, &payload)).is_err());
    assert!(t.elapsed().as_secs() < 5);
}

#[test]
fn shapes_beyond_the_address_space_are_errors() {
    for openmp in [false, true] {
        let mut c = abs_conf(&[1 << 62], A::INTERP_LORENZO);
        c.openmp = openmp;
        assert!(compress_size_bound::<f64>(&c) > 1 << 60);
        assert!(compress::<f64>(&c, &[0.0; 4]).is_err());
    }
    // the padded blocks of a claimed shape do not fit in memory
    let mut c = abs_conf(&[1 << 20, 1 << 20, 1 << 19], A::LORENZO_REG);
    c.cmpr_algo = A::LORENZO_REG;
    assert!(decompress::<f64>(&stream(&c, &[0; 64])).is_err());
}

#[test]
fn an_interpolation_beta_below_one_is_refused() {
    let mut c = abs_conf(&[40, 40, 40], A::INTERP);
    c.interp_alpha = 1.25;
    c.interp_beta = 0.5;
    assert!(compress(&c, &wave(64000)).is_err());
    c.interp_beta = 1.0;
    check(&c, &wave(64000));
}

#[test]
fn a_nan_absolute_bound_is_lossless() {
    for mode in [eb::ABS, eb::ABS_AND_REL, eb::ABS_OR_REL] {
        let mut c = abs_conf(&[1000], A::INTERP_LORENZO);
        (c.error_bound_mode, c.abs_error_bound, c.rel_error_bound) = (mode, f64::NAN, 1e-2);
        compress_with(&mut c, &wave(1000)).unwrap();
        assert_eq!(c.cmpr_algo, A::LOSSLESS);
    }
}

fn mdz(frames: usize, atoms: usize, data: &[f32], batch: usize, method: i32) -> sz3::Result<Vec<f32>> {
    let mut c = abs_conf(&[frames, atoms], A::LORENZO_REG);
    c.block_size = 128;
    c.quantbin_cnt = 1024;
    let mut out = vec![0f32; data.len()];
    mdz_compress_2d(c, data, &mut out, batch, method, &mut MdzReport::default()).map(|_| out)
}

#[test]
fn mdz_keeps_all_kinds_of_bounds() {
    let data = wave(100 * 300);
    // (mode, the largest error, the largest root of the summed squares)
    let cases = [
        (eb::ABS_AND_REL, 2e-5, f64::MAX),
        (eb::ABS_OR_REL, 0.1, f64::MAX),
        (eb::PSNR, f64::MAX, 2e-5 * 30000f64.sqrt()),
        (eb::L2NORM, f64::MAX, 1e-3),
    ];
    for (mode, max, norm) in cases {
        for method in [-1, 2, 3, 4] {
            let mut c = abs_conf(&[100, 300], A::INTERP_LORENZO);
            c.error_bound_mode = mode;
            c.abs_error_bound = 0.1;
            c.rel_error_bound = 1e-5;
            c.psnr_error_bound = 100.0;
            c.l2norm_error_bound = 1e-3;
            let mut out = vec![0f32; data.len()];
            mdz_compress_2d(c, &data, &mut out, 10, method, &mut MdzReport::default()).unwrap();
            let errors = data.iter().zip(&out).map(|(&a, &b)| (a as f64 - b as f64).abs());
            assert!(errors.clone().fold(0.0, f64::max) <= max * 1.001, "{mode} {method}");
            assert!(
                errors.map(|e| e * e).sum::<f64>().sqrt() <= norm * 1.01,
                "{mode} {method}"
            );
        }
    }
}

#[test]
fn modules_refuse_shapes_that_do_not_match() {
    use sz3::compressor::GenericCompressor;
    use sz3::decomposition::InterpolationDecomposition;
    use sz3::quantizer::LinearQuantizer;
    let good = abs_conf(&[20, 20, 20], A::INTERP);
    let data = wave(8000);
    let new = || {
        let d = InterpolationDecomposition::<f32, 3, _>::new(LinearQuantizer::new(1e-3, 32768));
        GenericCompressor::new(d, HuffmanEncoder::new(), Zstd::default())
    };
    let mut z = Vec::new();
    new().compress(&good, &mut data.clone(), &mut z, 1 << 20).unwrap();
    for dims in [vec![10, 20, 20], vec![20, 20, 40], vec![], vec![0, 20, 20]] {
        let mut c = good.clone();
        c.dims = dims;
        let mut out = Vec::new();
        assert!(new().compress(&c, &mut data.clone(), &mut out, 1 << 20).is_err());
        assert!(new().decompress(&c, &z, &mut data.clone()).is_err());
        assert!(sz3::algo::compress_interp::<f32, 3>(&mut c.clone(), &mut data.clone(), &mut out, 1 << 20).is_err());
        assert!(sz3::algo::compress_biomd(&mut c.clone(), &data, &mut out, 1 << 20).is_err());
    }
    // too few values, or another number of dimensions
    let (cap, mut out) = (1 << 20, Vec::new());
    for mode in [eb::ABS, eb::REL] {
        let mut c = good.clone();
        c.error_bound_mode = mode;
        c.rel_error_bound = 1e-3;
        let short = &mut data[..7000].to_vec();
        assert!(sz3::algo::compress_interp::<f32, 3>(&mut c.clone(), short, &mut out, cap).is_err());
        assert!(sz3::algo::compress_interp_lorenzo::<f32, 3>(&mut c.clone(), short, &mut out, cap).is_err());
        assert!(sz3::algo::compress_lorenzo_reg::<f32, 3>(&mut c.clone(), short, &mut out, cap).is_err());
        assert!(sz3::algo::compress_nopred(&mut c.clone(), short, &mut out, cap).is_err());
        let all = &mut data.clone();
        assert!(sz3::algo::compress_interp_lorenzo::<f32, 2>(&mut c, all, &mut out, cap).is_err());
    }
}

#[test]
fn a_configuration_of_3_3_2_can_be_reused() {
    let (rows, columns) = (13, 20);
    let mut c = abs_conf(&[rows, columns], A::LORENZO_REG);
    c.sz3_data_ver = sz3::config::version_int("3.3.2");
    (c.lorenzo, c.lorenzo2, c.regression, c.block_size) = (false, false, true, 6);
    let data: Vec<f32> = (0..rows * columns)
        .map(|i| {
            let (y, x) = ((i / columns) as f32, (i % columns) as f32);
            500.0 + 20.0 * (0.05 * x).sin() * (0.03 * y).cos() + 0.003 * (i % 7) as f32
        })
        .collect();
    for batch in [0, 7] {
        let mut out = vec![0f32; data.len()];
        mdz_compress_2d(c.clone(), &data, &mut out, batch, 3, &mut MdzReport::default()).unwrap();
        assert!(near(&data, &out), "{batch}");
    }
    let new = || {
        let q = sz3::quantizer::LinearQuantizer::new(1e-3, 32768);
        let d = sz3::algo::lorenzo_regression::<f32, 2, HuffmanEncoder>(&c, q).unwrap();
        sz3::compressor::GenericCompressor::new(d, HuffmanEncoder::new(), Zstd::default())
    };
    let (mut z, mut out) = (Vec::new(), vec![0f32; data.len()]);
    new().compress(&c, &mut data.clone(), &mut z, 1 << 20).unwrap();
    new().decompress(&c, &z, &mut out).unwrap();
    assert!(near(&data, &out));
}

#[test]
fn mdz_norm_counts_all_axes() {
    let data: Vec<f32> = (0..90000u32)
        .map(|i| (i % 1500) as f32 * 0.3 + (i.wrapping_mul(2654435761) >> 16) as f32 / 13107.0)
        .collect();
    let mut c = abs_conf(&[60, 500, 3], A::INTERP_LORENZO);
    c.error_bound_mode = eb::L2NORM;
    c.l2norm_error_bound = 10.0;
    for (batch, method) in [(0, 2), (10, 3), (10, -1)] {
        let mut out = vec![0f32; data.len()];
        sz3::mdz::mdz_compress_3d(&c, &data, &mut out, batch, method, &mut MdzReport::default()).unwrap();
        let squares = data.iter().zip(&out).map(|(&a, &b)| (a as f64 - b as f64).powi(2));
        let norm = squares.sum::<f64>().sqrt();
        assert!((5.0..10.5).contains(&norm), "{batch} {method}: {norm}");
    }
}

/// Predicts the value of the row before, and declines blocks one value thick.
struct RowBefore;

impl sz3::predictor::Predictor<f32, 2> for RowBefore {
    fn precompress(&mut self, b: &sz3::blockwise::Block<2>, _: &[f32]) -> bool {
        b.sizes().iter().all(|&s| s > 1)
    }
    fn precompress_block_commit(&mut self) {}
    fn predecompress(&mut self, b: &sz3::blockwise::Block<2>) -> sz3::Result<bool> {
        Ok(b.sizes().iter().all(|&s| s > 1))
    }
    fn predict(&self, d: &[f32], p: usize, _: &[usize; 2], s: &[usize; 2]) -> f32 {
        d[p - s[0]] + 0.5
    }
    fn estimate_error(&self, d: &[f32], p: usize, i: &[usize; 2], s: &[usize; 2]) -> f32 {
        (d[p] - self.predict(d, p, i, s)).abs()
    }
    fn save(&mut self, _: &mut Vec<u8>) -> sz3::Result<()> {
        Ok(())
    }
    fn load(&mut self, _: &mut Reader, _: sz3::blockwise::BlockCount) -> sz3::Result<()> {
        Ok(())
    }
    fn padding(&self) -> usize {
        2
    }
}

type Boxed = Box<dyn sz3::predictor::Predictor<f32, 2>>;

fn composed(c: &Config, predictors: Vec<Boxed>) -> impl Decomposition<f32> {
    let p = sz3::predictor::ComposedPredictor::<f32, 2>::new(predictors);
    let q = sz3::quantizer::LinearQuantizer::new(1e-3, 32768);
    sz3::decomposition::BlockwiseDecomposition::<f32, 2, _, _>::new(c, p, q)
}

fn near(a: &[f32], b: &[f32]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1.001e-3)
}

#[test]
fn loading_leaves_nothing_of_earlier_data() {
    use sz3::predictor::{LorenzoPredictor, RegressionPredictor};
    let mut c = abs_conf(&[12, 12], A::LORENZO_REG);
    c.block_size = 6;
    let new = || {
        let regression = RegressionPredictor::<f32, 2>::new(6, 1e-3);
        let lorenzo = LorenzoPredictor::<f32, 2, 1>::new(1e-3);
        composed(&c, vec![Box::new(lorenzo) as Boxed, Box::new(regression)])
    };
    let noisy = |a: f32, row: f32, column: f32| -> Vec<f32> {
        let noise = |i: usize| (i * i * 7919 % 101) as f32 * 0.05;
        (0..144)
            .map(|i| a + (i / 12) as f32 * row + (i % 12) as f32 * column + noise(i))
            .collect()
    };
    // all of it is predicted by Lorenzo, so that there are no coefficients
    let smooth: Vec<f32> = (0..144)
        .map(|i| ((i / 12) * (i / 12) + (i % 12) * (i % 12)) as f32 / 2.0)
        .collect();
    let mut first = new();
    let bins = first.compress(&c, &mut smooth.clone()).unwrap();
    let mut saved = Vec::new();
    first.save(&mut saved).unwrap();

    let mut d = new();
    d.compress(&c, &mut noisy(100.0, 0.5, 0.25)).unwrap();
    d.load(&mut Reader::new(&saved), &c).unwrap();
    let mut out = vec![0f32; 144];
    d.decompress(&c, &bins, &mut out).unwrap();
    assert!(near(&smooth, &out));
    let last = noisy(300.0, 1.5, 0.75);
    let bins = d.compress(&c, &mut last.clone()).unwrap();
    d.decompress(&c, &bins, &mut out).unwrap();
    assert!(near(&last, &out));
}

#[test]
fn nested_predictors_that_decline_stay_in_step() {
    use sz3::predictor::{ComposedPredictor, LorenzoPredictor, RegressionPredictor};
    let mut c = abs_conf(&[13, 13], A::LORENZO_REG);
    c.block_size = 6;
    let data: Vec<f32> = (0..169)
        .map(|i| {
            let (row, column) = (i / 13, i % 13);
            let noise = if row < 6 {
                i * 7919 % 13
            } else {
                column * 7919 % 101 * 50
            };
            row as f32 * 0.5 + column as f32 * 0.25 + noise as f32 * 0.02
        })
        .collect();
    let new = |fallback: bool| {
        let regression = RegressionPredictor::<f32, 2>::new(6, 1e-3);
        let inner = ComposedPredictor::<f32, 2>::new(vec![Box::new(regression) as Boxed, Box::new(RowBefore)]);
        let mut all = vec![Box::new(inner) as Boxed];
        if fallback {
            all.push(Box::new(LorenzoPredictor::<f32, 2, 1>::new(1e-3)));
        }
        composed(&c, all)
    };
    for fallback in [true, false] {
        let mut w = new(fallback);
        let bins = w.compress(&c, &mut data.clone()).unwrap();
        let mut saved = Vec::new();
        w.save(&mut saved).unwrap();
        let mut d = new(fallback);
        d.load(&mut Reader::new(&saved), &c).unwrap();
        let mut out = vec![0f32; 169];
        d.decompress(&c, &bins, &mut out).unwrap();
        assert!(near(&data, &out), "{fallback}");
    }
}

#[test]
fn compressing_updates_the_data_version() {
    let mut c = abs_conf(&[500], A::LORENZO_REG);
    c.sz3_data_ver = sz3::config::version_int("3.3.2");
    compress_with(&mut c, &wave(500)).unwrap();
    assert_eq!(c.sz3_data_ver, Config::default().sz3_data_ver);
}

#[test]
fn mdz_takes_short_trajectories_and_nan() {
    let atoms = 300;
    for (frames, batch) in [(5, 12), (11, 0), (15, 0), (18, 0), (19, 0), (23, 11)] {
        let data = wave(frames * atoms);
        let out = mdz(frames, atoms, &data, batch, -1).unwrap();
        assert!(data.iter().zip(&out).all(|(a, b)| (a - b).abs() <= 1e-3));
    }
    for k in 0..40 {
        let mut data = wave(20 * atoms);
        for j in 0..1 + k % 7 {
            data[(k * 37 + j * 61) % atoms] = f32::NAN;
        }
        for method in [-1, 2, 3, 4] {
            let out = mdz(20, atoms, &data, 0, method).unwrap();
            let same = |a: f32, b: f32| (a - b).abs() <= 1e-3 || a.is_nan() && b.is_nan();
            assert!(data.iter().zip(&out).all(|(&a, &b)| same(a, b)), "{k} {method}");
        }
    }
    for method in [-2, 5] {
        assert!(mdz(20, atoms, &wave(20 * atoms), 0, method).is_err());
    }
}

#[test]
fn bins_that_were_not_counted_are_refused() {
    // The counted bins and these take the same number of bits.
    for step in [1, 1 << 20] {
        let seen = [0, 0, 1, 3].map(|b| b * step);
        let mut enc = HuffmanEncoder::new();
        enc.preprocess_encode(&seen, 0).unwrap();
        assert!(enc.encode(&seen, &mut Vec::new()).is_ok());
        assert!(enc.encode(&[0, 0, 1, 1, 2].map(|b| b * step), &mut Vec::new()).is_err());
    }
    let mut enc = SegmentedEncoder::<HuffmanEncoder>::new(4);
    enc.preprocess_encode(&[1, 7], 0).unwrap();
    for other in [&[2, 8, 9][..], &[1, 8], &[1, 7, 0], &[]] {
        assert!(enc.encode(other, &mut Vec::new()).is_err());
    }
}

#[test]
fn encoders_can_be_reused() {
    let table = |bins: &[i32]| {
        let mut e = SegmentedEncoder::<HuffmanEncoder>::new(4);
        e.preprocess_encode(bins, 0).unwrap();
        let mut b = Vec::new();
        e.save(&mut b);
        b
    };
    let mut e = SegmentedEncoder::<HuffmanEncoder>::new(4);
    // a load that fails within a table
    assert!(e.load(&mut Reader::new(&[1, 0, 0, 0, 5, 2, 0, 0, 0]), 1000).is_err());
    assert!(e.decode(&mut Reader::new(&[0; 16]), 6).is_err());
    // encoding, then loading, and the reverse
    e.preprocess_encode(&[1, 7], 0).unwrap();
    e.load(&mut Reader::new(&table(&[0])), 1000).unwrap();
    e.save(&mut Vec::new());
    assert!(e.encode(&[1, 7], &mut Vec::new()).is_err());
    e.load(&mut Reader::new(&table(&[1, 9])), 1000).unwrap();
    e.preprocess_encode(&[5, 3, 3, 3, 3, 3], 0).unwrap();
    assert!(e.decode(&mut Reader::new(&[0; 16]), 2).is_err());

    let mut v1 = HuffmanEncoderV1::new();
    assert!(v1.decode(&mut Reader::new(&[0; 8]), 1).is_err());
    assert!(v1.encode(&[1], &mut Vec::new()).is_err());
    assert!(v1.load(&mut Reader::new(&[9, 0, 0, 0]), 1000).is_err());
    assert!(v1.decode(&mut Reader::new(&[0; 8]), 1).is_err());
}

#[test]
fn a_biomd_decomposition_can_be_reused() {
    // Waters drifting out of the box of the first frame.
    let (frames, waters) = (3, 20);
    let mut data = Vec::new();
    for t in 0..frames {
        for w in 0..waters {
            let o = [
                w as f32 * 0.31 + 2.0 * t as f32,
                (w % 5) as f32 * 0.3,
                (w % 3) as f32 * 0.3,
            ];
            for d in [[0.0, 0.0, 0.0], [0.09572, 0.0, 0.0], [-0.02399, 0.09266, 0.0]] {
                data.extend((0..3).map(|c| o[c] + d[c]));
            }
        }
    }
    let conf = abs_conf(&[frames, waters * 3, 3], A::BIOMD);
    let still: Vec<f32> = data[..waters * 9].repeat(frames);
    let mut used = BioMdDecomposition::<f32>::new(&conf).unwrap();
    let mut side = Vec::new();
    let mut first = BioMdDecomposition::<f32>::new(&conf).unwrap();
    first.compress(&conf, &mut still.clone()).unwrap();
    first.save(&mut side).unwrap();
    // set every group's mode to the one that uses the box
    used.load(&mut Reader::new(&side), &conf).unwrap();
    let bins = used.compress(&conf, &mut data.clone()).unwrap();
    let mut fresh = BioMdDecomposition::<f32>::new(&conf).unwrap();
    assert_eq!(bins, fresh.compress(&conf, &mut data.clone()).unwrap());
    let mut out = vec![0f32; data.len()];
    used.decompress(&conf, &bins, &mut out).unwrap();
    assert!(data.iter().zip(&out).all(|(a, b)| (a - b).abs() <= 1e-3));
}

#[test]
fn mdz_refuses_inconsistent_shapes_and_takes_outliers() {
    for (dims, num) in [(vec![20, 300], 10), (vec![20, 0], 0)] {
        let mut c = abs_conf(&[20, 300], A::LORENZO_REG);
        (c.dims, c.num) = (dims, num);
        for method in -1..5 {
            let (data, mut out) = (vec![0f32; num], vec![0f32; num]);
            assert!(mdz_compress_2d(c.clone(), &data, &mut out, 0, method, &mut MdzReport::default()).is_err());
        }
    }
    let atoms = 60000;
    let mut data: Vec<f32> = (0..2 * atoms).map(|i| (i % 10) as f32).collect();
    data[77] = 1e30;
    let out = mdz(2, atoms, &data, 0, -1).unwrap();
    assert!(data.iter().zip(&out).all(|(a, b)| (a - b).abs() <= 1e-3));
}

#[test]
fn large_integer_bounds_hold() {
    for e in 40..52 {
        let bound = 1i64 << e;
        let data: Vec<i64> = (0..1000).map(|i| (i % 8) * (bound / 4) + (i % 7 == 0) as i64).collect();
        for algo in [A::LORENZO_REG, A::INTERP, A::NOPRED] {
            let mut conf = abs_conf(&[1000], algo);
            conf.abs_error_bound = bound as f64;
            let (_, out) = decompress::<i64>(&compress(&conf, &data).unwrap()).unwrap();
            let worst = data.iter().zip(&out).map(|(a, b)| (a - b).abs()).max().unwrap();
            assert!(worst <= bound, "2^{e}, algorithm {algo}: {worst}");
        }
    }
}

#[test]
fn dimensions_of_one_are_refused_among_others() {
    let mut conf = abs_conf(&[64], A::LORENZO_REG);
    assert!(compress(&conf.clone(), &[1f32; 64]).is_ok());
    (conf.n, conf.dims) = (2, vec![64, 1]);
    assert!(compress(&conf, &[1f32; 64]).is_err());
    assert!(compress(&abs_conf(&[1], A::LORENZO_REG), &[1f32]).is_ok());
}

#[test]
fn a_bin_stream_hands_out_slices() {
    let mut next = 0;
    let mut s = BinStream::new(
        40000,
        Box::new(move |out: &mut [i32]| {
            for o in out {
                *o = next;
                next += 1;
            }
            Ok(())
        }),
    );
    let mut want = 0..;
    for n in [1, 0, 16383, 5, 20000, 3000] {
        let got = s.take(n).unwrap().to_vec();
        assert_eq!(got, want.by_ref().take(n).collect::<Vec<i32>>());
    }
    assert_eq!(s.next_bin(), 39389);
    assert!(s.take(611).is_err());
    assert_eq!(s.take(610).unwrap().last(), Some(&39999));
    assert!(s.finish().is_ok());
}

#[test]
fn integers_of_3_3_2_are_not_misread() {
    let data: Vec<i64> = (0..500).map(|i| i * i).collect();
    let mut conf = abs_conf(&[500], A::LORENZO_REG);
    let old = |conf: &Config| {
        let mut z = compress(conf, &data).unwrap();
        z[4..8].copy_from_slice(&sz3::config::version_int("3.3.2").to_le_bytes());
        z
    };
    assert!(matches!(
        decompress::<i64>(&old(&conf)),
        Err(sz3::Error::Unsupported(_))
    ));
    // Lossless data was, and is not today, stored in the integer type.
    conf.cmpr_algo = A::LOSSLESS;
    let raw: Vec<f64> = data.iter().map(|&x| f64::from_bits(x as u64)).collect();
    let mut z = compress(&conf, &raw).unwrap();
    z[4..8].copy_from_slice(&sz3::config::version_int("3.3.2").to_le_bytes());
    assert_eq!(decompress::<i64>(&z).unwrap().1, data);
}

#[test]
fn openmp_streams_decompress_in_parallel() {
    let dims = [40, 30, 3];
    let data: Vec<f32> = (0..3600).map(|i| (i as f32 * 0.01).sin() * 5.0).collect();
    for algo in [A::INTERP_LORENZO, A::LORENZO_REG, A::BIOMD] {
        let mut conf = abs_conf(&dims, algo);
        conf.openmp = true;
        let z = compress(&conf, &data).unwrap();
        let out = decompress::<f32>(&z).unwrap().1;
        assert!(data.iter().zip(&out).all(|(a, b)| (a - b).abs() <= 1e-3));
        // damage anywhere is an error or other values, and the same one every time
        for at in (16..z.len()).step_by(7) {
            let mut bad = z.clone();
            bad[at] ^= 0x55;
            let first = decompress::<f32>(&bad).map(|r| r.1.iter().map(|v| v.to_bits()).collect::<Vec<_>>());
            let again = decompress::<f32>(&bad).map(|r| r.1.iter().map(|v| v.to_bits()).collect::<Vec<_>>());
            assert_eq!(first, again);
        }
    }
    assert!(sz3::api::compress_omp(&mut Config::default(), &data, &mut Vec::new(), 1 << 20, 2).is_err());
}

#[test]
fn mdz_takes_a_few_atoms() {
    let mut x = 0f32;
    for (frames, atoms) in [(10000, 3), (9, 2), (21, 4), (2, 2)] {
        let data: Vec<f32> = (0..frames * atoms)
            .map(|i| {
                x += ((i * 7919) % 1013) as f32 * 1e-3 - 0.5;
                x
            })
            .collect();
        let out = mdz(frames, atoms, &data, 0, -1).unwrap();
        assert!(data.iter().zip(&out).all(|(a, b)| (a - b).abs() <= 1e-3));
    }
}

#[test]
fn a_code_table_cannot_hold_more_symbols_than_bins() {
    let bins: Vec<i32> = (0..100).collect();
    let mut enc = HuffmanEncoder::new();
    enc.preprocess_encode(&bins, 0).unwrap();
    let mut table = Vec::new();
    enc.save(&mut table);
    let mut dec = HuffmanEncoder::new();
    assert!(dec.load(&mut Reader::new(&table), 100).is_ok());
    assert!(dec.load(&mut Reader::new(&table), 99).is_err());
    // nothing of the refused table is left
    let mut empty = Vec::new();
    dec.save(&mut empty);
    assert_eq!(empty, [0; 4]);
}

#[test]
fn a_compressor_compresses_once_and_decompresses_often() {
    use sz3::{compressor::GenericCompressor, lossless::Zstd, quantizer::LinearQuantizer};
    let conf = abs_conf(&[30, 30], A::LORENZO_REG);
    let data: Vec<f32> = (0..900).map(|i| (i as f32 * 0.05).sin() * 1e3).collect();
    let make = || {
        let d =
            sz3::algo::lorenzo_regression::<f32, 2, HuffmanEncoder>(&conf, LinearQuantizer::new(1e-3, 512)).unwrap();
        GenericCompressor::new(d, HuffmanEncoder::new(), Zstd::default())
    };
    let (mut c, mut z) = (make(), Vec::new());
    c.compress(&conf, &mut data.clone(), &mut z, 1 << 20).unwrap();
    assert!(c.compress(&conf, &mut data.clone(), &mut Vec::new(), 1 << 20).is_err());
    let mut d = make();
    for _ in 0..3 {
        let mut out = vec![0f32; 900];
        d.decompress(&conf, &z, &mut out).unwrap();
        assert!(data.iter().zip(&out).all(|(a, b)| (a - b).abs() <= 1e-3));
    }
    // the loaded values would be saved with the new ones
    assert!(d.compress(&conf, &mut data.clone(), &mut Vec::new(), 1 << 20).is_err());
}

#[test]
fn openmp_chunks_must_have_the_shape_of_their_share() {
    let dims = [8, 20, 3];
    let data: Vec<f32> = (0..480).map(|i| (i as f32 * 0.1).sin()).collect();
    // two chunks split along the frames, as development versions before 3.4.0 wrote
    let part = |d: &[f32]| {
        let mut c = abs_conf(&[4, 20, 3], A::BIOMD);
        let mut z = Vec::new();
        sz3::api::dispatch_compress(&mut c, d, &mut z, 1 << 20).unwrap();
        (c, z)
    };
    let parts = [part(&data[..240]), part(&data[240..])];
    let mut payload = 2i32.to_le_bytes().to_vec();
    for (c, _) in &parts {
        c.save(&mut payload).unwrap();
    }
    parts
        .iter()
        .for_each(|(_, z)| payload.extend((z.len() as u64).to_le_bytes()));
    parts.iter().for_each(|(_, z)| payload.extend(z));
    let mut conf = abs_conf(&dims, A::BIOMD);
    conf.openmp = true;
    let good = compress(&conf, &data).unwrap();
    let mut bad = good[..8].to_vec();
    bad.extend((payload.len() as u64).to_le_bytes());
    bad.extend(&payload);
    conf.save(&mut bad).unwrap();
    assert!(decompress::<f32>(&good).is_ok());
    assert!(matches!(decompress::<f32>(&bad), Err(sz3::Error::Corrupt(_))));
    // too little data for the configuration
    let mut c = abs_conf(&[10, 10], A::INTERP);
    assert!(sz3::api::dispatch_compress(&mut c, &[0f32; 50], &mut Vec::new(), 1 << 20).is_err());
}

#[test]
fn regression_only_data_of_3_3_2() {
    let z = include_bytes!("data/streams/3.3.2/regression_only.sz");
    let (conf, out) = decompress::<f32>(z).unwrap();
    assert_eq!(conf.dims, [49, 40]);
    // The last row is one block thick, and predicted from the ends of rows.
    for (k, v) in out.iter().enumerate() {
        let (i, j) = (k / 40, k % 40);
        let noise = 0.01 * ((i * 7919 + j * 104729) % 101) as f64 / 101.0;
        let x = 500.0 + 20.0 * (0.05 * i as f64).sin() * (0.03 * j as f64).cos() + noise;
        assert!((x - *v as f64).abs() <= 0.0101, "{i} {j}: {x} {v}");
    }
}

#[test]
fn data_that_3_3_2_predicted_from_other_memory_is_refused() {
    let z = include_bytes!("data/streams/3.3.2/regression_only_3d.sz");
    assert!(matches!(decompress::<f32>(z), Err(sz3::Error::Unsupported(_))));
}

#[test]
fn compressors_refuse_data_shorter_than_the_dimensions() {
    let mut conf = sz3::Config::new(&[20, 50]).unwrap();
    conf.abs_error_bound = 1e-3;
    let mut c = sz3::mdz::ExaaltCompressor::<f32>::new(sz3::quantizer::LinearQuantizer::new(1e-3, 32768), 1);
    assert!(c.compress(&conf, &mut [0.0; 500], &mut Vec::new(), 1 << 20).is_err());
    assert!(c.decompress(&conf, &[], &mut [0.0; 500]).is_err());
}

#[test]
fn decompositions_refuse_other_shapes_than_they_were_made_for() {
    use sz3::decomposition::{BioMdDecomposition, Decomposition};
    let of = |atoms| {
        let mut c = sz3::Config::new(&[2, atoms, 3]).unwrap();
        c.abs_error_bound = 1e-3;
        c
    };
    let mut d = BioMdDecomposition::<f32>::new(&of(50)).unwrap();
    assert!(d.compress(&of(40), &mut [0.0; 240]).is_err());
    assert!(d.compress(&of(50), &mut [0.0; 300]).is_ok());
}

#[test]
fn levels_beyond_the_largest_int_do_not_overflow() {
    let mut c = sz3::mdz::ExaaltCompressor::<f32>::new(sz3::quantizer::LinearQuantizer::new(1e-3, 32768), 1);
    c.set_level(0.0, 1.0, i32::MAX);
    assert!(
        c.compress(&sz3::Config::default(), &mut [], &mut Vec::new(), 100)
            .is_err()
    );
}

#[test]
fn data_of_3_3_2_built_with_fused_multiply_adds() {
    let streams: [&[u8]; 2] = [
        include_bytes!("data/streams/3.3.2/fused_interp.sz"),
        include_bytes!("data/streams/3.3.2/fused_lorenzo_reg.sz"),
    ];
    let original: Vec<f32> = (0..3600)
        .map(|k| {
            let (i, j) = ((k / 60) as f64, (k % 60) as f64);
            let noise = (k * 7919 % 101) as f64 * 1e-4;
            (300.0 + 20.0 * (j * 0.05).sin() + 10.0 * (i * 0.063).cos() + noise) as f32
        })
        .collect();
    let error = |out: &[f32]| original.iter().zip(out).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    for z in streams {
        let mut conf = sz3::Config {
            fused: true,
            ..Default::default()
        };
        assert!(error(&sz3::decompress_with::<f32>(&mut conf, z).unwrap()) <= 1e-5);
        assert!(conf.fused);
        assert!(error(&decompress::<f32>(z).unwrap().1) > 2e-5);
    }
}

#[test]
fn sizes_of_absurd_shapes_saturate() {
    let mut conf = sz3::Config::new(&[1 << 61]).unwrap();
    conf.openmp = true;
    assert!(sz3::compress_size_bound::<f64>(&conf) > 1 << 61);
}

#[test]
fn exaalt_checks_the_element_count() {
    let mut conf = sz3::Config::new(&[30, 300]).unwrap();
    conf.num = 1000;
    let mut c = sz3::mdz::ExaaltCompressor::<f32>::new(sz3::quantizer::LinearQuantizer::new(1e-3, 32768), 1);
    assert!(c.compress(&conf, &mut [0.0; 9000], &mut Vec::new(), 1 << 20).is_err());
}

#[test]
fn a_negative_bound_stores_values_as_they_are() {
    use sz3::quantizer::{LinearQuantizer, Quantizer};
    let mut q = LinearQuantizer::<f32>::new(-1.0, 32768);
    for v in [3e38f32, -3e38, 1.0, -5.5] {
        let mut x = v;
        assert_eq!(q.quantize_and_overwrite(&mut x, 0.0), 0);
        assert_eq!(x, v);
    }
}

#[test]
fn overflowing_lorenzo_predictions_of_fused_builds() {
    let streams: [&[u8]; 3] = [
        include_bytes!("data/streams/3.4.0-fused/lorenzo2_1d.sz"),
        include_bytes!("data/streams/3.4.0-fused/lorenzo2_2d.sz"),
        include_bytes!("data/streams/3.4.0-fused/lorenzo2_3d.sz"),
    ];
    for z in streams {
        for (i, v) in decompress::<f32>(z).unwrap().1.into_iter().enumerate() {
            let missing = (i / 100) % 3 == 1;
            let x = if missing { -f32::MAX } else { (i as f32 * 0.05).sin() };
            assert!((x as f64 - v as f64).abs() <= 1e-3, "{i}: {x} {v}");
        }
    }
}

#[test]
fn overflowing_time_series_predictions_of_fused_builds() {
    use sz3::compressor::GenericCompressor;
    use sz3::decomposition::TimeSeriesDecomposition;
    use sz3::encoder::HuffmanEncoder;
    use sz3::predictor::LorenzoPredictor;
    use sz3::quantizer::LinearQuantizer;
    let z = include_bytes!("data/streams/3.4.0-fused/time_series.zst");
    let c = abs_conf(&[2, 2000], A::LORENZO_REG);
    let predictor = LorenzoPredictor::<f32, 1, 2>::new(1e-3);
    let series = TimeSeriesDecomposition::new(&c, predictor, LinearQuantizer::new(1e-3, 32768), None);
    let mut out = vec![0f32; 4000];
    GenericCompressor::new(series, HuffmanEncoder::new(), Zstd::default())
        .decompress(&c, z, &mut out)
        .unwrap();
    for (i, v) in out.into_iter().enumerate() {
        let missing = (i / 100) % 3 == 1;
        let x = if missing { -f32::MAX } else { (i as f32 * 0.05).sin() };
        assert!((x as f64 - v as f64).abs() <= 1e-3, "{i}: {x} {v}");
    }
}

#[test]
fn small_streams_claiming_many_values_fail_early_when_fused() {
    let z = include_bytes!("data/streams/3.3.2/fused_interp.sz");
    let payload = u64::from_le_bytes(z[8..16].try_into().unwrap()) as usize;
    let mut conf = sz3::api::stream_config(z).unwrap();
    conf.set_dims(&[1 << 36]).unwrap();
    let mut claim = z[..16 + payload].to_vec();
    conf.save(&mut claim).unwrap();
    conf.fused = true;
    assert!(sz3::decompress_with::<f32>(&mut conf, &claim).is_err());
}

#[test]
fn directions_for_chunks_of_one_row() {
    for (dims, directions) in [(vec![5, 40], 2), (vec![5, 12, 13], 6), (vec![3, 4, 9, 10], 24)] {
        let data = wave(dims.iter().product());
        for direction in 0..directions {
            for algo in [A::INTERP, A::INTERP_LORENZO] {
                let mut c = abs_conf(&dims, algo);
                c.interp_direction = direction;
                let mut chunks = Vec::new();
                sz3::api::compress_omp(&mut c, &data, &mut chunks, 1 << 20, dims[0]).unwrap();
                // the start of any stream, with these chunks
                let mut z = compress(&c, &data).unwrap()[..8].to_vec();
                z.put_u64(chunks.len() as u64);
                z.extend(chunks);
                c.openmp = true;
                c.save(&mut z).unwrap();
                let back = decompress::<f32>(&z).unwrap().1;
                assert!(data.iter().zip(&back).all(|(a, b)| (a - b).abs() <= 1.001e-3));
            }
        }
    }
}

#[test]
fn regression_decompresses_what_it_just_compressed() {
    use sz3::decomposition::BlockwiseDecomposition;
    use sz3::predictor::RegressionPredictor;
    use sz3::quantizer::LinearQuantizer;
    let mut c = abs_conf(&[12, 12], A::LORENZO_REG);
    c.block_size = 6;
    let regression = RegressionPredictor::<f32, 2>::new(6, 1e-3);
    let mut d = BlockwiseDecomposition::<f32, 2, _, _>::new(&c, regression, LinearQuantizer::new(1e-3, 32768));
    // one after the other with the same object
    for k in 1..4 {
        let value = |i: usize| (100 * k) as f32 + (i % 12) as f32 * 0.5 * k as f32 + (i / 12) as f32 * 0.25;
        let data: Vec<f32> = (0..144).map(value).collect();
        let bins = d.compress(&c, &mut data.clone()).unwrap();
        let mut back = vec![0f32; 144];
        d.decompress(&c, &bins, &mut back).unwrap();
        assert!(
            data.iter().zip(&back).all(|(a, b)| (a - b).abs() <= 1.001e-3),
            "array {k}"
        );
    }
}

#[test]
fn regression_compresses_after_loading() {
    use sz3::decomposition::BlockwiseDecomposition;
    use sz3::predictor::RegressionPredictor;
    use sz3::quantizer::LinearQuantizer;
    let mut c = abs_conf(&[12, 12], A::LORENZO_REG);
    c.block_size = 6;
    let array = |k: usize| -> Vec<f32> {
        let value = |i: usize| (100 * k) as f32 + (i % 12) as f32 * 0.5 * k as f32 + (i / 12) as f32 * 0.25;
        (0..144).map(value).collect()
    };
    let new = || {
        let regression = RegressionPredictor::<f32, 2>::new(6, 1e-3);
        BlockwiseDecomposition::<f32, 2, _, _>::new(&c, regression, LinearQuantizer::new(1e-3, 32768))
    };
    let mut first = new();
    let a = first.compress(&c, &mut array(1)).unwrap();
    let mut saved = Vec::new();
    first.save(&mut saved).unwrap();
    // the loaded array decompressed before the next is compressed, or after
    for before in [true, false] {
        let mut d = new();
        let check = |d: &mut BlockwiseDecomposition<_, 2, _, _>, bins: &[i32], k: usize| {
            let mut back = vec![0f32; 144];
            d.decompress(&c, bins, &mut back).unwrap();
            let near = array(k).iter().zip(&back).all(|(a, b)| (a - b).abs() <= 1.001e-3);
            assert!(near, "array {k}, {before}");
        };
        // the second time with what the first left behind
        for _ in 0..2 {
            d.load(&mut Reader::new(&saved), &c).unwrap();
            if before {
                check(&mut d, &a, 1);
            }
            let b = d.compress(&c, &mut array(3)).unwrap();
            if !before {
                check(&mut d, &a, 1);
            }
            check(&mut d, &b, 3);
        }
    }
}

#[test]
fn biomd_stores_only_the_configured_values() {
    let mut c = abs_conf(&[50, 3], A::BIOMD);
    let mut data = wave(200);
    data[7] = f32::NAN;
    let mut z = Vec::new();
    sz3::algo::compress_biomd(&mut c, &data, &mut z, 1 << 20).unwrap();
    let mut raw = Vec::new();
    raw.put_slice(&data[..150]);
    assert_eq!(Zstd::default().decompress(&z, 600).unwrap(), raw);
}
