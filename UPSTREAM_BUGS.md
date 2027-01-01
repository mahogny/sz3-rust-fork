# Bugs in SZ3

- Format: 1
- Upstream: SZ3 3.4.0, commit 36430a96a491484f1774ec3e256d9573cc35e410
- Audited: 2027-01-01, 16 rounds
- Not covered: the ParaView reader, which is not ported, big-endian and 32-bit targets

### SZ3-B001: ALGO_LORENZO_REG writes streams that cannot be decompressed
- Type: logic
- Effect: false-success
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/predictor/ComposedPredictor.hpp:26-41, precompress
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

A predictor that declines a block gets the error `DBL_MAX`. When the summed error of the valid predictors is infinite,
the declined one is the minimum, `precompress` returns false and no selection is recorded. The decoder reads one
selection for every block and runs out. The same happens when all predictors decline.

Reproduction: any block one value thick (regression declines it) with an infinity, or finite values whose difference
overflows. For example `float` data of shape 7x7x7, ABS 1e-3, smooth, with the last value infinite; or the last two
values -3e38 and 3e38; or finite data with a bound near the largest `float`, whose noise estimate overflows. Compression
succeeds; decompression fails with "ran out of predictor selections while decompressing". The default algorithm is not
affected.

3.3.2 does the same. It sometimes reads such data itself, past the end of the selections; the port and 3.4.0 refuse it.

Suggested fix: take the minimum among the valid predictors only, and record a selection when all decline. The bytes of
streams that can be decompressed today do not change, except with bounds or values near the largest one of the type,
where data now stored losslessly may be coded. The original decompresses the streams the port writes.

### SZ3-B002: mdz reads past the end of short trajectories
- Type: memory (CWE-125)
- Effect: memory-read
- Trigger: default
- Severity: medium
- Security: possible
- Evidence: sanitizer
- Location: tools/mdz/include/mdz.hpp:241
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The sample used to choose a compressor starts at the middle of the batch and is always 10 frames long if the batch is
longer than 10. With 11 to 18 frames and default options it runs past the end of the data, and so it does with any
batch size above 10 if fewer frames are left. A bounds check in the same file is commented out.

Reproduction: `mdz short.f32 -2 15 300 -a 1e-3` with 15 x 300 floats, built with AddressSanitizer: heap-buffer-overflow,
a read of 12000 bytes. Without it the choice of compressor depends on unrelated memory.

Suggested fix: limit the sample to the frames that are left.

### SZ3-B003: The HDF5 filter accepts a chunk with another number of values than the dataset's chunks
- Type: validation (CWE-125)
- Effect: memory-read
- Trigger: malformed-file
- Severity: medium
- Security: possible
- Evidence: reproduced
- Location: tools/H5Z-SZ3/src/H5Z_SZ3.cpp:240, process_data
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The filter returns however many values the stream holds. HDF5 then copies a full chunk from the shorter buffer.

Reproduction: a dataset with chunks of 30 million floats, whose chunk is a valid SZ3 stream of 1000 floats. Reading it
crashes the process (SIGBUS) in h5py on macOS. A stream of more values than the chunk is decompressed in full first:
1700 bytes that hold 400 million zeros take 3.3 GB for a chunk of 1000 floats.

Suggested fix: before decompressing, compare the stream's configuration with the dimensions and data type in `cd_values`
when they are given.

### SZ3-B004: Small streams can claim any number of bins
- Type: resource (CWE-400)
- Effect: resource-exhaustion
- Trigger: malformed-file
- Severity: medium
- Security: possible
- Evidence: reproduced
- Location: include/SZ3/compressor/SZGenericCompressor.hpp, decompress; include/SZ3/predictor/ComposedPredictor.hpp:89, load
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The counts of bins, predictor selections and regression coefficients come from the stream and are not compared with the
number of elements. A code table with a single symbol takes no payload, so nothing else limits them.

The number of symbols in the code table is not compared with them either. Tables of equal bits compress very well: an
ALGO_NOPRED stream of 901 bytes for 4 MB of values takes 1.4 GB.

Reproduction: an ALGO_NOPRED stream of 97 bytes for 63x31 values, with the bin count overwritten by a huge number, did
not finish in 10 seconds. The same limit is missing for the selection count (source only).

Suggested fix: refuse more bins than elements, more selections than blocks, and more symbols than bins.

