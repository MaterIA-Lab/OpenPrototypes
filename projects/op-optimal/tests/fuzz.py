#!/usr/bin/env python3
"""Differential fuzzer: random Optimal programs against an independent evaluator in Python.

The generator builds a random program and, separately, computes what it must print using exact
Python integers and the rules in SPEC.md. The compiled program must print the same, or trap
exactly when the specification says so. Usage: fuzz.py [count] [first-seed]
"""
import os, random, subprocess, sys, tempfile
ROOT = os.path.dirname(os.path.abspath(__file__))
OPT = os.path.join(ROOT, "../compiler/target/release/optimal")
T = {f"{s}{b}": ((-(1 << b - 1), (1 << b - 1) - 1) if s == "i" else (0, (1 << b) - 1)) for s in "iu" for b in (8, 16, 32, 64)}

class Trap(Exception): pass
class Brk(Exception): pass
class Cont(Exception): pass
def wrap(v, t):
    b = int(t[1:]); v &= (1 << b) - 1
    return v - (1 << b) if t[0] == "i" and v >> (b - 1) else v
def fit(v, t):
    if not T[t][0] <= v <= T[t][1]: raise Trap()
    return v

class Gen:
    def __init__(s, seed):
        s.r = random.Random(seed); s.n = 0; s.vars = {}; s.mut = set(); s.arr = {}; s.loop = 0
    def name(s): s.n += 1; return f"v{s.n}"
    def lit(s, t):
        lo, hi = T[t]; r = s.r
        c = r.choice([0, 1, 2, 3, 7, 10, 100, hi, hi - 1, lo, lo + 1, r.randint(lo, hi), r.randint(max(lo, -50), min(hi, 50))])
        c = max(lo, min(hi, c)); return (f"{t}({c})", lambda e, c=c: c)
    def expr(s, t, d):
        r = s.r
        if d == 0 or r.random() < .15:
            vs = [v for v, u in s.vars.items() if u == t]
            if vs and r.random() < .75: v = r.choice(vs); return (v, lambda e, v=v: e[v])
            return s.lit(t)
        k = r.random()
        if k < .62:
            op = r.choice(["+", "-", "*"] * (r.random() < .15) + ["/", "%"] * (r.random() < .3) + ["+%", "-%", "*%", "&", "|", "^", "<<", ">>"])
            a, fa = s.expr(t, d - 1)
            if op in ("<<", ">>"): c = r.randrange(int(t[1:])); b, fb = (f"{t}({c})", lambda e, c=c: c) if r.random() < .6 else (lambda x: (f"({x[0]} & {t}({min(int(t[1:]) - 1, T[t][1])}))", lambda e: x[1](e) & (int(t[1:]) - 1)))(s.expr(t, d - 1))
            else: b, fb = s.expr(t, d - 1)
            def f(e):
                x, y = fa(e), fb(e)
                if op == "+": return fit(x + y, t)
                if op == "-": return fit(x - y, t)
                if op == "*": return fit(x * y, t)
                if op == "+%": return wrap(x + y, t)
                if op == "-%": return wrap(x - y, t)
                if op == "*%": return wrap(x * y, t)
                if op in "/%":
                    if y == 0 or (x == T[t][0] and y == -1 and t[0] == "i"): raise Trap()
                    q = abs(x) // abs(y) * (1 if (x < 0) == (y < 0) else -1)
                    return q if op == "/" else x - q * y
                if op == "<<": return wrap(x << y, t)
                if op == ">>": return x >> y
                return {"&": x & y, "|": x | y, "^": x ^ y}[op]
            return (f"({a} {op} {b})", f)
        if k < .72:
            u = r.choice(list(T)); a, fa = s.expr(u, d - 1)
            return (f"{t}%({a})", lambda e: wrap(fa(e), t)) if r.random() < .95 else (f"{t}({a})", lambda e: fit(fa(e), t))
        if k < .82:
            a, fa = s.expr(t, d - 1); b, fb = s.expr(t, d - 1); m = r.choice(["min", "max"])
            return (f"{m}({a}, {b})", lambda e: (min if m == "min" else max)(fa(e), fb(e)))
        if k < .92:
            c, fc = s.cond(d - 1); a, fa = s.expr(t, d - 1); b, fb = s.expr(t, d - 1)
            def f(e): c, x, y = fc(e), fa(e), fb(e); return x if c else y
            return (f"select({c}, {a}, {b})", f)
        As = [(n, u, k) for n, (u, k) in s.arr.items() if u == t]
        if As:
            n, _, L = r.choice(As); i, fi = s.idx(L)
            return (f"{n}[{i}]", lambda e: e[n][fi(e)])
        return s.lit(t)
    def idx(s, L):
        a, fa = s.expr("i64", 1)
        if s.r.random() < .97: return (f"({a} & {L - 1})", lambda e: fa(e) & (L - 1))
        def f(e):
            v = fa(e)
            if not 0 <= v < L: raise Trap()
            return v
        return (a, f)
    def cond(s, d):
        r = s.r
        if d > 0 and r.random() < .3:
            a, fa = s.cond(d - 1); b, fb = s.cond(d - 1); o = r.choice(["&&", "||"])
            return (f"({a} {o} {b})", (lambda e: fa(e) and fb(e)) if o == "&&" else (lambda e: fa(e) or fb(e)))
        if d > 0 and r.random() < .1: a, fa = s.cond(d - 1); return (f"!({a})", lambda e: not fa(e))
        t = r.choice(list(T)); a, fa = s.expr(t, d); b, fb = s.expr(t, d); o = r.choice(["<", "<=", ">", ">=", "==", "!="])
        import operator as O
        g = {"<": O.lt, "<=": O.le, ">": O.gt, ">=": O.ge, "==": O.eq, "!=": O.ne}[o]
        return (f"({a} {o} {b})", lambda e: g(fa(e), fb(e)))
    def block(s, n, d, ind):
        keep = dict(s.vars); src, fs = [], []
        for _ in range(n): a, f = s.stmt(d, ind); src.append(a); fs.append(f)
        s.vars = keep
        def run(e):
            for f in fs: f(e)
        return "\n".join(src), run
    def stmt(s, d, ind):
        r = s.r; p = "    " * ind; k = r.random()
        if k < .3 or not s.mut:
            t = r.choice(list(T)); a, f = s.expr(t, 3); n = s.name(); s.vars[n] = t; w = "let"
            if r.random() < .7: w = "var"; s.mut.add(n)
            def g(e): e[n] = f(e)
            return f"{p}{w} {n}: {t} = {a};", g
        live = [v for v in s.vars if v in s.mut]
        if k < .62 and live:
            n = r.choice(live); a, f = s.expr(s.vars[n], 3)
            def g(e): e[n] = f(e)
            return f"{p}{n} = {a};", g
        if k < .74 and s.arr:
            n = r.choice(list(s.arr)); t, L = s.arr[n]; i, fi = s.idx(L); a, f = s.expr(t, 2)
            def g(e): j = fi(e); e[n][j] = f(e)
            return f"{p}{n}[{i}] = {a};", g
        if s.arr and k < .82: return s.vloop(ind)
        if d > 0 and k < .88:
            c, fc = s.cond(2); a, fa = s.block(r.randint(1, 3), d - 1, ind + 1); b, fb = s.block(r.randint(0, 3), d - 1, ind + 1)
            return f"{p}if {c} {{\n{a}\n{p}}} else {{\n{b}\n{p}}}", lambda e: fa(e) if fc(e) else fb(e)
        if d > 0 and k < .96:
            n = s.name(); lo, hi = r.randint(-3, 3), r.randint(-3, 12); s.vars[n] = "i64"; s.loop += 1
            a, fa = s.block(r.randint(1, 4), d - 1, ind + 1); s.loop -= 1; del s.vars[n]
            def g(e):
                for i in range(lo, hi):
                    e[n] = i
                    try: fa(e)
                    except Cont: continue
                    except Brk: break
            return f"{p}for {n} in {lo}..{hi} {{\n{a}\n{p}}}", g
        if s.loop:
            c, fc = s.cond(1); w = r.choice(["break", "continue"])
            def g(e):
                if fc(e): raise Brk() if w == "break" else Cont()
            return f"{p}if {c} {{ {w}; }}", g
        t = r.choice(list(T)); a, f = s.expr(t, 2); q = "print_u64(u64" if t[0] == "u" else "print_i64(i64"
        return f"{p}{q}({a})); newline();", lambda e: e["out"].append(str(f(e)))
    def lane(s, t, v, d):
        """Element-wise expression over arrays at position v (vectorisable shapes)."""
        r = s.r; As = [n for n, (u, _) in s.arr.items() if u == t]
        if d == 0 or r.random() < .1:
            if As and r.random() < .8:
                n = r.choice(As); c = r.choice([0, 0, 0, 1, 2, -1]); return (f"{n}[{v} + {c}]" if c >= 0 else f"{n}[{v} - 1]", lambda e: e[n][e[v] + c])
            return s.lit(t)
        k = r.random()
        if k < .2:
            u = r.choice([x for x in ("u8", "i32", "u32") if x != t] or ["i64"]); a, f = s.lane(u, v, d - 1); return f"{t}%({a})", lambda e: wrap(f(e), t)
        a, fa = s.lane(t, v, d - 1)
        if k < .35: c = r.randrange(int(t[1:])); L = r.random() < .5; return f"({a} {'<<' if L else '>>'} {t}({c}))", lambda e: wrap(fa(e) << c, t) if L else fa(e) >> c
        b, fb = s.lane(t, v, d - 1)
        if k < .5: m = r.choice(["min", "max"]); return f"{m}({a}, {b})", lambda e: (min if m == "min" else max)(fa(e), fb(e))
        if k < .6:
            import operator as O
            o, g = r.choice([("<", O.lt), ("<=", O.le), (">", O.gt), (">=", O.ge), ("==", O.eq), ("!=", O.ne)]); x, fx = s.lane(t, v, d - 1)
            def h(e): p, q, w = fa(e), fb(e), fx(e); return w if g(p, q) else p
            return f"select({a} {o} {b}, {x}, {a})", h
        o = r.choice(["+%", "-%", "*%", "&", "|", "^"])
        def f(e):
            x, y = fa(e), fb(e); return wrap({"+%": x + y, "-%": x - y, "*%": x * y, "&": x & y, "|": x | y, "^": x ^ y}[o], t)
        return f"({a} {o} {b})", f
    def vloop(s, ind):
        r = s.r; p = "    " * ind; v = s.name(); n = r.choice(list(s.arr)); t, L = s.arr[n]; lo, hi = r.randint(1, 9), r.randint(5, L - 2); a, f = s.lane(t, v, r.randint(0, 3))
        def g(e):
            for i in range(lo, hi): e[v] = i; e[n][i] = f(e)
        return f"{p}for {v} in {lo}..{hi} {{ {n}[{v}] = {a}; }}", g
    def program(s):
        head = ""
        for _ in range(4): n = s.name(); t = s.r.choice(list(T) + ["i32", "u8", "u32", "i32", "u8"]); s.arr[n] = (t, 64); head += f"        let {n} = alloc [{t}; 64];\n"
        for n, (t, _) in list(s.arr.items()): head += f"        for z in 0..64 {{ {n}[z] = {t}%(z *% {len(s.arr) * 7 + 1} *% 2654435761 >> 7); }}\n"
        body, run = s.block(s.r.randint(6, 16), 3, 2); tail = ""
        for n, (t, _) in s.arr.items(): q = "print_u64(u64" if t[0] == "u" else "print_i64(i64"; tail += f"        for z in 0..64 {{ {q}({n}[z])); newline(); }}\n"
        src = f"fn main() -> i32 effects io, alloc, trap {{\n    region {{\n{head}{body}\n{tail}    }}\n    return 0;\n}}\n"
        env = {"out": [], **{n: [wrap(wrap(z * 29 * 2654435761, 'i64') >> 7, t) for z in range(64)] for n, (t, _) in s.arr.items()}}
        try: run(env); [env["out"].extend(map(str, env[n])) for n in s.arr]; rc = 0
        except Trap: rc = 101
        return src, "".join(x + "\n" for x in env["out"]), rc

