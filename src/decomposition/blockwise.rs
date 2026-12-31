use std::marker::PhantomData;

use super::{Decomposition, dims_array};
use crate::blockwise::{BlockCount, Padded};
use crate::bytes::Reader;
use crate::config::Config;
use crate::encoder::BinStream;
use crate::error::{Error, Result, corrupt, zeros};
use crate::predictor::{Kernel, LorenzoPredictor, Predictor, lorenzo_predict, past_overflow, regression_predict};
use crate::quantizer::Quantizer;
use crate::types::SzFloat;

/// Splits the data into blocks and predicts each with `P`, falling back to first-order Lorenzo
/// for blocks `P` declines.
pub struct BlockwiseDecomposition<T: SzFloat, const N: usize, P, Q> {
    predictor: P,
    quantizer: Q,
    fallback: LorenzoPredictor<T, N, 1>,
    padding: usize,
    /// Whether the data to decompress is of SZ3 3.3.2, which padded for the predictor alone.
    padded_by_3_3_2: bool,
    _t: PhantomData<T>,
}

impl<T: SzFloat, const N: usize, P: Predictor<T, N>, Q: Quantizer<T>> BlockwiseDecomposition<T, N, P, Q> {
    pub fn new(conf: &Config, predictor: P, quantizer: Q) -> Self {
        let fallback = LorenzoPredictor::new(conf.abs_error_bound);
        // The fallback reads neighbours the predictor may not pad for.
        let padding = predictor.padding().max(fallback.padding());
        BlockwiseDecomposition {
            predictor,
            quantizer,
            fallback,
            padding,
            padded_by_3_3_2: false,
            _t: PhantomData,
        }
    }

    /// For decompressing data of SZ3 3.3.2. Not decided by the version in the configuration, which may
    /// be left from other data.
    pub(crate) fn of_3_3_2(mut self) -> Self {
        self.padded_by_3_3_2 = true;
        self
    }

    fn block_size(conf: &Config) -> Result<usize> {
        if conf.block_size <= 0 {
            return corrupt("blockwise: block size must be positive");
        }
        Ok(conf.block_size as usize)
    }
}

