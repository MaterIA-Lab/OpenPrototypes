#!/usr/bin/env python3
"""Runs every test in run/ (compile, execute, compare) and fail/ (must be rejected), in parallel."""
import glob, os, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor
D = os.path.dirname(os.path.abspath(__file__)); OPT = os.path.join(D, "../compiler/target/release/optimal")
def head(f): return dict(l[4:].rstrip("\n").split(": ", 1) for l in open(f) if l.startswith("//! "))
def one(f):
    h = head(f); name = os.path.relpath(f, D)
    with tempfile.TemporaryDirectory() as d:
        c = subprocess.run([OPT, "build", f, "-o", d + "/x", "--json"], capture_output=True, text=True, timeout=60)
        if "error" in h: return name, None if f'"code":"{h["error"]}"' in c.stdout else f"wanted {h['error']}, got {c.stdout[:300]}{c.stderr[:300]}"
        if c.returncode: return name, c.stdout[:500] + c.stderr[:500]
        p = subprocess.run([d + "/x"], capture_output=True, text=True, timeout=20)
        if p.returncode != int(h.get("exit", 0)): return name, f"exit {p.returncode}: {p.stderr}"
        if p.stdout.rstrip("\n") != h["out"]: return name, f"wanted {h['out']!r}, got {p.stdout!r}"
        if h.get("err", "") not in p.stderr: return name, f"stderr {p.stderr!r}"
    return name, None
fs = sorted(glob.glob(D + "/run/*.opt") + glob.glob(D + "/fail/*.opt"))
with ThreadPoolExecutor(os.cpu_count()) as ex: res = list(ex.map(one, fs))
bad = [r for r in res if r[1]]
for n, e in bad: print(f"FAIL {n}: {e}")
print(f"{len(res) - len(bad)}/{len(res)} tests pass"); sys.exit(bool(bad))
