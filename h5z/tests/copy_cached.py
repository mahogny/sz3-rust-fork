"""Copies datasets whose chunks are in HDF5's cache (SZ3-B039). usage: copy_cached.py <file to write>"""
import os
import sys

sys.setdlopenflags(os.RTLD_NOW | os.RTLD_GLOBAL)
import h5py  # noqa: E402
import numpy as np  # noqa: E402

sys.path.insert(0, os.path.dirname(__file__))
from cdvalueHelper import SZ3  # noqa: E402

for n in (300, 700, 1500):
    v = np.cumsum(np.random.default_rng(1).normal(size=(n, n)), axis=1).astype(np.float32)
    with h5py.File(sys.argv[1], "w") as f:
        f.create_dataset("a", data=v, chunks=True, compression=32024,
                         compression_opts=tuple(SZ3(absolute=1e-2).cd_values))
    with h5py.File(sys.argv[1], "a") as f:
        a = f["a"]
        a[...]
        f.copy("a", "b")
    with h5py.File(sys.argv[1], "r") as f:
        # compressed twice
        assert np.abs(f["b"][...] - v).max() <= 2.01e-2