def one(seed):
    """Returns (seed, error or None, expected exit code)."""
    src, out, rc = Gen(seed).program()
    with tempfile.TemporaryDirectory() as d:
        f = os.path.join(d, "f.opt"); open(f, "w").write(src)
        try:
            c = subprocess.run([OPT, "build", f, "-o", f[:-4]], capture_output=True, text=True, timeout=60)
            if c.returncode: return seed, "compiler: " + c.stderr[:600], rc
            p = subprocess.run([f[:-4]], capture_output=True, text=True, timeout=10)
        except subprocess.TimeoutExpired: return seed, "timeout", rc
    if (p.stdout, p.returncode) != (out, rc): return seed, f"expected rc={rc} {out[-200:]!r}\n got rc={p.returncode} {p.stdout[-200:]!r} {p.stderr!r}", rc
    return seed, None, rc
if __name__ == "__main__":
    from multiprocessing import Pool
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 1000; first = int(sys.argv[2]) if len(sys.argv) > 2 else 0
    with Pool(os.cpu_count()) as pool: res = pool.map(one, range(first, first + n), chunksize=16)
    bad = [r for r in res if r[1]]
    for s, e, _ in bad[:5]: print(f"--- seed {s}: {e}")
    print(f"{n} programs, {sum(r[2] == 101 for r in res)} must trap, {len(bad)} mismatches"); sys.exit(bool(bad))
