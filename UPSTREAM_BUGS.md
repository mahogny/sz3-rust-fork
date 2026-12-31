# Bugs in SZ3

- Format: 1
- Upstream: SZ3 3.4.0, commit 36430a96a491484f1774ec3e256d9573cc35e410
- Audited: 2026-12-31, 1 rounds
- Not covered: the ParaView reader, which is not ported, big-endian and 32-bit targets, data version 3.3.2 streams under mutation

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
values -3e38 and 3e38. Compression succeeds; decompression fails with "ran out of predictor selections while
decompressing". The default algorithm is not affected.

Suggested fix: take the minimum among the valid predictors only, and record a selection when all decline. The bytes of
streams that can be decompressed today do not change. The original decompresses the streams the port writes.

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
longer than 10. With 11 to 18 frames and default options it runs past the end of the data. A bounds check in the same
file is commented out.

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
crashes the process (SIGBUS) in h5py on macOS.

Suggested fix: compare the size with the dimensions and data type in `cd_values` when they are given.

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

The counts of bins and of predictor selections come from the stream and are not compared with the number of elements. A
code table with a single symbol takes no payload, so nothing else limits them.

Reproduction: an ALGO_NOPRED stream of 97 bytes for 63x31 values, with the bin count overwritten by a huge number, did
not finish in 10 seconds. The same limit is missing for the selection count (source only).

Suggested fix: refuse more bins than elements, and more selections than blocks.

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
block. Compressing with `BlockSize = 0` hangs too.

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
- Evidence: read
- Location: include/SZ3/encoder/HuffmanEncoder.hpp, encode
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

`encode` compares the number of bits with what `preprocess_encode` counted only after writing them. The same symbols in
other proportions can take more. SZ3 itself always passes the same bins to both.

### SZ3-B010: Signed overflow while decompressing damaged BioMD streams
- Type: portability (CWE-190)
- Effect: none
- Trigger: malformed-file
- Severity: low
- Security: no
- Evidence: reproduced
- Location: include/SZ3/decomposition/SZBioMDDecomposition.hpp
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
- Location: include/SZ3/api/impl/SZImpl.hpp:14
- Upstream: found in 36430a96a491; latest checked: 36430a96a491 (2026-12-31); reported: no
- Port: fixed

`#pragma float_control(precise, on)` lets clang fuse multiplications and additions, even with `-ffp-contract=off`. On
ARM, regression coefficients then differ in the last bits from those on x86-64 without FMA. All streams decompress
within the bound everywhere, but the same input does not give the same bytes. Seen in 6 of 692 test cases.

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
