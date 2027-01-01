"""The sz3-rust HDF5 filter in h5py: round trips, SZ3's 3.3.2 fixture, cd_values layout, and chunks
that are SZ3 streams.

usage: HDF5_PLUGIN_PATH=<dir with libhdf5sz3.so> python test_h5z.py [cpp sz3 binary]
With the C++ sz3 CLI given, chunks written by this filter are decoded by C++ SZ3, and a chunk
compressed by C++ SZ3 is read through this filter.
"""
import hashlib
import os
import shutil
import subprocess
import sys
import tempfile

# The plugin resolves HDF5's symbols from the process, so h5py's HDF5 must be loaded globally.
sys.setdlopenflags(os.RTLD_NOW | os.RTLD_GLOBAL)
import h5py  # noqa: E402
import numpy as np  # noqa: E402

sys.path.insert(0, os.path.dirname(__file__))
from cdvalueHelper import SZ3  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
CPP_SZ3 = sys.argv[1] if len(sys.argv) > 1 else None
failures = []


def check(name, cond, detail=""):
    print(("PASS  " if cond else "FAIL  ") + name + ("" if cond else f"  {detail}"))
    if not cond:
        failures.append(name)


def field(shape, dtype, scale=1.0):
    g = np.meshgrid(*[np.linspace(0, 1, s) for s in shape], indexing="ij")
    f = sum(np.sin((3 + k) * np.pi * x) for k, x in enumerate(g)) + np.random.default_rng(1).normal(0, 0.01, shape)
    return (f * scale).astype(dtype)


def limits(t):
    """The least and largest integer that SZ3 takes: doubles hold no larger ones exactly."""
    return max(np.iinfo(t).min, 1 - 2**53), min(np.iinfo(t).max, 2**53 - 1)


