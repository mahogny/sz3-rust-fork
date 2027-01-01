# Deviations from SZ3

- Format: 1
- Upstream: SZ3 3.4.0, commit 36430a96a491484f1774ec3e256d9573cc35e410
- Audited: 2027-01-01, 16 rounds
- Not covered: none known

Streams are byte-identical for the same input, settings and zstd version (1.5.7), except as listed here and for
SZ3-B001, SZ3-B011, SZ3-B013 and SZ3-B037.

### SZ3-D001: mdz samples large frames with a fixed seed
- Reason: determinism
- Output: content
- Upstream: seeds the sample from `std::random_device`, so results above 5000 atoms per frame differ between runs
- Here: the same sample every time

Only the choice of levels is affected, and with it the ratio, by less than 1% in tests.

### SZ3-D002: Block sizes below 1 are refused
- Reason: safety
- Output: none
- Upstream: accepts some negative values, which act as one large block, and hangs on 0
- Here: an error, also for streams that hold such a value

### SZ3-D003: Arguments that are not numbers are refused
- Reason: safety
- Output: none
- Upstream: `sz3 -M ABS abc` reads the bound as 0 and stores the data losslessly
- Here: an error

`mdz` also refuses dimensions and batch sizes such as `5x`, which SZ3 reads as 5, and a batch size of -1. `sz3 -I 64x`
is refused too. Error bounds may be followed by other text, as in SZ3. Also refused are error bound modes without a
bound, bounds that the mode does not use, two bounds for one mode (SZ3-B044), unknown names in a configuration file
(SZ3-B045), and options of `mdz` in the place of the bound that are neither `-a` nor `-r`.

### SZ3-D004: A quantbin_cnt of INT_MIN wraps
- Reason: portability
- Output: content
- Upstream: `quantbinCnt = INT_MIN` overflows a signed integer
- Here: wraps, which can give other bytes

### SZ3-D005: HDF5 chunks that do not fit the dataset are refused
- Reason: safety
- Output: none
- Upstream: returns them to HDF5; see SZ3-B003 and SZ3-B024
- Here: an error, except for the raw chunks SZ3 3.3.2 stored, whose size another filter may have changed

HDF5 does not tell a filter the size of its chunks, so the check relies on the filter's settings in the file,
`cd_values`. Unreadable ones are an error. It is not possible, and a damaged or crafted file can still make HDF5 read
past a chunk, where the settings

- hold no element count, or that of one `float`, because the dataset was created without the filter. The type is then
  also the chunk's, and streams of the library, which state none, are read as `float`
- are those of a dataset with raw chunks, or missing
- were altered to a readable but wrong type

HDF5 itself would have to check the size that a filter returns.

Chunks of one to three values of one or two bytes are refused in datasets with the settings of `cdvalueHelper`, which
state one `float`.

With the settings missing, a chunk that starts with SZ3's magic number is refused (SZ3-B032). That also refuses files
whose raw data starts with it, such as SZ3 streams stored as opaque values, and those of SZ3-D013.

### SZ3-D006: zstd is zstd-pure-rs
- Reason: portability
- Output: none
- Upstream: links the C library, by default the 1.5.6 it bundles
- Here: zstd-pure-rs, which writes the bytes of 1.5.7

With 1.5.6, SZ3's streams differ, and are about 1% larger in one case. Both read each other's. Some damaged frames that
the C library decodes to something are refused.

### SZ3-D007: The number of threads is not that of an OpenMP runtime
- Reason: portability
- Output: content
- Upstream: up to the runtime; LLVM's also reads `OMP_DYNAMIC`, and has its own reading of `OMP_NUM_THREADS=0`
- Here: `OMP_NUM_THREADS`, else one per core, and at most `OMP_THREAD_LIMIT`; other values are ignored

With `openmp` set, the bytes depend on the number of threads. It is the same in both when `OMP_NUM_THREADS` is a
positive number.

### SZ3-D008: Dimensions of 1 are refused among others
- Reason: safety
- Output: none
- Upstream: `setDims` drops them, but they can be set directly in a `Config`
- Here: `set_dims` drops them too; compressing with them, or a stream that holds them, is an error

See SZ3-B015.

### SZ3-D009: Errors of the HDF5 filter are always printed
- Reason: portability
- Output: none
- Upstream: printed only when HDF5, from 1.14.5, has paused its error stack
- Here: printed to standard error, as well as put on the error stack

The message that chunks are stored uncompressed because of settings of 3.3.2 comes once per process, as nothing is wrong
with them.

### SZ3-D010: sz3 writes no temporary file
- Reason: safety
- Output: none
- Upstream: `sz3 -i in -o out` writes the compressed data to `in.sz.tmp`, and removes it at the end
- Here: keeps it in memory, and does not print that name

See SZ3-B028.

### SZ3-D011: Running out of memory can end the program
- Reason: portability
- Output: none
- Upstream: throws `std::bad_alloc`, which the caller can catch
- Here: an error for buffers whose size comes from the data or a stream; elsewhere Rust aborts the program

The rest are small buffers, and lists that grow while compressing, such as those of unpredictable values and of BioMD's
symbols.

### SZ3-D012: sz3 treats repeated options differently
- Reason: safety
- Output: none
- Upstream: `-o my.out -x -f` forgets `my.out` and writes to the default name, or crashes. `-z` is the same
- Here: writes to `my.out`

This happens if another option follows the second `-x`. Of repeated dimensions the last option counts. The original
keeps the rest of a longer one before it, and fails.

### SZ3-D013: The HDF5 filter cannot be set twice in ways that lose data
- Reason: safety
- Output: content
- Upstream: accepted; the second does nothing, even if it has another error bound
- Here: an error when creating the dataset, if the second has other settings, or is mandatory and has none

If the second is optional and has no settings, HDF5 leaves it out of each chunk. h5py makes such datasets for `dcpl=`
of an SZ3 dataset with `compression=32024`. Those of the original cannot be read, unless a filter between the two
changes the first bytes of the chunk: reading starts with the second, and looks like SZ3-B032.

### SZ3-D014: The HDF5 filter refuses filters before it that rearrange bytes
- Reason: safety
- Output: none
- Upstream: accepted, with a warning about shuffle in the documentation. `float` values are lost without an error
- Here: shuffle, bitshuffle, gzip and scaleoffset give an error when creating the dataset, except with ALGO_LOSSLESS;
  the first two are accepted for types of one byte

### SZ3-D015: More than 4 GiB of data for zstd become several frames
- Reason: safety
- Output: content
- Upstream: one frame
- Here: a frame for each 2 GiB

zstd-pure-rs 0.4.0 writes wrong data for what follows the first 4 GiB of its input, without an error. This is fixed in
its repository, but not yet released. The limit applies to what SZ3 passes to zstd, which is about the size of the data
at most, or of a chunk with OpenMP. SZ3 reads such streams. Streams of this size written before 2026-12-31 may be
damaged beyond repair: compress the data again.

### SZ3-D016: Side information of several arrays in one stream is refused
- Reason: safety
- Output: none
- Upstream: accepted, if one object compressed several arrays before `save`
- Here: `load` gives an error, as there are more coefficients or predictor selections than blocks

The limit protects from damaged streams (SZ3-B004). It only concerns those who use the predictors directly: the API and
the tools write one array per stream.