### SZ3-B005: A block size of 0 never ends
- Type: validation (CWE-835)
- Effect: hang
- Trigger: malformed-file
- Severity: medium
- Security: possible
- Evidence: reproduced
- Location: include/SZ3/decomposition/BlockwiseDecomposition.hpp:60, decompress; :35, compress
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The block size is read from the stream's configuration and the iterator advances by it. With 0 it stays at the first
block, with a single predictor. Compressing with ALGO_LORENZO_REG and `BlockSize = 0` hangs too.

Suggested fix: refuse block sizes below 1.

### SZ3-B006: mdz aborts on constant data with a relative bound
- Type: numeric
- Effect: crash
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/quantizer/LinearQuantizer.hpp:31; tools/mdz/include/mdz.hpp
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The absolute bound is the relative one times a value range of 0, and the quantizer asserts that it is not 0.

Reproduction: `mdz const.f32 -2 20 300 -r 1e-3` with 20 x 300 equal floats: "Assertion failed: (eb != 0)".

### SZ3-B007: InterpolationBeta below 1 exceeds the error bound
- Type: numeric
- Effect: wrong-result
- Trigger: invalid-option
- Severity: low
- Security: no
- Evidence: reproduced
- Location: include/SZ3/decomposition/InterpolationDecomposition.hpp:67 and :129
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The bound of a level is `eb / min(alpha^(level - 1), beta)`, so a beta of 0.5 doubles it.

Reproduction: ALGO_INTERP, 40x40x40, ABS 1e-3, alpha 1.25, beta 0.5: the largest error is 2.0e-3, without a warning.
Negative values, which SZ3 also accepts, are as meaningless.

Suggested fix: refuse a beta below 1 when alpha is at least 1.

### SZ3-B008: mdz indexes its compressor names with an unchecked method number
- Type: validation (CWE-129)
- Effect: memory-read
- Trigger: invalid-option
- Severity: low
- Security: no
- Evidence: sanitizer
- Location: tools/mdz/include/mdz.hpp:441
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

`mdz file -2 20 300 -a 1e-3 0 -2` reads outside of the array: "index -2 out of bounds for type 'const char *[5]'".

### SZ3-B009: The Huffman encoder overruns its buffer if given other bins than it counted
- Type: memory (CWE-787)
- Effect: memory-write
- Trigger: api
- Severity: medium
- Security: no
- Evidence: sanitizer
- Location: include/SZ3/encoder/HuffmanEncoder.hpp:133, encode
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

`encode` compares the number of bits with what `preprocess_encode` counted only after writing them. The same symbols in
other proportions can take more. A symbol that was not counted has a code of length 0 and is dropped without an error if
the total still matches: counted `0 0 1 3`, encoded `0 0 1 1 2`. SZ3 itself always passes the same bins to both.

### SZ3-B010: Signed overflow while decompressing damaged BioMD streams
- Type: portability (CWE-190)
- Effect: none
- Trigger: malformed-file
- Severity: low
- Security: no
- Evidence: reproduced
- Location: include/SZ3/decomposition/SZBioMDDecomposition.hpp:388, get_sphere
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

Coordinates of a damaged stream are summed in signed integers, which is undefined when they overflow. A few such streams
decode to other values than with `-fwrapv`. The result has no meaning either way.

### SZ3-B011: Compressed bytes depend on the compiler on ARM
- Type: portability
- Effect: none
- Trigger: default
- Severity: low
- Security: no
- Evidence: reproduced
- Location: include/SZ3/api/impl/SZImpl.hpp:14; include/SZ3/utils/Statistic.hpp, computeABSErrBoundFromPSNR
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

`#pragma float_control(precise, on)` lets clang fuse multiplications and additions, even with `-ffp-contract=off`. On
ARM, regression coefficients then differ in the last bits from those on x86-64 without FMA. All streams of 3.4.0
decompress within the bound everywhere (except for SZ3-B037; for those of 3.3.2 see SZ3-B034), but the same input does
not give the same bytes. Seen in 6 of 692 test cases. The absolute bound for a PSNR can differ the same way, and with
it the bytes of any data: always for some values of the PSNR, such as 20, and not for 40, 60 and 80.

### SZ3-B012: mdz sorts data that may hold NaN
- Type: portability
- Effect: none
- Trigger: rare-valid-input
- Severity: low
- Security: no
- Evidence: read
- Location: include/SZ3/utils/KmeansUtil.hpp:153
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

