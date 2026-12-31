# HDF5 filter SZ3 (id 32024)

`libhdf5sz3.so`: the SZ3 HDF5 filter plugin, implemented with sz3-rust. Same filter id, cd_values
layout and chunk format as SZ3's H5Z-SZ3, so files written by either read with the other; it also
reads files written by SZ3 3.3.2's filter, except lossy integers, which 3.3.2 coded differently,
`ALGO_NOPRED` and `ALGO_BIOMD`, and some data predicted by regression alone (SZ3-B031).
`H5Pset_sz3` is exported (`include/H5Z_SZ3.h`).

```sh
cargo build --release -p sz3-h5z
mkdir -p plugins && cp target/release/libhdf5sz3.so plugins/   # .dylib on macOS
export HDF5_PLUGIN_PATH=$PWD/plugins
```

Linux and macOS only: on Windows the plugin would have to be linked to an HDF5 library, which the build
does not do.

The plugin calls HDF5 from the process that loads it. In Python, load h5py's HDF5 globally first:

```python
import os, sys
sys.setdlopenflags(os.RTLD_NOW | os.RTLD_GLOBAL)
import h5py
from cdvalueHelper import SZ3          # tests/cdvalueHelper.py, from SZ3
f.create_dataset("x", data=a, chunks=True, compression=32024,
                 compression_opts=tuple(SZ3("ALGO_INTERP_LORENZO", absolute=1e-3).cd_values))
```

If SZ3 3.3.2 wrote the file on ARM, such as an Apple Silicon Mac, or was built with `-march=native`, set `SZ3_FUSED=1`
in the environment to read it. Without, `float` values can be far outside the error bound, and nothing tells
(SZ3-B034).

When creating a dataset from the creation list of another (`dcpl=`), call `h5py.h5z.filter_avail(32024)` first. HDF5
does not load plugins for optional filters at that point, and keeps the settings of the other dataset: if its type
differs, the data can be lost without an error (SZ3-B033).

Also:

- With REL and PSNR bounds, the fill value counts in chunks that reach beyond the dataset or are not wholly written,
  and the error there can be far above the bound (SZ3-B040). Use ABS, chunks that divide the dataset, or a fill value
  of NaN.
- A shuffle, gzip or scaleoffset filter before SZ3 would make it compress rearranged bytes as values. Such datasets are
  refused, unless the algorithm is `ALGO_LOSSLESS`. Files that exist can be read.
- A chunk that is written again is decompressed and compressed once more, and can then exceed the bound. So can the copy
  of a dataset that is open (`H5Ocopy`, `f.copy`).
- Datasets of SZ3 3.3.2 can be changed, but 3.3.2 does not read the new chunks, except those it would store
  uncompressed too: of less than 20 values, or of a type it did not support.
- HDF5 does not load the plugin when writing to an existing dataset. New chunks are then stored uncompressed, or refused
  if the filter is mandatory. Call `h5py.h5z.filter_avail(32024)` first, or read from the dataset.
- HDF5 1.14.6 can crash when copying an open dataset that has fletcher32, gzip or shuffle after SZ3, also with another
  compressor instead of SZ3. Open the file again and copy by name (SZ3-B039).
- HDF5 1.14.6 can crash or lose the copy when copying a dataset that was created where the SZ3 filter was not installed,
  as it does with other filters that have a name. Copy it before the plugin is loaded, or create a new dataset with its
  `dcpl=`.
- SZ3 has no checksum: add fletcher32 after it to detect damaged chunks.
- `h5repack` exits with 0 and writes an uncompressed copy if it cannot load the filter.

`tests/test_h5z.py` checks round trips, SZ3's 3.3.2 fixture, the stored cd_values, and, given C++
SZ3's `sz3` binary, that C++ SZ3 decodes this filter's chunks and this filter reads C++ chunks.
