"""Copy recordings into fixtures/, replacing machine-specific paths.

Usage: sanitize.py <recording_dir> <fixture_dir>
The isolated work directory becomes /fixture/work and the rest of the isolated tree /fixture/iso.
"""

import sys
from pathlib import Path

src, dst = Path(sys.argv[1]), Path(sys.argv[2])
iso = (src / ".iso").read_text().strip()  # written by the run scripts
iso_real = str(Path(iso).resolve())
dst.mkdir(parents=True, exist_ok=True)
for f in sorted(src.glob("*.jsonl")):
    text = f.read_text()
    for root in (iso_real, iso):
        text = text.replace(root + "/work", "/fixture/work").replace(root, "/fixture/iso")
    (dst / f.name).write_text(text)
    print(dst / f.name)
