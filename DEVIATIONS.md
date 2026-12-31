# Deviations from SZ3

- Format: 1
- Upstream: SZ3 3.4.0, commit 36430a96a491484f1774ec3e256d9573cc35e410
- Audited: 2026-12-31, 1 rounds
- Not covered: none known

Streams are byte-identical for the same input, settings and zstd version (1.5.7), except as listed here and for
SZ3-B001 and SZ3-B011.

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

### SZ3-D003: Error bounds that are not numbers are refused
- Reason: safety
- Output: none
- Upstream: `sz3 -M ABS abc` reads the bound as 0 and stores the data losslessly
- Here: an error

### SZ3-D004: A quantbin_cnt of INT_MIN wraps
- Reason: portability
- Output: content
- Upstream: `quantbinCnt = INT_MIN` overflows a signed integer
- Here: wraps, which can give other bytes

### SZ3-D005: HDF5 chunks that do not fit the dataset are refused
- Reason: safety
- Output: none
- Upstream: returns them to HDF5; see SZ3-B003
- Here: an error, also for the raw chunks SZ3 3.3.2 stored for less than 160 bytes

### SZ3-D006: zstd is zstd-pure-rs
- Reason: portability
- Output: none
- Upstream: links the C library, by default the 1.5.6 it bundles
- Here: zstd-pure-rs, which writes the bytes of 1.5.7

With 1.5.6, SZ3's streams can differ by a few bytes. Both read each other's.
