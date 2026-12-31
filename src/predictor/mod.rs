//! Predictors for the blockwise decomposition (SZ3's `PredictorInterface`).

mod composed;
mod lorenzo;
mod regression;

pub use composed::ComposedPredictor;
use lorenzo::lorenzo2_fused;
pub use lorenzo::{LorenzoPredictor, lorenzo_predict};
pub use regression::{RegressionPredictor, regression_predict};

use crate::blockwise::{Block, BlockCount};
use crate::bytes::Reader;
use crate::error::Result;
use crate::types::SzFloat;

/// What a predictor computes on the current block, so a decomposition can run a loop specialized to
/// it instead of calling `predict` per value.
#[derive(Clone, Copy, Debug)]
pub enum Kernel<T> {
    /// First-order Lorenzo ([`lorenzo_predict`] with L = 1).
    Lorenzo1,
    /// Second-order Lorenzo ([`lorenzo_predict`] with L = 2).
    Lorenzo2,
    /// Linear in the index ([`regression_predict`] with these coefficients).
    Regression([T; 5]),
    /// Only `predict` knows.
    Generic,
}

/// The prediction for decompressing the value at `pos`, given that of a predictor with this kernel.
///
/// SZ3 built with fused multiply-adds, also 3.4.0, goes past an overflow in second-order Lorenzo
/// prediction. Other builds then code the value as unpredictable, whatever the prediction.
#[inline(always)]
pub(crate) fn past_overflow<T: SzFloat, const N: usize>(
    pred: T,
    kernel: impl FnOnce() -> Kernel<T>,
    data: &[T],
    pos: usize,
    strides: &[usize; N],
) -> T {
    if !pred.is_finite() && matches!(kernel(), Kernel::Lorenzo2) {
        return lorenzo2_fused(data, pos, strides);
    }
    pred
}

/// Predicts each value of a block from its already-reconstructed neighbours.
///
/// `data` is the padded buffer, `pos` the element's position in it, `idx` its index within the
/// block, `strides` the padded strides.
pub trait Predictor<T: SzFloat, const N: usize> {
    /// Fits the predictor to a block before compressing it; `false` declines the block.
    fn precompress(&mut self, block: &Block<N>, data: &[T]) -> bool;
    /// The block was compressed with this predictor: keep what `load` will need.
    fn precompress_block_commit(&mut self);
    /// The block was compressed without this predictor because `precompress` declined it, and
    /// `predecompress` will be asked about it.
    fn precompress_block_decline(&mut self) {}
    /// Prepares to decompress a block; `false` means the compressor declined it.
    fn predecompress(&mut self, block: &Block<N>) -> Result<bool>;
    fn predict(&self, data: &[T], pos: usize, idx: &[usize; N], strides: &[usize; N]) -> T;
    fn estimate_error(&self, data: &[T], pos: usize, idx: &[usize; N], strides: &[usize; N]) -> T;
    fn save(&mut self, out: &mut Vec<u8>) -> Result<()>;
    /// Reads what `save` wrote; `blocks` bounds the counts the stream may claim. After an error the
    /// predictor may hold parts of the stream: make a new one.
    fn load(&mut self, r: &mut Reader, blocks: BlockCount) -> Result<()>;
    /// Zero layers this predictor reads before each dimension.
    fn padding(&self) -> usize {
        0
    }
    fn size_est(&self) -> usize {
        0
    }
    /// The prediction on the current block; must agree with `predict`.
    fn kernel(&self) -> Kernel<T> {
        Kernel::Generic
    }
}