impl<T: SzFloat, const N: usize, P: Predictor<T, N>, Q: Quantizer<T>> Decomposition<T>
    for BlockwiseDecomposition<T, N, P, Q>
{
    fn compress(&mut self, conf: &Config, data: &mut [T]) -> Result<Vec<i32>> {
        let dims = dims_array::<N>(conf)?;
        let mut padded = Padded::new(Some(&data[..conf.num]), dims, self.padding)?;
        let mut block = padded.block_iter(Self::block_size(conf)?);
        let mut bins = zeros::<i32>(conf.num)?;
        let mut k = 0usize;
        loop {
            let use_main = self.predictor.precompress(&block, &padded.buf);
            let p: &mut dyn Predictor<T, N> = if use_main {
                &mut self.predictor
            } else {
                self.predictor.precompress_block_decline();
                &mut self.fallback
            };
            p.precompress_block_commit();
            let p: &dyn Predictor<T, N> = p;
            let buf = &mut padded.buf;
            let ds = block.strides;
            // A loop specialized to the block's predictor and a linear quantizer, else per-value calls.
            let specialized = match (p.kernel(), self.quantizer.linear_kernel()) {
                (Kernel::Lorenzo1, Some((q, unpred, _))) => {
                    block.for_each(|pos, _| {
                        let pred = lorenzo_predict::<T, N, 1>(buf, pos, &ds);
                        bins[k] = q.quantize(&mut buf[pos], pred, unpred);
                        k += 1;
                    });
                    true
                }
                (Kernel::Lorenzo2, Some((q, unpred, _))) => {
                    block.for_each(|pos, _| {
                        let pred = lorenzo_predict::<T, N, 2>(buf, pos, &ds);
                        bins[k] = q.quantize(&mut buf[pos], pred, unpred);
                        k += 1;
                    });
                    true
                }
                (Kernel::Regression(c), Some((q, unpred, _))) => {
                    block.for_each(|pos, idx| {
                        let pred = regression_predict::<T, N>(&c, idx);
                        bins[k] = q.quantize(&mut buf[pos], pred, unpred);
                        k += 1;
                    });
                    true
                }
                _ => false,
            };
            if !specialized {
                let q = &mut self.quantizer;
                block.for_each(|pos, idx| {
                    let pred = p.predict(buf, pos, idx, &ds);
                    bins[k] = q.quantize_and_overwrite(&mut buf[pos], pred);
                    k += 1;
                });
            }
            if !block.advance() {
                break;
            }
        }
        Ok(bins)
    }

    fn decompress(&mut self, conf: &Config, bins: &[i32], out: &mut [T]) -> Result<()> {
        self.decompress_stream(conf, &mut BinStream::from_vec(bins.to_vec()), out)
    }

    fn decompress_stream(&mut self, conf: &Config, stream: &mut BinStream, out: &mut [T]) -> Result<()> {
        if stream.len() < conf.num {
            return corrupt("blockwise: fewer bins than the grid consumes");
        }
        let dims = dims_array::<N>(conf)?;
        // SZ3 3.3.2 padded for the predictor alone. With regression that is not at all, and the
        // fallback then used what lies before a row in memory: the end of another.
        let dense = self.padded_by_3_3_2 && self.predictor.padding() == 0;
        let mut padded = if dense {
            Padded::<T, N>::dense(dims)?
        } else {
            Padded::<T, N>::new(None, dims, self.padding)?
        };
        let mut block = padded.block_iter(Self::block_size(conf)?);
        loop {
            let use_main = self.predictor.predecompress(&block)?;
            if dense && !use_main && !block.neighbours_precede() {
                return Err(Error::Unsupported(
                    "SZ3 3.3.2 predicted this data from memory outside of it or values decompressed later, \
                     so it cannot be restored reliably"
                        .into(),
                ));
            }
            let bins = stream.take(block.sizes().iter().product())?;
            let mut k = 0;
            let p: &dyn Predictor<T, N> = if use_main { &self.predictor } else { &self.fallback };
            let buf = &mut padded.buf;
            let ds = block.strides;
            let mut err = Ok(());
            let specialized = match (p.kernel(), self.quantizer.linear_kernel()) {
                (Kernel::Lorenzo1, Some((q, unpred, ui))) => {
                    block.for_each_while(|pos, _| {
                        let pred = lorenzo_predict::<T, N, 1>(buf, pos, &ds);
                        match q.recover(pred, bins[k], unpred, ui) {
                            Ok(v) => buf[pos] = v,
                            Err(e) => err = Err(e),
                        }
                        k += 1;
                        err.is_ok()
                    });
                    true
                }
                (Kernel::Lorenzo2, Some((q, unpred, ui))) => {
                    block.for_each_while(|pos, _| {
                        let pred = lorenzo_predict::<T, N, 2>(buf, pos, &ds);
                        let pred = past_overflow(pred, || Kernel::Lorenzo2, buf, pos, &ds);
                        match q.recover(pred, bins[k], unpred, ui) {
                            Ok(v) => buf[pos] = v,
                            Err(e) => err = Err(e),
                        }
                        k += 1;
                        err.is_ok()
                    });
                    true
                }
                (Kernel::Regression(c), Some((q, unpred, ui))) => {
                    block.for_each_while(|pos, idx| {
                        let pred = regression_predict::<T, N>(&c, idx);
                        match q.recover(pred, bins[k], unpred, ui) {
                            Ok(v) => buf[pos] = v,
                            Err(e) => err = Err(e),
                        }
                        k += 1;
                        err.is_ok()
                    });
                    true
                }
                _ => false,
            };
            if !specialized {
                let q = &mut self.quantizer;
                block.for_each_while(|pos, idx| {
                    let pred = p.predict(buf, pos, idx, &ds);
                    let pred = past_overflow(pred, || p.kernel(), buf, pos, &ds);
                    match q.recover(pred, bins[k]) {
                        Ok(v) => buf[pos] = v,
                        Err(e) => err = Err(e),
                    }
                    k += 1;
                    err.is_ok()
                });
            }
            err?;
            if !block.advance() {
                break;
            }
        }
        padded.copy_out(&mut out[..conf.num]);
        Ok(())
    }

    fn save(&mut self, out: &mut Vec<u8>) -> Result<()> {
        self.fallback.save(out)?;
        self.predictor.save(out)?;
        self.quantizer.save(out);
        Ok(())
    }

    fn load(&mut self, r: &mut Reader, conf: &Config) -> Result<()> {
        let bs = Self::block_size(conf)?;
        let blocks = BlockCount::new(&dims_array::<N>(conf)?, bs);
        self.fallback.load(r, blocks)?;
        self.predictor.load(r, blocks)?;
        self.quantizer.load(r)
    }

    fn out_range(&self) -> (i32, i32) {
        self.quantizer.out_range()
    }

    fn size_est(&self) -> usize {
        self.fallback.size_est() + self.predictor.size_est() + self.quantizer.size_est()
    }
}