`<` is not a strict weak ordering when NaN is among the values, which makes `std::sort` undefined.

### SZ3-B013: Integer data exceeds error bounds of 2^47 and above by one
- Type: numeric
- Effect: wrong-result
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/api/impl/SZImpl.hpp:37
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

Integers are coded as `double` within `floor(bound) + 0.49`, so that rounding the result stays within the bound. From
2^47 to 2^52 that sum rounds to `floor(bound) + 0.5`, and a value that far off is rounded away.

Reproduction: 1000 `int64_t` values `(i % 8) * 2^45 + (i % 7 == 0)`, ABS 2^47, ALGO_LORENZO_REG: the largest error is
2^47 + 1. A relative bound on data with a range of about 9e15 does the same with the default algorithm.

Bounds from 2^53 are exceeded by one in the port too: the difference of two values is then rounded itself.

Suggested fix: use the largest `double` below `floor(bound) + 0.5` where the sum reaches it.

### SZ3-B014: The stride of interpolation levels above 32 is computed in 32 bits
- Type: integer (CWE-787)
- Effect: memory-write
- Trigger: rare-valid-input
- Severity: high
- Security: no
- Evidence: sanitizer
- Location: include/SZ3/decomposition/InterpolationDecomposition.hpp:73 and :136
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

`size_t stride = 1U << (level - 1)` shifts an `unsigned int`, which is undefined from level 33. That takes a dimension
above 2^32 and an `interpAnchorStride` of 0. The processor drops the high bits of the count, so level 33 gives a
stride of 1 instead of 2^32, points are visited again, and more bins are written than the buffer holds.

Data of that size was not tried. With the shift reduced to 12 levels to imitate it, 5000 values give a
heap-buffer-overflow, a write, at line 158.

Suggested fix: `size_t(1) << (level - 1)`.

### SZ3-B015: Dimensions of 1 in a stream multiply the memory to decompress it
- Type: resource (CWE-400)
- Effect: resource-exhaustion
- Trigger: malformed-file
- Severity: medium
- Security: possible
- Evidence: reproduced
- Location: include/SZ3/utils/Config.hpp, load
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

`setDims` drops dimensions of 1, but `load` accepts them. ALGO_LORENZO_REG pads every dimension by 2, so each of them
triples the padded grid.

Reproduction: a stream of 110 bytes with dimensions {2^26, 1, 1, 1} holds 256 MB of `float`; `sz3 -x` takes 7.8 GB.

Suggested fix: refuse a dimension of 1 among others when loading.

### SZ3-B016: sz3 copies paths into buffers of 1024 bytes
- Type: memory (CWE-121)
- Effect: memory-write
- Trigger: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/sz3/sz3.cpp:170 and :195
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The paths given with `-z` and `-o` are copied with `strcpy`. Paths can be longer on Linux.

Reproduction: `sz3 -f -1 8192 -i in.f32 -z <1200 characters> -M ABS 1e-3` aborts.

Suggested fix: use `std::string`.

### SZ3-B017: sz3 reports success when it cannot write its output
- Type: error-handling (CWE-252)
- Effect: false-success
- Trigger: environment
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/utils/FileUtil.hpp:59, writefile
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

Neither opening nor writing the file is checked.

Reproduction: `sz3 -f -1 8192 -i in.f32 -z /nonexist/z -M ABS 1e-3` prints the compression ratio and exits with 0.

### SZ3-B018: sz3 crashes when asked to decompress without a compressed file
- Type: validation (CWE-476)
- Effect: crash
- Trigger: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/sz3/sz3.cpp, main
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

`sz3 -f -1 8192 -i in.f32 -M ABS 1e-3 -z -x`, with the default names, writes `in.f32.sz`, passes a null path on and ends
with a segmentation fault. So does `-x` without `-z`.

### SZ3-B019: mdz accepts files shorter than the given dimensions
- Type: validation
- Effect: false-success
- Trigger: malformed-file
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/mdz/mdz.cpp:63
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The number of values read is not compared with the dimensions. `mdz in.f32 -2 20 600 -a 1e-3` on a file of 8192 floats
exits with 0 and reports a ratio and errors for 12000 values.

