from pathlib import Path
import os
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
files = subprocess.check_output(
    ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", "*.rs"],
    cwd=root,
)
limit = 1000
violations = 0
for name in files.split(b"\0"):
    if not name:
        continue
    path = root / os.fsdecode(name)
    if not path.is_file():
        continue
    lines = len(path.read_bytes().splitlines())
    if lines > limit:
        print(f"{path.relative_to(root)} has {lines} lines (limit {limit})")
        violations += 1
sys.exit(bool(violations))
