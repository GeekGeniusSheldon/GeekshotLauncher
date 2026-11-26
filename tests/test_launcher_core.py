"""Run the launcher's offline Rust tests and validate its bundled translations."""
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]


if __name__ == "__main__":
    subprocess.run([sys.executable, "-I", "scripts/translations.py"], cwd=ROOT, check=True)
    subprocess.run(["cargo", "test", "--locked"], cwd=ROOT, check=True)