### SZ3-B020: The HDF5 filter cannot read what SZ3 3.3.2 stored for types it did not support
- Type: logic
- Effect: rejects-valid
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/H5Z-SZ3/src/H5Z_SZ3.cpp:293, H5Z_filter_sz3_impl
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

For types that are neither integer nor floating point, such as h5py's `bool`, the 3.3.2 filter left the element count in
`cd_values` as it was, 0 or 1 if they come from its `cdvalueHelper`, and stored all chunks raw. Only
raw chunks of less than 160 bytes are recognized.

Reproduction: a file made by hand after the 3.3.2 source: `bool`, chunks of 1000. "chunk is not in a data format this
SZ3 reads". Files written by the 3.3.2 filter itself behave the same.

Suggested fix: pass chunks without SZ3's magic number through when `cd_values` are in 3.3.2's layout and hold fewer than
20 elements.

### SZ3-B021: mdz overflows an int when counting levels of data with outliers
- Type: portability (CWE-190)
- Effect: none
- Trigger: rare-valid-input
- Severity: low
- Security: no
- Evidence: read
- Location: include/SZ3/utils/KmeansUtil.hpp:364, get_cluster, and include/SZ3/compressor/specialized/SZExaaltCompressor.hpp
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The distance of the largest value from the first level, in levels, is converted to `int` and incremented. An infinite
value, or one like 1e30 that the sample missed, exceeds it.

### SZ3-B022: The mdz functions do not compare the dimensions with the element count
- Type: validation (CWE-787)
- Effect: memory-write
- Trigger: api
- Severity: medium
- Security: no
- Evidence: sanitizer
- Location: tools/mdz/include/mdz.hpp:484, MDZ_Compress
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The 3-D version sizes a buffer by `num` and fills it by the dimensions. A `Config` with dimensions {30, 300, 3} whose
`num` was set to 100 by hand: heap-buffer-overflow, a write. The command line tool always sets both.

### SZ3-B023: Integers compressed by SZ3 3.3.2 decompress to wrong values
- Type: validation
- Effect: wrong-result
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/api/impl/SZImpl.hpp, SZ_decompress_impl
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

3.3.2 coded integers in their own type, 3.4.0 codes them as floating point. The changelog says that older integer data
decompresses only with older versions, but nothing refuses it. Lossless data is affected too.

Reproduction: `int64_t` datasets written by the 3.3.2 HDF5 filter with default settings and read by the current one:
errors of 89 to 231 on values from 10 to 90, without a message. Smaller types mostly fail with an error about damaged
data.

Suggested fix: refuse integers in data versions before 3.4.0, except lossless data, which can be copied.

### SZ3-B024: The HDF5 filter passes on damaged chunks of less than 160 bytes
- Type: validation (CWE-125)
- Effect: memory-read
- Trigger: malformed-file
- Severity: medium
- Security: possible
- Evidence: reproduced
- Location: tools/H5Z-SZ3/src/H5Z_SZ3.cpp:293, H5Z_filter_sz3_impl
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

A chunk without SZ3's magic number is taken for one that 3.3.2 stored raw if it is short. 3.3.2 did so only for chunks
of fewer than 20 elements, which `cd_values` tell.

Reproduction: 100 bytes of value 1 as the chunk of a dataset with chunks of 30 million floats: h5py crashes (SIGBUS).
Valid chunks can be this short: with one bit of the magic number flipped, the chunk of 1 million zeros is read as
garbage without an error.

Suggested fix: pass a chunk through only if `cd_values` are in 3.3.2's layout and give fewer than 20 elements.

### SZ3-B025: The HDF5 filter reads chunks made by the library as float
- Type: validation
- Effect: wrong-result
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/H5Z-SZ3/src/H5Z_SZ3.cpp:316, H5Z_filter_sz3_impl
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The type comes from the chunk, but only the filter stores it there. In streams of the library, `sz3` and pysz it is
always 0, `float`.

Reproduction: compress `int32` values with pysz, store the result with h5py's `write_direct_chunk` and read it: the bits
of floats, without an error.

Suggested fix: take the type from `cd_values`.

### SZ3-B026: mdz aborts on few atoms or small batches
- Type: error-handling (CWE-248)
- Effect: crash
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/mdz/include/mdz.hpp, MDZ_Compress
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The output may take twice the size of the data. A sample of 10 frames of so few atoms needs more for its code tables,
and the `std::length_error` is not caught.

