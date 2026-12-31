Test data from SZ3 (https://github.com/szcompressor/SZ3), under tests/data/SZ3-LICENSE.txt:

- testfloat_8_8_128.dat: tools/sz3/testfloat_8_8_128.dat
- streams/3.3.2/: tools/test/streams/3.3.2, written by SZ3 3.3.2

`streams/3.3.2/regression_only.sz`: written by SZ3 3.3.2's `sz3` from the 49x40 floats that
`regression_only_data_of_3_3_2` in `tests/hardening.rs` computes, with regression as the only predictor, ABS 0.01.

`streams/3.3.2/regression_only_3d.sz`: the same settings for 14x13x20 floats, `500 + 20 sin(.3 i) cos(.2 j + .1 k)`
plus noise. 3.3.2
predicted some of them from memory before the data.

`streams/3.3.2/fused_*.sz`: written by SZ3 3.3.2's `sz3` built with clang for ARM, which fuses multiplications and
additions, from the 60x60 floats that `data_of_3_3_2_built_with_fused_multiply_adds` in `tests/hardening.rs` computes, ABS 1e-5.

`streams/3.4.0-fused/lorenzo2_*.sz`: written by SZ3 at 36430a9 built with `clang -O3` for ARM, which fuses multiplications
and additions, from the floats that `overflowing_lorenzo_predictions_of_fused_builds` in `tests/hardening.rs` computes,
with the second-order Lorenzo predictor alone, ABS 1e-3.
