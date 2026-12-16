import numpy as np
rng = np.random.default_rng(7)
a = rng.random((1024, 1024))
b = rng.random((1024, 1024))
c = a @ b
print("[1024, 1024]", "true" if c.sum() > 0 else "false")