Reproduction: a random walk of 10000 frames of 3 atoms: `mdz walk.f32 -3 10000 3 3 -r 1e-3`; or 2 frames of 24 atoms
with `-r 1e-6 1 4`.

The port reports a slightly better ratio than SZ3 for some tiny data, as zstd uses the larger buffer.

Suggested fix: add a constant to the size.

### SZ3-B027: The error statistics of integers overflow
- Type: integer (CWE-190)
- Effect: wrong-result
- Trigger: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/utils/Statistic.hpp:98, verify
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

Values are squared in their own type, which overflows `int32_t` above 46340. `sz3 -I 32 -a` on values up to 130000
prints `normErr_norm = 0.000166`; it is 0.000104. `float` data around 1e20 has the same problem. Differences of
`int32_t` values, and with them the maximum error, can overflow too.

Suggested fix: convert to `double` first.

### SZ3-B028: sz3 deletes its output if that is named like its temporary file
- Type: logic
- Effect: false-success
- Trigger: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/sz3/sz3.cpp:416-420 and :530
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

With `-i in -o out` the compressed data goes to `in.sz.tmp`, which is removed at the end. `-o in.sz.tmp` is reported as
written, and gone.

Suggested fix: refuse that name.

### SZ3-B029: The time series decomposition reads before its buffer
- Type: memory (CWE-125)
- Effect: memory-read
- Trigger: api
- Severity: medium
- Security: no
- Evidence: sanitizer
- Location: include/SZ3/decomposition/TimeSeriesDecomposition.hpp:55 and :104
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The first frame is padded for the predictor, but not for the Lorenzo predictor used where that declines a block.

Reproduction: regression as the only predictor, 5 x 10 `double`, block size 1, no reference frame:
heap-buffer-overflow, a read of 8 bytes. `mdz` does not use such a configuration.

Suggested fix: pad for both, as `BlockwiseDecomposition` does.

### SZ3-B030: OpenMP streams of development versions decompress to scrambled BioMD data
- Type: validation
- Effect: wrong-result
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/api/impl/SZImplOMP.hpp:224, SZ_decompress_OMP
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

Until pull request 182, before 3.4.0 was released, 3-D data was split along the frames, now along the atoms. The data
version is the same, and only the number of values in a chunk is checked. No release writes such streams.

Reproduction: 8 x 2000 x 3 `float` compressed with 4 threads by an OpenMP build of tag `pysz-v1.1.0`.

Suggested fix: compare the dimensions of a chunk with those of its share.

### SZ3-B031: Data of SZ3 3.3.2 predicted by regression alone decompresses to wrong values
- Type: logic
- Effect: wrong-result
- Trigger: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/decomposition/BlockwiseDecomposition.hpp, decompress
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

Blocks one value thick are predicted by the first-order Lorenzo predictor instead. 3.3.2 did not pad the grid for it,
so at the start of a row it used the end of the one before. 3.4.0 pads, for 3.3.2's data too, and finds zeros there.

Reproduction: 97 x 200 `float`, `500 + 20 sin(.05 x) cos(.03 y)` with noise of 0.01, compressed by 3.3.2 with
ALGO_LORENZO_REG, `Lorenzo = No`, `Lorenzo2ndOrder = No`, `Regression = Yes`, ABS 1e-2. 3.4.0 decompresses it with
errors of 0.11 in the last row, and no message.

3.3.2 has a bug of its own here. Most 3-D and 4-D data with such blocks was predicted from values that are not yet
decompressed when needed, and cannot be read by any version. Where the last dimension leaves a block one value thick,
or the second of three, values were predicted from the memory before the data. That can be read back only where the
memory holds the same as when compressing: for 12 x 13 x 2000 `float` it does not, nor for 9 of 240 random 2-D
shapes. The stream does not tell, so the port refuses all data of both kinds, including what 3.3.2 happens to read.

Suggested fix: do not pad for data before 3.4.0, and refuse blocks that depend on later ones or on memory before the
data.

### SZ3-B032: The HDF5 filter returns compressed chunks as values if the dataset has no filter settings
- Type: validation (CWE-125)
- Effect: memory-read
- Trigger: rare-valid-input
- Severity: medium
- Security: possible
- Evidence: reproduced
- Location: tools/H5Z-SZ3/src/H5Z_SZ3.cpp:276, H5Z_filter_sz3_impl
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

