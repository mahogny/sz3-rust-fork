//! Padded N-d storage and the block iterator the blockwise decomposition walks
//! (SZ3's `block_data` / `block_iterator`).
//!
//! The data is copied into a buffer with `padding` zero layers before the start of every
//! dimension, so predictors can read neighbours at negative offsets without bounds logic.

use crate::error::{Error, Result, zeros};
use crate::types::SzFloat;

pub struct Padded<T, const N: usize> {
    pub buf: Vec<T>,
    /// Position of element (0, ..., 0).
    pub base: usize,
    pub dims: [usize; N],
    /// Strides of the padded layout.
    pub strides: [usize; N],
}

impl<T: SzFloat, const N: usize> Padded<T, N> {
    /// A zeroed padded buffer, filled from `data` when given.
    pub fn new(data: Option<&[T]>, dims: [usize; N], padding: usize) -> Result<Self> {
        let mut strides = [0; N];
        let mut s = 1usize;
        for i in (0..N).rev() {
            strides[i] = s;
            s = dims[i]
                .checked_add(padding)
                .and_then(|d| d.checked_mul(s))
                .ok_or(Error::OutOfMemory(usize::MAX))?;
        }
        let base = padding * strides.iter().sum::<usize>();
        let mut p = Padded {
            buf: zeros(s)?,
            base,
            dims,
            strides,
        };
        if let Some(data) = data {
            let w = dims[N - 1];
            let mut src = data.chunks_exact(w);
            let buf = &mut p.buf;
            for_each_row(&dims, base, &strides, |start| {
                if let Some(row) = src.next() {
                    buf[start..start + w].copy_from_slice(row);
                }
            });
        }
        Ok(p)
    }

    /// A zeroed grid whose rows follow one another without padding, after enough zeros that first-order
    /// neighbours of the first element exist.
    pub fn dense(dims: [usize; N]) -> Result<Self> {
        let mut p = Padded::new(None, dims, 0)?;
        p.base = p.strides.iter().sum();
        let len = p.buf.len().checked_add(p.base).ok_or(Error::OutOfMemory(usize::MAX))?;
        p.buf = zeros(len)?;
        Ok(p)
    }

    /// Copies the unpadded values out.
    pub fn copy_out(&self, out: &mut [T]) {
        let w = self.dims[N - 1];
        let mut dst = out.chunks_exact_mut(w);
        for_each_row(&self.dims, self.base, &self.strides, |start| {
            if let Some(row) = dst.next() {
                row.copy_from_slice(&self.buf[start..start + w]);
            }
        });
    }

    pub fn block_iter(&self, block_size: usize) -> Block<N> {
        Block {
            offset: [0; N],
            block_size,
            dims: self.dims,
            strides: self.strides,
            base: self.base,
        }
    }
}

/// Calls `f` with the start of every innermost row, in row-major order.
fn for_each_row<const N: usize>(dims: &[usize; N], base: usize, strides: &[usize; N], mut f: impl FnMut(usize)) {
    let nrows: usize = dims[..N - 1].iter().product();
    let mut idx = [0usize; N];
    for _ in 0..nrows {
        f(base + (0..N - 1).map(|i| idx[i] * strides[i]).sum::<usize>());
        let mut d = N - 1;
        while d > 0 {
            d -= 1;
            idx[d] += 1;
            if idx[d] < dims[d] {
                break;
            }
            idx[d] = 0;
        }
    }
}

/// How many blocks a grid has.
#[derive(Clone, Copy, Debug)]
pub struct BlockCount {
    pub all: usize,
    /// Those at least two values wide in every dimension, the only ones regression can fit.
    pub thick: usize,
}

impl BlockCount {
    pub fn new(dims: &[usize], block_size: usize) -> Self {
        let thick = |d: usize| match block_size {
            1 => 0,
            bs => d / bs + (d % bs > 1) as usize,
        };
        BlockCount {
            all: dims.iter().map(|d| d.div_ceil(block_size)).product(),
            thick: dims.iter().map(|&d| thick(d)).product(),
        }
    }
}

