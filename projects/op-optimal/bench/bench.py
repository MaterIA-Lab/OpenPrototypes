#!/usr/bin/env python3
"""Times every kernel in Optimal, C and Rust, interleaved, on one pinned core. Same inputs, same checksum required.
Each process reports the best of its own repetitions; we report the median over ROUNDS processes, with the range."""
import glob, json, os, statistics, subprocess, sys, tempfile
D = os.path.dirname(os.path.abspath(__file__)); OPT = os.path.join(D, "../compiler/target/release/optimal"); ROUNDS = int(os.environ.get("ROUNDS", 7))
V3 = "-march=x86-64-v3"
def sh(c): subprocess.run(c, check=True)
with tempfile.TemporaryDirectory() as T:
    ks = sorted(os.path.basename(f)[:-4] for f in glob.glob(D + "/kernels/*.opt"))
    procs = [subprocess.Popen(c) for c in [
        ["gcc", "-O3", V3, "-ffp-contract=off", D + "/ref.c", "-o", T + "/gcc", "-lm"], ["clang", "-O3", V3, "-ffp-contract=off", D + "/ref.c", "-o", T + "/clang", "-lm"],
        ["gcc", "-O2", "-fno-tree-vectorize", "-fno-tree-slp-vectorize", V3, "-ffp-contract=off", D + "/ref.c", "-o", T + "/gcc-scalar", "-lm"],
        ["rustc", "-C", "opt-level=3", "-C", "target-cpu=x86-64-v3", "-C", "codegen-units=1", D + "/ref.rs", "-o", T + "/rust"]]]
    assert not any(p.wait() for p in procs)
    for k in ks: sh([OPT, "build", f"{D}/kernels/{k}.opt", "-o", f"{T}/opt-{k}"])
    langs = ["optimal", "gcc-scalar", "gcc", "clang", "rust"]; res = {}
    for k in ks:
        t = {l: [] for l in langs}; sums = {}
        for r in range(ROUNDS):
            for l in langs[r % 5:] + langs[:r % 5]:
                out = subprocess.run(["taskset", "-c", "2"] + ([f"{T}/opt-{k}"] if l == "optimal" else [f"{T}/{l}", k]), capture_output=True, text=True, check=True).stdout.split()
                t[l].append(int(out[0])); sums.setdefault(out[1], set()).add(l)
        if len(sums) != 1: sys.exit(f"{k}: results differ: {sums}")
        res[k] = {l: {"median_ns": statistics.median(v), "min_ns": min(v), "max_ns": max(v)} for l, v in t.items()}
        print(f"{k:8}" + "".join(f"  {l} {res[k][l]['median_ns'] / 1e6:8.3f} ms" for l in langs) + f"   best/optimal {min(res[k][l]['median_ns'] for l in langs[2:]) / res[k]['optimal']['median_ns']:.2f}x")
    if len(sys.argv) > 1: json.dump(res, open(sys.argv[1], "w"), indent=1)