Without `cd_values` every chunk is taken for data that is stored raw, such as strings. HDF5 stores none if a dataset is
created without options where the filter is not installed. Chunks compressed by the library and added with
`write_direct_chunk` are then read as they are: garbage, without an error, and HDF5 reads past them.

Reproduction: such a dataset with one chunk of 30 million floats and a stream of 1000: h5py crashes (SIGBUS).

Suggested fix: refuse a chunk that starts with SZ3's magic number.

### SZ3-B033: HDF5 datasets created from the list of another type lose their data
- Type: logic
- Effect: wrong-result
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/H5Z-SZ3/src/H5Z_SZ3.cpp, H5Z_filter_sz3_impl
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: reproduced

The filter compresses with the type in `cd_values`, which `set_local` sets when a dataset is created. HDF5 1.14 does not
load plugins at that point, and skips an optional filter it has not loaded. The settings are then those of the
dataset the list came from. If a chunk has as many bytes, it is compressed as the wrong type.

Reproduction: in a new process, open a file with an SZ3 dataset `a` of `float`, chunks of 1000, made by h5py. Create an
`int32` dataset with `dcpl=a.id.get_create_plist()`, read from `a`, which loads the plugin, and write 0 to 2999 to the
new one. They read back with errors up to 2999, and no message.

The port does the same: the filter is given only `cd_values`, and cannot tell. Loading it first avoids it, in h5py with
`h5py.h5z.filter_avail(32024)`.

Suggested fix: document it; HDF5 would have to load the plugin or refuse.

### SZ3-B034: Data of SZ3 3.3.2 from builds with fused multiply-adds decompresses far outside the error bound
- Type: portability
- Effect: wrong-result
- Trigger: default
- Severity: high
- Security: no
- Evidence: reproduced
- Location: include/SZ3/quantizer/LinearQuantizer.hpp, recover; also the regression predictor and interpolators
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: partial

Compilers may fuse `a * b + c` into one operation that rounds once: clang does by default on ARM, such as Apple
Silicon, GCC and clang do with `-march=native` on x86. SZ3 3.3.2 did not prevent it, so its predictions differ
slightly from those of other builds, and the differences add up. 3.4.0 does not fuse these (but see SZ3-B037), and
cannot read the data of such a 3.3.2. The commit that changed it (9d46d94) says so, but the program gives no error.

Reproduction: 1000 x 1000 `float`, `300 + 20 sin(.01 x) + 10 cos(.013 y)` with noise of 0.01, compressed on an Apple
Silicon Mac by 3.3.2 with default options, ABS 1e-4. 3.3.2 decompresses it within the bound, 3.4.0 with errors of 8.2
times the bound. With ALGO_LORENZO_REG and 1e-3 they reach 1e13 times the bound. `double` data is hardly affected.

The stream does not tell. The port reads such data correctly if told: `Config::fused`, or `SZ3_FUSED=1` in the
environment, also for `sz3`, the HDF5 filter and Python. This matched 3.3.2 built with clang; GCC may fuse in another
order, which was not tried.

Suggested fix: offer such a setting, and warn when decompressing data of 3.3.2.

### SZ3-B035: mdz reports success for data of one dimension without compressing it
- Type: validation
- Effect: false-success
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/mdz/mdz.cpp, main
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

Dimensions of 1 are dropped, and there is no case for the single one that is left. `mdz in.f32 -2 1 5000 -r 1e-3`, a
trajectory of one frame, prints `Compression ratio=inf` and exits with 0. Nothing was compressed.

Suggested fix: refuse it.

### SZ3-B036: pysz crashes when verifying None
- Type: validation (CWE-476)
- Effect: crash
- Trigger: invalid-option
- Severity: low
- Security: no
- Evidence: reproduced
- Location: tools/pysz, sz.verify
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

`sz.verify(None, None)` ends with a segmentation fault.

Suggested fix: declare the arguments `not None`.

### SZ3-B037: Values near the largest float decompress to infinities in a build without fused multiply-adds
- Type: portability
- Effect: wrong-result
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/predictor/LorenzoPredictor.hpp, predict
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The second-order Lorenzo predictor of 3.4.0 is not protected from fused multiply-adds. Its factors are powers of two, so
they matter only where a product overflows: `2 * a - b` is infinite, but not if fused. Clang on ARM fuses by default.
Its streams then count on predictions that other builds do not get. `interp_linear1` is not wholly protected either, but
that only matters for `double` values below 1e-307, where a bound can be exceeded by one rounding step.