/// One block of a [`Padded`] grid; `next` moves to the following block in row-major order.
#[derive(Clone, Debug)]
pub struct Block<const N: usize> {
    pub offset: [usize; N],
    pub block_size: usize,
    pub dims: [usize; N],
    pub strides: [usize; N],
    pub base: usize,
}

impl<const N: usize> Block<N> {
    pub fn advance(&mut self) -> bool {
        let mut i = N - 1;
        self.offset[i] += self.block_size;
        while i > 0 && self.offset[i] >= self.dims[i] {
            self.offset[i] = 0;
            i -= 1;
            self.offset[i] += self.block_size;
        }
        self.offset[0] < self.dims[0]
    }

    /// Whether in a [`Padded::dense`] grid all first-order neighbours of this block's elements are
    /// known: decoded before them, or at most two values before the start of the data, where SZ3 3.3.2
    /// found the allocator's bookkeeping, next to zero as a number. Further back was other memory.
    pub fn neighbours_known(&self) -> bool {
        let mut ok = true;
        self.for_each_while(|pos, _| {
            let pos = pos - self.base;
            for subset in 1..1usize << N {
                let back: usize = (0..N).filter(|i| subset >> i & 1 == 1).map(|i| self.strides[i]).sum();
                let Some(mut q) = pos.checked_sub(back) else {
                    ok &= back - pos <= 2;
                    continue;
                };
                let mut earlier = std::cmp::Ordering::Equal;
                for i in 0..N {
                    let at = q / self.strides[i];
                    q %= self.strides[i];
                    let here = self.offset[i] / self.block_size;
                    earlier = earlier.then((at / self.block_size).cmp(&here));
                }
                // within a block, positions are in decoding order
                ok &= earlier != std::cmp::Ordering::Greater;
            }
            ok
        });
        ok
    }

    /// Size of the block in each dimension.
    #[inline]
    pub fn sizes(&self) -> [usize; N] {
        let mut s = [0; N];
        for i in 0..N {
            s[i] = (self.offset[i] + self.block_size).min(self.dims[i]) - self.offset[i];
        }
        s
    }

    /// Buffer position of the element at `idx` within the block.
    #[inline]
    pub fn pos(&self, idx: &[usize; N]) -> usize {
        let mut p = self.base;
        for i in 0..N {
            p += (idx[i] + self.offset[i]) * self.strides[i];
        }
        p
    }

    /// Calls `f(position, index_in_block)` for every element, row-major.
    #[inline]
    pub fn for_each(&self, mut f: impl FnMut(usize, &[usize; N])) {
        self.for_each_while(|pos, idx| {
            f(pos, idx);
            true
        });
    }

    /// As [`Block::for_each`], until `f` returns false.
    #[inline]
    pub fn for_each_while(&self, mut f: impl FnMut(usize, &[usize; N]) -> bool) {
        let sizes = self.sizes();
        let mut idx = [0usize; N];
        loop {
            idx[N - 1] = 0;
            let row = self.pos(&idx);
            for k in 0..sizes[N - 1] {
                idx[N - 1] = k;
                if !f(row + k, &idx) {
                    return;
                }
            }
            let mut d = N - 1;
            loop {
                if d == 0 {
                    return;
                }
                d -= 1;
                idx[d] += 1;
                if idx[d] < sizes[d] {
                    break;
                }
                idx[d] = 0;
            }
        }
    }

    /// Calls `f` on the sample points SZ3 uses to estimate predictor errors: the block's
    /// diagonals.
    pub fn for_each_sampling(&self, mut f: impl FnMut(usize, &[usize; N])) {
        let m = self.sizes().into_iter().min().unwrap_or(0);
        if N == 1 {
            let mut idx = [0usize; N];
            f(self.pos(&idx), &idx);
            idx[0] = m - 1;
            f(self.pos(&idx), &idx);
            return;
        }
        for i in 0..m {
            let j = m - 1 - i;
            for mask in 0..(1usize << (N - 1)) {
                let mut idx = [i; N];
                for k in 1..N {
                    if (mask >> (N - 1 - k)) & 1 == 1 {
                        idx[k] = j;
                    }
                }
                f(self.pos(&idx), &idx);
            }
        }
    }
}