def main():
    check("filter-available", h5py.h5z.filter_avail(32024))
    tmp = tempfile.mkdtemp()
    path = os.path.join(tmp, "t.h5")
    cases = [
        ("f32-interp-lorenzo", field((40, 50, 60), np.float32), (20, 50, 60), "ALGO_INTERP_LORENZO", 1e-3),
        ("f64-lorenzo-reg", field((300, 400), np.float64), (100, 400), "ALGO_LORENZO_REG", 1e-6),
        ("i32-interp", field((100, 120), np.int32, 1000), (100, 120), "ALGO_INTERP", 2.0),
        ("f32-1d-tiny-chunks", field((1000,), np.float32), (7,), "ALGO_INTERP_LORENZO", 1e-3),
    ]
    with h5py.File(path, "w") as f:
        for name, data, chunks, algo, eb in cases:
            f.create_dataset(name, data=data, chunks=chunks, compression=32024,
                             compression_opts=tuple(SZ3(algo, absolute=eb).cd_values))
        # no cd_values: the defaults (ALGO_INTERP_LORENZO, ABS 1e-3)
        f.create_dataset("defaults", data=field((64, 64), np.float32), chunks=(32, 64), compression=32024)
    with h5py.File(path, "r") as f:
        for name, data, chunks, algo, eb in cases:
            out = f[name][...]
            err = np.max(np.abs(out.astype(np.float64) - data.astype(np.float64)))
            check(f"round-trip-{name}", err <= eb, f"max error {err} > {eb}")
            raw = data.nbytes
            stored = f[name].id.get_storage_size()
            check(f"compresses-{name}", stored < raw or name.endswith("tiny-chunks"), f"{stored} >= {raw}")
        err = np.max(np.abs(f["defaults"][...] - field((64, 64), np.float32)))
        check("default-cd-values", err <= 1e-3, f"max error {err}")
        # set_local stores [data version, Config] in cd_values
        cd = f["f32-interp-lorenzo"].id.get_create_plist().get_filter(0)[2]  # (code, flags, values, name)
        check("cd-values-carry-data-version", cd[0] == (3 << 24 | 4 << 16), f"cd_values[0] = {cd[0]:#x}")
        ds = f["f32-interp-lorenzo"]
        chunk = ds.id.read_direct_chunk((0, 0, 0))[1]
    check("chunk-is-sz3-stream", chunk[:4] == (0xF342F310).to_bytes(4, "little"))

    # all types: values at their limits, and SZ3's number of the type in the settings
    types = ("f4", "f8", "u1", "i1", "u2", "i2", "u4", "i4", "u8", "i8")
    with h5py.File(os.path.join(tmp, "types.h5"), "w") as f:
        for t in types:
            v = np.abs(field((50, 60), "f8", 40)).astype("i1").astype(t)
            if t[0] != "f":
                v[0, :2] = limits(t)
            for algo in "ALGO_INTERP_LORENZO", "ALGO_LOSSLESS":
                f.create_dataset(t + algo, data=v, chunks=(25, 60), compression=32024,
                                 compression_opts=tuple(SZ3(algo, absolute=1).cd_values))
    with h5py.File(os.path.join(tmp, "types.h5"), "r") as f:
        base = f["f4ALGO_INTERP_LORENZO"].id.get_create_plist().get_filter(0)[2]
        for number, t in enumerate(types):
            v = np.abs(field((50, 60), "f8", 40)).astype("i1").astype(t)
            if t[0] != "f":
                v[0, :2] = limits(t)
            lossy, exact = f[t + "ALGO_INTERP_LORENZO"], f[t + "ALGO_LOSSLESS"][...]
            got = lossy[...]
            # without overflow: the larger minus the smaller
            worst = (np.maximum(got, v).astype("O") - np.minimum(got, v).astype("O")).max()
            _, flags, cd, _ = lossy.id.get_create_plist().get_filter(0)
            other = [a ^ b for a, b in zip(cd, base) if a != b]
            # not left raw
            coded = [f[t + a].id.get_chunk_info(0).filter_mask == 0 for a in ("ALGO_INTERP_LORENZO", "ALGO_LOSSLESS")]
            named = other == [] if number == 0 else len(other) == 1 and other[0] in [number << s for s in (0, 8, 16, 24)]
            check(f"type-{t}", worst <= 1 and np.array_equal(exact, v) and named and flags == 1 and coded == [True, True],
                  f"error {worst}, settings differ by {other}, flags {flags}, coded {coded}")

    # SZ3's fixture, written by the 3.3.2 filter
    with h5py.File(os.path.join(HERE, "data", "sz3_data_3.3.2.h5"), "r") as f:
        # as 3.3.2 and C++ 3.4.0 read it
        digest = hashlib.sha256(f["ds"][...].tobytes()).hexdigest()
        ok = digest.startswith("9344cbde7be0dc41") or os.environ.get("SZ3_FUSED") == "1"
        check("previous-data-version-reads-back", ok, digest)

    # a mandatory filter on a type 3.3.2 stored raw: change it, and copy it from the cache
    old = os.path.join(tmp, "old.h5")
    shutil.copy(os.path.join(HERE, "data", "bool_3.3.2.h5"), old)
    v = np.arange(1000) % 3 == 0
    with h5py.File(old, "a") as f:
        ok = np.array_equal(f["a"][...], v)
        f["a"][0] = v[0] = False
        f.copy("a", "b")
    with h5py.File(old, "r") as f:
        check("raw-chunks-of-3.3.2-can-be-changed", ok and all(np.array_equal(f[k][...], v) for k in "ab"))

    # the same with the settings of 3.3.2's C++ cdvalueHelper, which count one value
    helper = os.path.join(tmp, "helper.h5")
    shutil.copy(os.path.join(HERE, "data", "bool_3.3.2_helper.h5"), helper)
    w = np.arange(1000) % 3 == 0
    # in a process of its own: HDF5 crashes after a mandatory filter failed
    change = """if 1:
        import os, sys
        sys.setdlopenflags(os.RTLD_NOW | os.RTLD_GLOBAL)
        import h5py
        h5py.h5z.filter_avail(32024)
        with h5py.File(sys.argv[1], "a") as f:
            for k in "cs":
                f[k][0] = False
                f.copy(k, k + "2")
        """
    r = subprocess.run([sys.executable, "-c", change, helper], capture_output=True, text=True)
    w[0] = False
    ok = r.returncode == 0
    if ok:
        with h5py.File(helper, "r") as f:
            ok = all(np.array_equal(f[k][...], w) for k in ("c", "s", "c2", "s2"))
    check("raw-chunks-of-3.3.2-helper-can-be-changed", ok, f"exit code {r.returncode} {r.stderr[-300:]}")

    # an optional one: HDF5 has to mark the raw chunks, or SZ3's filter could not read them
    # created without the plugin, so that the settings of 3.3.2 stay
    make = """if 1:
        import h5py, sys
        with h5py.File(sys.argv[1], "a") as f:
            plist = f["a"].id.get_create_plist()
            cd = plist.get_filter(0)[2]
            plist.remove_filter(32024)
            plist.set_filter(32024, h5py.h5z.FLAG_OPTIONAL, cd)
            h5py.h5d.create(f.id, b"o", f["a"].id.get_type(), f["a"].id.get_space(), dcpl=plist)
        """
    env = {k: x for k, x in os.environ.items() if k != "HDF5_PLUGIN_PATH"}
    subprocess.run([sys.executable, "-c", make, old], env=env, check=True)
    with h5py.File(old, "a") as f:
        f["o"][...] = v
    with h5py.File(old, "r") as f:
        masks = [f["o"].id.get_chunk_info(i).filter_mask for i in range(f["o"].id.get_num_chunks())]
        check("optional-filter-marks-raw-chunks", np.array_equal(f["o"][...], v) and set(masks) == {1}, f"masks {masks}")

    # the filter twice, the second without settings, as h5py makes it
    with h5py.File(os.path.join(tmp, "twice.h5"), "w") as f:
        v = field((40, 50), np.float32)
        a = f.create_dataset("a", data=v, chunks=(20, 50), compression=32024,
                             compression_opts=tuple(SZ3(absolute=1e-3).cd_values))
        f.create_dataset("b", data=v, dcpl=a.id.get_create_plist(), compression=32024)
        # a mandatory one cannot be left out
        plist = a.id.get_create_plist()
        plist.set_filter(32024, h5py.h5z.FLAG_MANDATORY, ())
        try:
            f.create_dataset("d", data=v, dcpl=plist)
            refused = False
        except (ValueError, OSError, RuntimeError):
            refused = True
        check("mandatory-filter-set-twice-is-refused", refused and "d" not in f)
        def refused(**kw):
            try:
                f.create_dataset("d", data=v, chunks=(20, 50), compression=32024, **kw)
                return False
            except (ValueError, OSError, RuntimeError):
                return "d" not in f
        opts = tuple(SZ3(absolute=1e-4).cd_values)
        check("other-settings-refused", refused(dcpl=a.id.get_create_plist(), compression_opts=opts))
        for number in 6, 200:
            cd = list(opts)
            cd[3] = cd[3] & 0xffffff | number << 24
            check(f"algorithm-{number}-refused", refused(compression_opts=tuple(cd)))
        check("shuffle-before-sz3-refused", refused(shuffle=True, compression_opts=opts))
        check("scaleoffset-before-sz3-refused", refused(scaleoffset=3, compression_opts=opts))
        f.create_dataset("e", data=v, chunks=(20, 50), compression=32024, shuffle=True,
                         compression_opts=tuple(SZ3("ALGO_LOSSLESS", absolute=1e-4).cd_values))
        f.create_dataset("g", data=v, chunks=(20, 50), compression=32024, fletcher32=True, compression_opts=opts)
        f.create_dataset("c", data=v, dcpl=a.id.get_create_plist())
    # opened again: before, the values would come from HDF5's cache and not through the filter
    with h5py.File(os.path.join(tmp, "twice.h5"), "r") as f:
        def lossy(k):
            return 0 < np.abs(f[k][...] - v).max() <= 1e-3 and f[k].id.get_storage_size() < v.nbytes
        check("filter-set-twice", lossy("b"))
        check("lossless-with-shuffle", np.array_equal(f["e"][...], v))
        check("creation-list-reused", lossy("c"))

    # chunks that HDF5 writes when the program ends
    values, left = field((3000,), np.float32), os.path.join(tmp, "left_open.h5")
    np.save(os.path.join(tmp, "values.npy"), values)
    r = subprocess.run([sys.executable, os.path.join(HERE, "exit_open.py"), left, os.path.join(tmp, "values.npy")],
                       capture_output=True, text=True)
    check("exit-with-open-file", r.returncode == 0 and "panicked" not in r.stderr, r.stderr[:300])
    with h5py.File(left, "r") as f:
        for name in ["optional", "mandatory"]:
            err = np.max(np.abs(f[name][...] - values))
            check(f"exit-with-open-file-{name}", 0 < err <= 1e-3, f"max error {err}")

    # copying cached chunks, which once wrote outside of the filter's buffer; in a process that may crash
    r = subprocess.run([sys.executable, os.path.join(HERE, "copy_cached.py"), os.path.join(tmp, "copy.h5")],
                       capture_output=True, text=True)
    check("copy-of-cached-chunks", r.returncode == 0, f"exit code {r.returncode} {r.stderr[-300:]}")

    if CPP_SZ3:
        # a chunk this filter wrote, decoded by C++ SZ3
        cpath = os.path.join(tmp, "chunk.sz")
        with open(cpath, "wb") as fh:
            fh.write(chunk)
        out = os.path.join(tmp, "chunk.out")
        r = subprocess.run([CPP_SZ3, "-f", "-s", cpath, "-o", out], capture_output=True, text=True)
        dec = np.fromfile(out, np.float32).reshape(20, 50, 60) if r.returncode == 0 else None
        with h5py.File(path, "r") as f:
            mine = f["f32-interp-lorenzo"][0:20]
        check("cpp-decodes-rust-chunk", dec is not None and np.array_equal(dec, mine), r.stderr[:200])
        # a chunk C++ SZ3 compressed, read through this filter
        data = field((20, 50, 60), np.float32)
        src = os.path.join(tmp, "src.f32")
        data.tofile(src)
        czp = os.path.join(tmp, "cpp.sz")
        subprocess.run([CPP_SZ3, "-f", "-i", src, "-z", czp, "-3", "60", "50", "20", "-M", "ABS", "1e-3"],
                       check=True, capture_output=True)
        cpp_chunk = open(czp, "rb").read()
        subprocess.run([CPP_SZ3, "-f", "-s", czp, "-o", out], check=True, capture_output=True)
        cpp_dec = np.fromfile(out, np.float32).reshape(20, 50, 60)
        p2 = os.path.join(tmp, "direct.h5")
        with h5py.File(p2, "w") as f:
            ds = f.create_dataset("d", shape=(20, 50, 60), dtype=np.float32, chunks=(20, 50, 60), compression=32024,
                                  compression_opts=tuple(SZ3("ALGO_INTERP_LORENZO", absolute=1e-3).cd_values))
            ds.id.write_direct_chunk((0, 0, 0), cpp_chunk)
        with h5py.File(p2, "r") as f:
            check("rust-reads-cpp-chunk", np.array_equal(f["d"][...], cpp_dec))

    print(f"{'FAILED: ' + ', '.join(failures) if failures else 'all passed'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