Reproduction: 100000 `float`, a random walk in which every fourth run of 2500 values is `-FLT_MAX`, as for missing
data, default options, ABS 1e-3. Compressed by 3.4.0 built with `clang -O3` on an Apple Silicon Mac, and decompressed
by a build with `-ffp-contract=off`: 20112 of the 25000 missing values are wrong, with no message.

Suggested fix: use `nofma` there too, and when decompressing repeat the prediction with `std::fma` where it is not
finite. Other builds code such a value as unpredictable, so this suits the data of all.

### SZ3-B038: sz3 -a reports a perfect result if the output replaces the input
- Type: logic
- Effect: false-success
- Trigger: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/sz3/sz3.cpp, decompress
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The original is read for the comparison after the output is written. With `-i a -o a -a`, or a link to the same file,
the output is compared with itself. `sz3 -f -1 2000000 -i a -o a -M ABS 0.5 -a` prints `Max absolute error = 0` and
`PSNR = inf`; the error is 0.5.

Suggested fix: read the original first.

### SZ3-B039: Copying an HDF5 dataset that was just read writes outside of a buffer
- Type: memory (CWE-787)
- Effect: memory-write
- Trigger: rare-valid-input
- Severity: high
- Security: possible
- Evidence: reproduced
- Location: tools/H5Z-SZ3/src/H5Z_SZ3.cpp, process_data
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

After compressing, the filter gives HDF5 the compressed size as that of its buffer. `H5Ocopy` compresses the chunks that
are in the cache again, and uses that buffer for the next one. HDF5 1.14.6 seems to fit it to the next compressed size,
and then copies a whole uncompressed chunk into it. The filter's buffer is large enough before that, so not all copies
crash. Copying a valid file of someone else suffices.

Reproduction, in h5py: a dataset of 300 x 300 `float`, noise added up along the rows, `chunks=True`, ABS 1e-2. Open
the file again, `d = f['a']; d[...]; f.copy('a', 'cp')`. Crashes 9 of 10 times, in or after `H5D__chunk_copy_cb`, and
never if `*buf_size` is `cmpCap`. Copying by name after opening the file is safe.

The same happens without SZ3 with gzip and fletcher32, of 300 x 300 zeros. That is a bug of HDF5, and the filter cannot
prevent it if another one follows, such as fletcher32, gzip or shuffle. With lzf no crash was seen.

Another bug of HDF5 1.14.6 looks alike: a dataset created where the filter was not installed holds no name of the
filter. `H5Ocopy` with the plugin loaded seems to leave no room for it when copying the settings, and writes it. The
copy cannot be opened, or the program crashes. A filter that does nothing, but has a long name, causes it too.

Suggested fix: set `*buf_size` to `cmpCap`, and return the compressed size.

### SZ3-B040: Relative bounds are exceeded in HDF5 chunks at the edge of a dataset
- Type: logic
- Effect: wrong-result
- Trigger: rare-valid-input
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/H5Z-SZ3/src/H5Z_SZ3.cpp, H5Z_filter_sz3_impl
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: reproduced

HDF5 fills chunks that reach beyond the dataset, or that are not wholly written, with the fill value. The filter takes
the range of the values from the whole chunk, so a REL or PSNR bound becomes that of the fill value.

Reproduction: 150 x 130 `float` of 1000 +- 1 in chunks of 64 x 64, REL 1e-3, so errors up to 0.002 are allowed. They
reach 0.999 in the chunks at the edges with the default fill value of 0, and 1000 with 9.97e36, that of netCDF.

The port does the same: HDF5 does not tell a filter which values are real. An ABS bound, chunks that divide the dataset,
or a fill value of NaN avoid it.

Suggested fix: document it.

### SZ3-B041: OpenMP compression fails for some interpolation directions, depending on the threads
- Type: logic
- Effect: rejects-valid
- Trigger: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/api/impl/SZImplOMP.hpp, SZ_compress_OMP
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

A chunk of one row loses that dimension in `setDims`, but keeps `interpDirection`, an index into the permutations of all
dimensions. If there are fewer for the rest, `InterpolationDecomposition` refuses it.

