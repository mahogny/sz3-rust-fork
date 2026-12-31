"""Leaves an HDF5 file open and ends the program in C, so that HDF5's exit handler writes the cached
chunks. The filter then runs after the thread's local data is gone.

usage: exit_open.py <file to write> <values as .npy>
"""
import ctypes
import os
import sys

sys.setdlopenflags(os.RTLD_NOW | os.RTLD_GLOBAL)
import h5py  # noqa: E402
import numpy as np  # noqa: E402

data = np.load(sys.argv[2])
f = h5py.File(sys.argv[1], "w")
h5py.h5z.filter_avail(32024)
for name, flags in [("optional", h5py.h5z.FLAG_OPTIONAL), ("mandatory", h5py.h5z.FLAG_MANDATORY)]:
    plist = h5py.h5p.create(h5py.h5p.DATASET_CREATE)
    plist.set_chunk((100,))
    plist.set_filter(32024, flags)
    space = h5py.h5s.create_simple(data.shape)
    dataset = h5py.h5d.create(f.id, name.encode(), h5py.h5t.NATIVE_FLOAT, space, plist)
    dataset.write(h5py.h5s.ALL, h5py.h5s.ALL, data)
    # The first is written now, so that the filter has run in this thread before the end.
    if name == "optional":
        f.flush()
        dataset.write(h5py.h5s.ALL, h5py.h5s.ALL, data)
ctypes.CDLL(None).exit(0)
