import sys, json
from pathlib import Path
import numpy as np
from PIL import Image
P = Path(sys.argv[1])
for c in json.load(open(P / "cases.json")):
    row = [c["name"]]
    for kind in ("pixels", "canvas"):
        a = np.asarray(Image.open(P / "py_out" / f"{c['name']}_{kind}.png").convert("RGB")).astype(int)
        b = np.asarray(Image.open(P / "rs_out" / f"{c['name']}_{kind}.png").convert("RGB")).astype(int)
        if a.shape != b.shape:
            row.append(f"{kind}: SHAPE {a.shape} vs {b.shape}"); continue
        d = np.abs(a - b).max(axis=2)
        row.append(f"{kind}: {int((d > 0).sum())}/{d.size} differ (max {int(d.max())}, >2: {int((d > 2).sum())})")
    print("  ".join(row))
