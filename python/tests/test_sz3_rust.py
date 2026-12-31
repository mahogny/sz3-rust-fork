"""Behaviour of the Rust bindings beyond pysz's own tests."""

import numpy as np
import pytest

from pysz import sz, szAlgorithm, szConfig


def test_config_matches_pysz():
    conf = szConfig()
    assert (conf.dims, conf.num_elements) == ((1,), 1)
    conf.setDims(4, 5)
    assert conf.dims == (4, 5)
    conf.openmp = 1
    assert conf.openmp is True


def test_unaligned_array():
    want = np.sin(np.arange(1000, dtype="f4"))
    data = np.frombuffer(b"\0" + want.tobytes(), dtype="u1")[1:].view("f4")
    assert not data.flags.aligned
    z, _ = sz.compress(data, szConfig())
    out, _ = sz.decompress(z, np.float32, data.shape)
    assert np.abs(out - want).max() <= 1e-3


def test_shapes_that_cannot_be_stored():
    with pytest.raises(ValueError):
        sz.compress(np.array(1.0), szConfig())
    conf = szConfig()
    conf.cmprAlgo = szAlgorithm.LOSSLESS
    with pytest.raises(ValueError):
        sz.compress(np.zeros((2, 3, 4, 5, 6), "f4"), conf)
