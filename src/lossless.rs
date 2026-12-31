//! The last stage of the pipeline: a general-purpose lossless codec over the encoded bytes.

use crate::bytes::ByteWriter;
use crate::error::{Error, Result, corrupt, with_room, zeros};

/// The zstd calls the codec needs, on [`zstd_pure_rs`].
#[cfg(not(feature = "c-zstd"))]
mod backend {
    use crate::error::{Error, Result};
    use zstd_pure_rs::prelude::{
        ERR_getErrorName, ErrorCode, ZSTD_compress, ZSTD_compressBound, ZSTD_decompress, ZSTD_getErrorCode,
        ZSTD_isError,
    };

    pub fn bound(len: usize) -> usize {
        ZSTD_compressBound(len)
    }

    fn check(code: usize) -> Result<usize> {
        if !ZSTD_isError(code) {
            Ok(code)
        } else if ZSTD_getErrorCode(code) == ErrorCode::DstSizeTooSmall {
            Err(Error::BufferTooSmall)
        } else {
            Err(Error::Lossless(ERR_getErrorName(code).to_string()))
        }
    }

    /// zstd-pure-rs 0.4.0 writes wrong data for what follows the first 4 GiB of its input. Larger
    /// inputs become several frames, which zstd's decompressors read like one.
    const MAX_FRAME: u64 = 1 << 32;

    pub fn compress(dst: &mut [u8], src: &[u8], level: i32) -> Result<usize> {
        if src.len() as u64 <= MAX_FRAME {
            return check(ZSTD_compress(dst, src, level));
        }
        compress_frames(dst, src, level, 1 << 31)
    }

    /// Compresses each `size` bytes to a frame of their own.
    pub fn compress_frames(dst: &mut [u8], src: &[u8], level: i32, size: usize) -> Result<usize> {
        let mut n = 0;
        for piece in src.chunks(size) {
            n += check(ZSTD_compress(&mut dst[n..], piece, level))?;
        }
        Ok(n)
    }

    pub fn decompress(dst: &mut [u8], src: &[u8]) -> Result<usize> {
        check(ZSTD_decompress(dst, src))
    }
}

/// The same calls on the C library, to compare the two.
#[cfg(feature = "c-zstd")]
mod backend {
    use crate::error::{Error, Result};

    pub fn bound(len: usize) -> usize {
        zstd_safe::compress_bound(len)
    }

    fn check(r: zstd_safe::SafeResult) -> Result<usize> {
        r.map_err(|code| match zstd_safe::get_error_name(code) {
            m if m.contains("too small") => Error::BufferTooSmall,
            m => Error::Lossless(m.to_string()),
        })
    }

    pub fn compress(dst: &mut [u8], src: &[u8], level: i32) -> Result<usize> {
        check(zstd_safe::compress(dst, src, level))
    }

    pub fn decompress(dst: &mut [u8], src: &[u8]) -> Result<usize> {
        check(zstd_safe::decompress(dst, src))
    }
}

/// SZ3's `LosslessInterface`.
pub trait Lossless {
    /// Compresses `src`, appending to `out`. Fails with [`Error::BufferTooSmall`] when the result
    /// would exceed `cap` bytes.
    fn compress(&self, src: &[u8], out: &mut Vec<u8>, cap: usize) -> Result<usize>;
    /// Reverse of `compress`; `max_len` bounds the size the stream may declare.
    fn decompress(&self, src: &[u8], max_len: usize) -> Result<Vec<u8>>;
}

/// zstd behind an 8-byte decompressed-size header (`Lossless_zstd`).
#[derive(Clone, Copy, Debug)]
pub struct Zstd {
    pub level: i32,
}

impl Default for Zstd {
    fn default() -> Self {
        Zstd { level: 3 }
    }
}

impl Zstd {
    pub fn compress_bound(len: usize) -> usize {
        backend::bound(len)
    }
}

impl Lossless for Zstd {
    fn compress(&self, src: &[u8], out: &mut Vec<u8>, cap: usize) -> Result<usize> {
        if cap < 8 {
            return Err(Error::BufferTooSmall);
        }
        // zstd gets exactly the capacity SZ3 gives it: with less than its bound it may give up
        // where unbounded compression would just fit.
        let frame_cap = (cap - 8).min(backend::bound(src.len()));
        let mut frame = zeros::<u8>(frame_cap)?;
        let n = backend::compress(&mut frame, src, self.level)?;
        out.try_reserve(n + 8).map_err(|_| Error::OutOfMemory(n + 8))?;
        out.put_u64(src.len() as u64);
        out.extend_from_slice(&frame[..n]);
        Ok(n + 8)
    }

    fn decompress(&self, src: &[u8], max_len: usize) -> Result<Vec<u8>> {
        if src.len() < 8 {
            return corrupt("lossless: compressed data is smaller than the size header");
        }
        let len = u64::from_le_bytes(src[..8].try_into().unwrap());
        if len > max_len as u64 {
            return corrupt("lossless: declared decompressed size exceeds the allowed capacity");
        }
        let len = len as usize;
        let mut out = zeros::<u8>(len)?;
        match backend::decompress(&mut out, &src[8..]) {
            Ok(n) if n == len => Ok(out),
            // Too small a buffer here means the frame holds more than its header declares.
            Ok(_) | Err(Error::BufferTooSmall) => {
                corrupt("lossless: stream does not decompress to the size it declares")
            }
            Err(e) => Err(e),
        }
    }
}

/// Copies bytes through unchanged (`Lossless_bypass`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Bypass;

impl Lossless for Bypass {
    fn compress(&self, src: &[u8], out: &mut Vec<u8>, cap: usize) -> Result<usize> {
        if src.len() > cap {
            return Err(Error::BufferTooSmall);
        }
        out.try_reserve(src.len()).map_err(|_| Error::OutOfMemory(src.len()))?;
        out.extend_from_slice(src);
        Ok(src.len())
    }

    fn decompress(&self, src: &[u8], max_len: usize) -> Result<Vec<u8>> {
        if src.len() > max_len {
            return corrupt("bypass lossless: payload exceeds the allowed capacity");
        }
        let mut v = with_room(src.len())?;
        v.extend_from_slice(src);
        Ok(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As inputs above 4 GiB are compressed.
    #[cfg(not(feature = "c-zstd"))]
    #[test]
    fn several_frames_are_read_as_one() {
        let data: Vec<u8> = (0..300_000u32).map(|i| (i.wrapping_mul(i) >> 7) as u8).collect();
        let mut frames = vec![0; backend::bound(data.len())];
        let n = backend::compress_frames(&mut frames, &data, 3, 70_000).unwrap();
        let mut stream = (data.len() as u64).to_le_bytes().to_vec();
        stream.extend_from_slice(&frames[..n]);
        assert_eq!(Zstd::default().decompress(&stream, data.len()).unwrap(), data);
        assert!(backend::compress_frames(&mut frames[..n - 1], &data, 3, 70_000).is_err());
    }

    #[test]
    fn zstd_round_trip() {
        let data: Vec<u8> = (0..10000u32).map(|i| (i % 17) as u8).collect();
        let mut out = Vec::new();
        let n = Zstd::default().compress(&data, &mut out, usize::MAX).unwrap();
        assert_eq!(n, out.len());
        assert_eq!(Zstd::default().decompress(&out, usize::MAX).unwrap(), data);
        let mut small = Vec::new();
        assert_eq!(
            Zstd::default().compress(&data, &mut small, 10),
            Err(Error::BufferTooSmall)
        );
        assert!(small.is_empty());
    }
}
