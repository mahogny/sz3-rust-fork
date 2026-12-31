"""Behaviour of the Rust bindings beyond pysz's own tests."""

import numpy as np
import pysz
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


def test_module_layout():
    from pysz.sz import sz as cls
    from pysz.sz import szConfig as conf_cls

    assert cls is pysz.sz and conf_cls is szConfig


def test_config_used_as_in_pysz(tmp_path):
    class Mine(szConfig):
        pass

    conf = Mine(3, 4)
    conf.setDims(conf.num_elements // k for k in (2, 3))
    assert conf.dims == (6, 4)
    for value in (300, -1):
        with pytest.raises(OverflowError):
            conf.errorBoundMode = value
    with pytest.raises(TypeError):
        conf.errorBoundMode = "ABS"
    ini = tmp_path / "c.ini"
    ini.write_text("[GlobalSettings]\nAbsErrorBound = x\n")
    with pytest.raises(ValueError):
        conf.loadcfg(str(ini))
    with pytest.raises(RuntimeError):
        conf.loadcfg(str(tmp_path / "missing.ini"))


def test_subclass_with_its_own_init():
    class Mine(szConfig):
        def __init__(self, eb, shape=None):
            super().__init__() if shape is None else super().__init__(shape)
            self.absErrorBound = eb

    assert Mine(1e-2).absErrorBound == 1e-2
    assert Mine(eb=7).dims == (1,)
    assert Mine(1, shape=(3, 4)).dims == (3, 4)
    with pytest.raises(TypeError):
        szConfig(shape=(3, 4))


def test_init_and_overrides_as_in_pysz():
    import copy
    import pickle

    conf = szConfig(3)
    conf.absErrorBound = 0.25
    default = szConfig().absErrorBound
    conf.__init__(5)
    assert conf.dims == (5,) and conf.absErrorBound == default

    class Mine(szConfig):
        seen = None

        def setDims(self, *args):
            self.seen = args
            super().setDims(*args)

        def __getnewargs__(self):
            return ()

    assert Mine(3, 4).seen == (3, 4)
    mine = Mine()
    pysz.sz.compress(np.zeros((6, 7), np.float32), mine)
    assert mine.seen == (6, 7)
    for c in (conf, Mine(3)):
        with pytest.raises(TypeError):
            copy.copy(c)
        for protocol in range(pickle.HIGHEST_PROTOCOL + 1):
            with pytest.raises(TypeError):
                pickle.dumps(c, protocol)


def test_subclass_with_its_own_reduce():
    import copy

    class Copyable(szConfig):
        def __reduce__(self):
            return Copyable, self.dims

    assert copy.copy(Copyable(3, 4)).dims == (3, 4)
    assert copy.deepcopy(Copyable(5)).dims == (5,)


def test_other_than_arrays_is_a_type_error():
    with pytest.raises(TypeError):
        sz.decompress(b"abc", np.float32, (3,))
    with pytest.raises(TypeError):
        sz.verify([1.0], [1.0])