Reproduction: 10 x 200 x 300 `float`, `sin(.01 i)`, ABS 1e-3, ALGO_INTERP, `interpDirection` 5, OpenMP. With 4 threads
it works, with 8 it throws "direction sequence id is out of range".

Suggested fix: give such chunks the index of the remaining dimensions in the same order. Each stores its own index, so
all versions can read them.

### SZ3-B042: RegressionPredictor cannot decompress what it just compressed
- Type: logic
- Effect: wrong-result
- Trigger: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/predictor/RegressionPredictor.hpp, predecompress_block
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

Only `load` sets the previous coefficients to 0. Without it the first block of a decompression starts with those of the
last block compressed, and all others are off. Other predictors work without `load`. The API and the tools always call
it.

Reproduction: `BlockwiseDecomposition` with it alone, 12 x 12 `float` `100 + .5 x + .25 y`, blocks of 6, bound 1e-3;
`compress`, then `decompress` with the same object. The largest error is 3.75, with no message.

The same happens when one object compresses and decompresses several arrays in turn, or compresses after `load`, with
errors up to 11.25. If the stream loaded holds no coefficients, those of earlier data and their unpredictable values
stay: composed with Lorenzo, errors reach 209.

Suggested fix: keep those of the last block decompressed apart from those of compression, starting with 0. After `load`,
compression has to go on from the last coefficients loaded. `load` should first clear all that is there.

### SZ3-B043: MDZ_Compress takes PSNR, norm and combined bounds for absolute ones
- Type: validation
- Effect: wrong-result
- Trigger: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/mdz/include/mdz.hpp:425, MDZ_Compress
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

It only looks for EB_ABS and EB_REL. With the other modes `absErrorBound` counts as it is, with no message. The `mdz`
program offers just these two, so this concerns those who use the header.

Reproduction: 100 x 300 `float`, `sin(.01 i)`, `absErrorBound` 0.1, `relErrorBound` 1e-5, EB_ABS_AND_REL, batches of
10, method 2. The largest error is 0.09998, and should be 2e-5. EB_PSNR with 100 gives a PSNR of 30.8.

Suggested fix: call `calAbsErrorBound` for each batch, with the size of all data for the norm, or refuse these modes.

### SZ3-B044: sz3 drops the bound given with ABS_OR_REL and uses default bounds without a message
- Type: validation
- Effect: wrong-result
- Trigger: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: tools/sz3/sz3.cpp:448, main
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

The help says that a bound "can be set directly after the error control mode". With ABS_AND_REL and ABS_OR_REL the
number is read and dropped. A mode without any bound is accepted too. The defaults then count: 1e-3 for ABS, and 0 for
the others.

Reproduction: 100000 `float`, a random walk, `-M ABS_OR_REL 1e-5`: the largest error is 1e-3, and the exit code 0. The
same with `-M ABS_OR_REL -R 1e-5`. `-M PSNR` compresses for a PSNR of 0, with errors of 56. `-c sz3.config -A 1e-6`
ignores `-A`, which the help says overwrites the file, as there is no `-M`. `mdz -A 1e-3` takes the bound as relative.
`-i in -z z -o out -A 1e-6` without `-M` decompresses a `z` from before. A file with nothing but `RelErrorBound = 1e-6`
gives ABS 1e-3.

Upstream says that ignoring `-A` and the like without `-M` is by design, and that the help will say so
(https://github.com/szcompressor/SZ3/issues/187, 2026-10-13). The port differs there on purpose. The rest is not reported.

Suggested fix: refuse a number after these two modes, modes whose bounds come neither from an option nor from the
configuration file, and bounds that the mode does not use. Apply `-A`, `-R`, `-S` and `-N` with `-c` and no `-M` too,
and refuse them without either.

### SZ3-B045: Unknown names in a configuration file are ignored
- Type: validation
- Effect: wrong-result
- Trigger: option
- Severity: medium
- Security: no
- Evidence: reproduced
- Location: include/SZ3/utils/Config.hpp, match_enum
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

`match_enum` leaves the value as it was if no name matches. `ErrorBoundMode = VR_REL` with `RelErrorBound = 1e-6` then
compresses with ABS 1e-3, with no message, though `sz3 -M` knows that name. The same goes for misspelt algorithms.
Booleans that are not known, such as `Yes # on`, count as false, and settings outside of their section are ignored, also
those of the first one if the file starts with a byte order mark.

Suggested fix: throw, as for numbers that cannot be read.
