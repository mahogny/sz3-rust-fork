"""SZ3 error-bounded lossy compression for NumPy arrays, implemented in Rust (sz3-rust).

Same API as SZ3's pysz: ``sz.compress``, ``sz.decompress``, ``sz.verify``, ``szConfig``,
``szErrorBoundMode``, ``szAlgorithm``.
"""

from pysz._pysz import SZ3_VERSION
from pysz.sz import sz, szAlgorithm, szConfig, szErrorBoundMode

__all__ = ["sz", "szConfig", "szErrorBoundMode", "szAlgorithm"]
