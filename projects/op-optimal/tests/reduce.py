#!/usr/bin/env python3
"""Shrinks a program whose output differs with and without the vectoriser. Usage: reduce.py SEED"""
import os, subprocess, sys, tempfile, fuzz
def differs(src, d):
    out = []
    for i, x in enumerate(([], ["--no-vec"])):
        f = f"{d}/r.opt"; open(f, "w").write("\n".join(src))
        if subprocess.run([fuzz.OPT, "build", f, "-o", f"{d}/r{i}", *x], capture_output=True).returncode: return False
        p = subprocess.run([f"{d}/r{i}"], capture_output=True, timeout=5); out.append((p.stdout, p.returncode))
    return out[0] != out[1]
src = fuzz.Gen(int(sys.argv[1])).program()[0].split("\n")
with tempfile.TemporaryDirectory() as d:
    if not differs(src, d): sys.exit("no difference with --no-vec: the bug is elsewhere")
    n = len(src) // 2
    while n:
        i = 0
        while i < len(src):
            t = src[:i] + src[i + n:]
            if differs(t, d): src = t
            else: i += n
        n //= 2
print("\n".join(src))
