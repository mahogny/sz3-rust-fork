use std::fmt;

/// Errors raised while compressing or decompressing.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// The caller passed an invalid configuration or input.
    InvalidArgument(String),
    /// The compressed stream is truncated, damaged, or inconsistent.
    Corrupt(String),
    /// The output does not fit in the space allowed for it.
    BufferTooSmall,
    /// Memory for this many values could not be allocated.
    OutOfMemory(usize),
    /// The stream uses a feature this port does not support yet.
    Unsupported(String),
    /// The lossless backend failed.
    Lossless(String),
    /// The data holds values the algorithm cannot code; the dispatcher stores it losslessly.
    Fallback(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidArgument(m) => write!(f, "invalid argument: {m}"),
            Error::Corrupt(m) => write!(f, "corrupt data: {m}"),
            Error::BufferTooSmall => write!(f, "The buffer for compressed data is not large enough."),
            Error::OutOfMemory(n) => write!(f, "cannot allocate memory for {n} values"),
            Error::Unsupported(m) => write!(f, "unsupported: {m}"),
            Error::Lossless(m) => write!(f, "lossless backend: {m}"),
            Error::Fallback(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// `n` zeros, or an error where `vec!` would abort: for sizes that come from the data or a stream.
pub(crate) fn zeros<T: Clone + Default>(n: usize) -> Result<Vec<T>> {
    // Probe fallibly, then let `vec!` take zeroed pages from the allocator: a memset of the whole
    // buffer would only be overwritten.
    Vec::<T>::new()
        .try_reserve_exact(n)
        .map_err(|_| Error::OutOfMemory(n))?;
    Ok(vec![T::default(); n])
}

/// An empty vector with room for `n` values.
pub(crate) fn with_room<T>(n: usize) -> Result<Vec<T>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| Error::OutOfMemory(n))?;
    Ok(v)
}

pub(crate) fn corrupt<T>(msg: &str) -> Result<T> {
    Err(Error::Corrupt(msg.to_string()))
}
