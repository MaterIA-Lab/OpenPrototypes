//! Scalar optimiser: inlining, simplification, value numbering, loop-invariant code motion,
//! redundant load and check elimination, dead code elimination.
use crate::ir::*;
use std::collections::{HashMap, HashSet};

pub fn run(fns: &mut Vec<Func>, vectorise: bool) {
    for f in fns.iter_mut() { clean(f); }
    inline(fns);
    for f in fns.iter_mut() {
        for _ in 0..3 { clean(f); split_addr(f); gvn(f); licm(f); }
        clean(f); gvn(f); clean(f);
        if vectorise { crate::vec::run(f); clean(f); }
    }
}

/// Reverse post-order of reachable blocks.
pub fn rpo(f: &Func) -> Vec<B> {
    let mut seen = vec![false; f.blocks.len()];
    let mut out = vec![];
    let mut st = vec![(0usize, 0usize)];
    seen[0] = true;
    while let Some((b, i)) = st.pop() {
        let s = f.blocks[b].term.succ();
        if i < s.len() { st.push((b, i + 1)); let n = s[s.len() - 1 - i].0; if !seen[n] { seen[n] = true; st.push((n, 0)); } } else { out.push(b); }
    }
    out.reverse();
    out
}
fn preds(f: &Func, order: &[B]) -> Vec<Vec<B>> { let mut p = vec![vec![]; f.blocks.len()]; for &b in order { for (s, _) in f.blocks[b].term.succ() { p[s].push(b); } } p }
fn idoms(f: &Func, order: &[B]) -> Vec<B> {
    let p = preds(f, order);
    let mut num = vec![usize::MAX; f.blocks.len()];
    for (i, &b) in order.iter().enumerate() { num[b] = i; }
    let mut d = vec![usize::MAX; f.blocks.len()];
    d[0] = 0;
    loop {
        let mut ch = false;
        for &b in &order[1..] {
            let mut n = usize::MAX;
            for &q in &p[b] { if d[q] == usize::MAX { continue; } n = if n == usize::MAX { q } else { let (mut x, mut y) = (n, q); while x != y { while num[x] > num[y] { x = d[x]; } while num[y] > num[x] { y = d[y]; } } x }; }
            if d[b] != n { d[b] = n; ch = true; }
        }
        if !ch { return d; }
    }
}
fn dominates(d: &[B], a: B, mut b: B) -> bool { loop { if a == b { return true; } if b == 0 { return false; } b = d[b]; } }

fn rewrite(f: &mut Func, sub: &HashMap<V, V>) {
    if sub.is_empty() { return; }
    let mut m = |mut v: V| { while let Some(&n) = sub.get(&v) { v = n; } v };
    for o in f.ops.iter_mut() { o.map(&mut m); }
    for b in f.blocks.iter_mut() { b.term.map(&mut m); }
}

/// CFG cleanup and dead code elimination, to a fixed point.
fn clean(f: &mut Func) {
    loop {
        let mut ch = false;
        for b in 0..f.blocks.len() { if let Term::Br(c, t, ta, e, ea) = &f.blocks[b].term {
            let n = match f.ops[*c as usize] { Op::CI(k) => Some(if k != 0 { Term::Jmp(*t, ta.clone()) } else { Term::Jmp(*e, ea.clone()) }), _ if t == e && ta == ea => Some(Term::Jmp(*t, ta.clone())), _ => None };
            if let Some(n) = n { f.blocks[b].term = n; ch = true; }
        } }
        let order = rpo(f);
        let live: HashSet<B> = order.iter().copied().collect();
        for b in 0..f.blocks.len() { if !live.contains(&b) { f.blocks[b] = Block::default(); } }
        let p = preds(f, &order);
        // Block parameters that always receive the same value.
        let mut sub = HashMap::new();
        for &b in &order[1..] {
            let mut k = 0;
            while k < f.blocks[b].params.len() {
                let me = f.blocks[b].params[k];
                let mut uniq = None; let mut many = false;
                for &q in &p[b] { for (s, a) in f.blocks[q].term.succ() { if s == b { let mut v = a[k]; while let Some(&n) = sub.get(&v) { v = n; } if v != me { if uniq.is_some_and(|u| u != v) { many = true; } uniq = Some(v); } } } }
                if let (Some(u), false) = (uniq, many) {
                    sub.insert(me, u); f.blocks[b].params.remove(k);
                    let mut qs = p[b].clone(); qs.dedup(); let qs: HashSet<B> = qs.into_iter().collect();
                    for q in qs { match &mut f.blocks[q].term { Term::Jmp(_, a) => { a.remove(k); } Term::Br(_, t, ta, e, ea) => { if *t == b { ta.remove(k); } if *e == b { ea.remove(k); } } _ => {} } }
                    ch = true;
                } else { k += 1; }
            }
        }
        rewrite(f, &sub);
        // Merge straight-line pairs; skip empty forwarding blocks.
        for &b in &order {
            if let Term::Jmp(t, a) = f.blocks[b].term.clone() { if t != b && t != 0 && p[t].len() == 1 && a.is_empty() && f.blocks[t].params.is_empty() && !matches!(f.blocks[t].term, Term::None) {
                let n = std::mem::take(&mut f.blocks[t]);
                f.blocks[b].ins.extend(n.ins); f.blocks[b].term = n.term; ch = true; break;
            } }
            let mut t = f.blocks[b].term.clone(); let mut moved = false;
            let mut fwd = |s: &mut B, a: &mut Vec<V>| { let n = &f.blocks[*s]; if n.ins.is_empty() && n.params.is_empty() && a.is_empty() { if let Term::Jmp(u, ua) = &n.term { if u != s { *s = *u; *a = ua.clone(); moved = true; } } } };
            match &mut t { Term::Jmp(s, a) => fwd(s, a), Term::Br(_, s, a, e, ea) => { fwd(s, a); fwd(e, ea) } _ => {} }
            if moved { f.blocks[b].term = t; ch = true; break; }
        }
        // Dead values (parameters of loops included).
        let order = rpo(f);
        let mut live = vec![false; f.ops.len()];
        let mut work: Vec<V> = vec![];
        for &b in &order {
            for &v in &f.blocks[b].ins { if f.ops[v as usize].effect() { work.push(v); } }
            match &f.blocks[b].term { Term::Br(c, ..) => work.push(*c), Term::Ret(Some(v)) => work.push(*v), _ => {} }
        }
        let mut src: HashMap<V, Vec<V>> = HashMap::new();
        for &b in &order { for (s, a) in f.blocks[b].term.succ() { for (p, v) in f.blocks[s].params.iter().zip(a) { src.entry(*p).or_default().push(*v); } } }
        while let Some(v) = work.pop() { if !live[v as usize] { live[v as usize] = true; work.extend(f.ops[v as usize].uses()); if let Some(s) = src.get(&v) { work.extend(s); } } }
        for &b in &order {
            let n = f.blocks[b].ins.len(); f.blocks[b].ins.retain(|v| live[*v as usize]); ch |= f.blocks[b].ins.len() != n;
            let keep = |f: &Func, t: B| -> Vec<bool> { f.blocks[t].params.iter().map(|p| live[*p as usize]).collect() };
            let mut t = f.blocks[b].term.clone();
            let filt = |a: &mut Vec<V>, k: Vec<bool>| { let mut i = 0; a.retain(|_| { i += 1; k[i - 1] }) };
            match &mut t { Term::Jmp(s, a) => filt(a, keep(f, *s)), Term::Br(_, s, a, e, ea) => { filt(a, keep(f, *s)); filt(ea, keep(f, *e)) } _ => {} }
            f.blocks[b].term = t;
        }
        for &b in &order { if b != 0 { let n = f.blocks[b].params.len(); f.blocks[b].params.retain(|p| live[*p as usize]); ch |= f.blocks[b].params.len() != n; } }
        if !ch { return; }
    }
}

fn inline(fns: &mut Vec<Func>) {
    let calls = |f: &Func| -> Vec<usize> { f.blocks.iter().flat_map(|b| &b.ins).filter_map(|v| if let Op::Call(c, _) = &f.ops[*v as usize] { Some(*c) } else { None }).collect() };
    let n = fns.len();
    let g: Vec<Vec<usize>> = fns.iter().map(calls).collect();
    let reach = |a: usize| { let mut s = HashSet::new(); let mut w = g[a].clone(); while let Some(x) = w.pop() { if s.insert(x) { w.extend(&g[x]); } } s };
    let rec: Vec<bool> = (0..n).map(|i| reach(i).contains(&i)).collect();
    let mut sites = vec![0; n];
    for c in g.iter().flatten() { sites[*c] += 1; }
    // Callees first.
    let mut order = vec![]; let mut seen = vec![false; n];
    fn dfs(x: usize, g: &[Vec<usize>], seen: &mut [bool], out: &mut Vec<usize>) { if seen[x] { return; } seen[x] = true; for &c in &g[x] { dfs(c, g, seen, out); } out.push(x); }
    for i in 0..n { dfs(i, &g, &mut seen, &mut order); }
    for &i in &order {
        loop {
            let size = |f: &Func| f.blocks.iter().map(|b| b.ins.len() + 1).sum::<usize>();
            let me = size(&fns[i]);
            let mut hit = None;
            'o: for (b, bl) in fns[i].blocks.iter().enumerate() { for (k, v) in bl.ins.iter().enumerate() { if let Op::Call(c, a) = &fns[i].ops[*v as usize] {
                let s = size(&fns[*c]);
                if !rec[*c] && *c != i && (s <= 60 || (sites[*c] == 1 && s < 4000) || (bl.depth > 0 && s <= 150)) && me < 8000 { hit = Some((b, k, *v, *c, a.clone())); break 'o; }
            } } }
            let Some((b, k, v, c, args)) = hit else { break };
            let callee = fns[c].clone();
            let f = &mut fns[i];
            let base = f.blocks.len();
            let depth = f.blocks[b].depth;
            let mut map: Vec<V> = vec![0; callee.ops.len()];
            for (j, o) in callee.ops.iter().enumerate() { map[j] = f.val(o.clone(), callee.ty[j]); }
            for (p, a) in callee.params.iter().zip(&args) { map[*p as usize] = *a; }
            for (j, _) in callee.ops.iter().enumerate() { let id = map[j] as usize; if !callee.params.contains(&(j as V)) { let mut o = f.ops[id].clone(); o.map(&mut |x| map[x as usize]); f.ops[id] = o; } }
            let cont = base + callee.blocks.len();
            for bl in &callee.blocks {
                let mut t = bl.term.clone(); t.map(&mut |x| map[x as usize]);
                let t = match t { Term::Jmp(s, a) => Term::Jmp(s + base, a), Term::Br(c, s, a, e, ea) => Term::Br(c, s + base, a, e + base, ea), Term::Ret(r) => Term::Jmp(cont, r.into_iter().collect()), t => t };
                f.blocks.push(Block { params: bl.params.iter().map(|p| map[*p as usize]).collect(), ins: bl.ins.iter().map(|p| map[*p as usize]).collect(), term: t, depth: bl.depth + depth });
            }
            let tail = f.blocks[b].ins.split_off(k); f.blocks[b].ins.truncate(k);
            let term = std::mem::replace(&mut f.blocks[b].term, Term::Jmp(base, vec![]));
            f.ops[v as usize] = Op::Param;
            f.blocks.push(Block { params: if callee.ret.is_some() { vec![v] } else { vec![] }, ins: tail[1..].to_vec(), term, depth });
            clean(f);
        }
    }
    // Drop bodies nobody calls any more (index 0..n must stay stable).
    let mut keep = HashSet::new();
    let mut w: Vec<usize> = (0..n).filter(|&i| fns[i].name == "main").collect();
    while let Some(x) = w.pop() { if keep.insert(x) { w.extend(calls(&fns[x])); } }
    if !keep.is_empty() { for i in 0..n { if !keep.contains(&i) { fns[i].blocks = vec![Block { term: Term::Dead, ..Default::default() }]; } } }
}

fn ci(f: &Func, v: V) -> Option<i64> { if let Op::CI(c) = f.ops[v as usize] { Some(c) } else { None } }
/// `base[i + inv]` becomes `(base + inv)[i]`, so the addition leaves the loop.
fn split_addr(f: &mut Func) {
    let order = rpo(f);
    let mut depth_of = vec![0; f.ops.len()];
    for &b in &order { for &v in f.blocks[b].params.iter().chain(&f.blocks[b].ins) { depth_of[v as usize] = f.blocks[b].depth; } }
    // A value computed only from shallower values can be hoisted to their depth.
    for &b in &order { for &v in &f.blocks[b].ins { if f.ops[v as usize].pure() { depth_of[v as usize] = f.ops[v as usize].uses().iter().map(|u| depth_of[*u as usize]).max().unwrap_or(0); } } }
    for &b in &order {
        let mut i = 0;
        while i < f.blocks[b].ins.len() {
            let v = f.blocks[b].ins[i];
            let (base, idx, size) = match f.ops[v as usize] { Op::Load(b, x) => (b, x, f.ty[v as usize].size()), Op::Store(p, b, x, _) => (b, x, p.size()), _ => { i += 1; continue } };
            // base[(inv + i) + c] -> (base + inv)[i + c]
            let (mut idx, mut off) = (idx, None);
            if let Op::Bin(BO::Add, x, c) = f.ops[idx as usize] { if ci(f, c).is_some() && matches!(f.ops[x as usize], Op::Bin(BO::Add, ..)) { idx = x; off = Some(c); } }
            if let Op::Bin(BO::Add, x, y) = f.ops[idx as usize] {
                let (dx, dy) = (depth_of[x as usize], depth_of[y as usize]);
                if dx != dy && ci(f, x).is_none() && ci(f, y).is_none() {
                    let (inv, mut var) = if dx < dy { (x, y) } else { (y, x) };
                    if let Some(c) = off { let n = f.val(Op::Bin(BO::Add, var, c), P::I64); depth_of.push(depth_of[var as usize]); f.blocks[b].ins.insert(i, n); i += 1; var = n; }
                    let p = f.val(Op::PtrAdd(base, inv, size), P::Ptr);
                    depth_of.push(depth_of[inv as usize].max(depth_of[base as usize]));
                    f.blocks[b].ins.insert(i, p); i += 1;
                    match &mut f.ops[v as usize] { Op::Load(b, x) | Op::Store(_, b, x, _) => { *b = p; *x = var } _ => {} }
                    continue;
                }
            }
            i += 1;
        }
    }
}

pub fn root(f: &Func, mut v: V) -> V { while let Op::PtrAdd(b, ..) = f.ops[v as usize] { v = b; } v }

pub fn fold_bin(o: BO, a: i64, b: i64) -> Option<i64> {
    let (x, y) = (a as u64, b as u64);
    Some(match o {
        BO::Add => a.wrapping_add(b), BO::Sub => a.wrapping_sub(b), BO::Mul => a.wrapping_mul(b), BO::MulHU => ((x as u128 * y as u128) >> 64) as i64,
        BO::DivS => { if b == 0 || (a == i64::MIN && b == -1) { return None; } a / b } BO::RemS => { if b == 0 || b == -1 { return None; } a % b }
        BO::DivU => { if b == 0 { return None; } (x / y) as i64 } BO::RemU => { if b == 0 { return None; } (x % y) as i64 }
        BO::And => a & b, BO::Or => a | b, BO::Xor => a ^ b,
        BO::Shl => a.wrapping_shl(b as u32), BO::Shr => x.wrapping_shr(b as u32) as i64, BO::Sar => a.wrapping_shr(b as u32),
        BO::Add32 => a.wrapping_add(b) as u32 as i64, BO::Sub32 => a.wrapping_sub(b) as u32 as i64, BO::Mul32 => a.wrapping_mul(b) as u32 as i64,
        BO::Shl32 => (x as u32).wrapping_shl(b as u32) as i64, BO::Ror32 => (x as u32).rotate_right(b as u32 & 31) as i64,
        _ => return None,
    })
}
pub fn wrap_to(c: i64, t: P) -> i64 { match t { P::I8 => c as i8 as i64, P::I16 => c as i16 as i64, P::I32 => c as i32 as i64, P::U8 | P::Bool => c as u8 as i64, P::U16 => c as u16 as i64, P::U32 => c as u32 as i64, _ => c } }

enum S { Same(V), New(Op), Keep }
/// Local simplification. May append helper instructions to `pre`.
fn simplify(f: &mut Func, v: V, pre: &mut Vec<V>) -> S {
    let t = f.ty[v as usize];
    let op = f.ops[v as usize].clone();
    match op {
        Op::Bin(o, a, b) => {
            let (ca, cb) = (ci(f, a), ci(f, b));
            if let (Some(x), Some(y)) = (ca, cb) { if let Some(r) = fold_bin(o, x, y) { return S::New(Op::CI(r)); } }
            if ca.is_some() && cb.is_none() && matches!(o, BO::Add | BO::Mul | BO::And | BO::Or | BO::Xor | BO::Add32 | BO::Mul32) { return S::New(Op::Bin(o, b, a)); }
            // Only the low 32 bits of the operands matter here.
            if matches!(o, BO::Add32 | BO::Sub32 | BO::Mul32 | BO::Shl32) {
                let low = |f: &Func, v: V| match f.ops[v as usize] { Op::Un(UO::Wrap, x) if f.ty[v as usize].size() == 4 && f.ty[x as usize].size() >= 4 => x, _ => v };
                let (x, y) = (low(f, a), if o == BO::Shl32 { b } else { low(f, b) });
                if (x, y) != (a, b) { return S::New(Op::Bin(o, x, y)); }
            }
            // (x >> k) | (x << (32 - k)) is a rotation.
            if o == BO::Or && t == P::U32 { for (p, q) in [(a, b), (b, a)] { if let (Op::Bin(BO::Shr, x, k), Op::Bin(BO::Shl32, y, l)) = (f.ops[p as usize].clone(), f.ops[q as usize].clone()) {
                if let (Some(k1), Some(l1)) = (ci(f, k), ci(f, l)) { if x == y && f.ty[x as usize] == P::U32 && k1 > 0 && k1 + l1 == 32 { return S::New(Op::Bin(BO::Ror32, x, k)); } }
            } } }
            let Some(c) = cb else { return if o == BO::Sub && a == b { S::New(Op::CI(0)) } else { S::Keep } };
            match (o, c) {
                (BO::Add | BO::Sub | BO::Or | BO::Xor | BO::Shl | BO::Shr | BO::Sar, 0) | (BO::Mul | BO::DivS | BO::DivU, 1) => return S::Same(a),
                (BO::Mul | BO::And, 0) => return S::New(Op::CI(0)),
                (BO::Sub, c) if c != i64::MIN => { let k = f.val(Op::CI(-c), t); pre.push(k); return S::New(Op::Bin(BO::Add, a, k)); }
                (BO::Mul, c) if c > 0 && c.count_ones() == 1 => { let k = f.val(Op::CI(c.trailing_zeros() as i64), t); pre.push(k); return S::New(Op::Bin(BO::Shl, a, k)); }
                (BO::DivU, c) if c > 0 && c.count_ones() == 1 => { let k = f.val(Op::CI(c.trailing_zeros() as i64), t); pre.push(k); return S::New(Op::Bin(BO::Shr, a, k)); }
                (BO::RemU, c) if c > 0 && c.count_ones() == 1 => { let k = f.val(Op::CI(c - 1), t); pre.push(k); return S::New(Op::Bin(BO::And, a, k)); }
                // Dividend < 2^63 (all types but u64): multiply by the rounded-up reciprocal.
                (BO::DivU, c) if c > 2 && t != P::U64 => {
                    let s = 63 - c.leading_zeros() as i64; // 2^s < c < 2^(s+1)
                    let m = ((1u128 << (64 + s)) / c as u128 + 1) as u64;
                    let k = f.val(Op::CI(m as i64), P::U64); let sh = f.val(Op::CI(s), t); let h = f.val(Op::Bin(BO::MulHU, a, k), t);
                    pre.extend([k, sh, h]); return S::New(Op::Bin(BO::Shr, h, sh));
                }
                (BO::RemU, c) if c > 2 && t != P::U64 => {
                    let k = f.val(Op::CI(c), t); let q = f.val(Op::Bin(BO::DivU, a, k), t); let m = f.val(Op::Bin(BO::Mul, q, k), t);
                    pre.extend([k, q, m]); return S::New(Op::Bin(BO::Sub, a, m));
                }
                _ => {}
            }
            // (x + c1) + c2, (x << c1) << c2
            if let Op::Bin(o2, x, y) = f.ops[a as usize] { if let Some(c1) = ci(f, y) {
                let r = match (o2, o) { (BO::Add, BO::Add) => Some(c1.wrapping_add(c)), (BO::And, BO::And) => Some(c1 & c), (BO::Shl, BO::Shl) | (BO::Shr, BO::Shr) if c1 + c < 64 => Some(c1 + c), _ => None };
                if let Some(r) = r { let k = f.val(Op::CI(r), t); pre.push(k); return S::New(Op::Bin(o, x, k)); }
            } }
            S::Keep
        }
        Op::Un(UO::Wrap, a) => {
            if let Some(c) = ci(f, a) { return S::New(Op::CI(wrap_to(c, t))); }
            if t == P::U32 { if let Op::Bin(o, x, y) = f.ops[a as usize] {
                let o = match o { BO::Add => Some(BO::Add32), BO::Sub => Some(BO::Sub32), BO::Mul => Some(BO::Mul32), BO::Shl if ci(f, y).is_some_and(|c| c < 32) => Some(BO::Shl32), _ => None };
                if let Some(o) = o { return S::New(Op::Bin(o, x, y)); }
            } }
            let s = f.ty[a as usize];
            // The source is already extended from a type that fits.
            let narrow = |s: P| s.size() <= t.size() && (s.signed() == t.signed() || (!s.signed() && s.size() < t.size()) || t.size() == 8);
            if (t.size() == 8 || (narrow(s) && matches!(f.ops[a as usize], Op::Load(..) | Op::Un(UO::Wrap, _) | Op::Param))) && s != P::Bool { return if s == t { S::Same(a) } else if t.size() == 8 { S::Same(a) } else { S::Keep }; }
            S::Keep
        }
        Op::Cmp(cc, a, b) => match (ci(f, a), ci(f, b)) { (Some(x), Some(y)) => S::New(Op::CI(cc.eval(x, y) as i64)), (Some(_), None) => S::New(Op::Cmp(cc.swap(), b, a)), _ if a == b => S::New(Op::CI(cc.eval(0, 0) as i64)), _ => S::Keep },
        Op::Sel(c, a, b) => match ci(f, c) { Some(k) => S::Same(if k != 0 { a } else { b }), None if a == b => S::Same(a), _ => S::Keep },
        Op::PtrAdd(a, b, _) if ci(f, b) == Some(0) => S::Same(a),
        _ => S::Keep,
    }
}

#[derive(PartialEq, Eq, Hash, Clone)]
struct Key(u8, i64, i64, i64, P);
fn key(f: &Func, v: V) -> Option<Key> {
    let t = f.ty[v as usize];
    let h = |x: V| x as i64;
    Some(match &f.ops[v as usize] {
        Op::CI(c) => Key(0, *c, 0, 0, if t == P::U64 || t.int() { P::I64 } else { t }), Op::CF(c) => Key(1, *c as i64, 0, 0, t),
        Op::Bin(o, a, b) => { let (a, b) = if matches!(o, BO::Add | BO::Mul | BO::And | BO::Or | BO::Xor | BO::MulHU | BO::Add32 | BO::Mul32) && a > b { (b, a) } else { (a, b) }; Key(2, h(*a), h(*b), *o as i64, t) }
        Op::Un(o, a) => Key(3, h(*a), 0, *o as i64, t), Op::Cmp(c, a, b) => Key(4, h(*a), h(*b), *c as i64, t), Op::FCmp(c, a, b) => Key(5, h(*a), h(*b), *c as i64, t),
        Op::Sel(a, b, c) => Key(6, h(*a), h(*b), h(*c), t), Op::PtrAdd(a, b, s) => Key(7, h(*a), h(*b), *s, t), Op::Str(i) => Key(8, *i as i64, 0, 0, t),
        _ => return None,
    })
}
/// Global value numbering over the dominator tree, with block-local load reuse.
fn gvn(f: &mut Func) {
    let order = rpo(f);
    let d = idoms(f, &order);
    let mut avail: HashMap<Key, Vec<(B, V)>> = HashMap::new();
    let mut checked: HashMap<V, Vec<B>> = HashMap::new();
    let mut sub: HashMap<V, V> = HashMap::new();
    for &b in &order {
        let ins = std::mem::take(&mut f.blocks[b].ins);
        let mut out: Vec<V> = vec![];
        let mut mem: HashMap<(V, V, P), V> = HashMap::new();
        let mut work: Vec<V> = ins.into_iter().rev().collect();
        while let Some(v) = work.pop() {
            let mut op = std::mem::replace(&mut f.ops[v as usize], Op::Nop);
            op.map(&mut |mut x| { while let Some(&n) = sub.get(&x) { x = n; } x });
            f.ops[v as usize] = op;
            let mut pre = vec![];
            match simplify(f, v, &mut pre) {
                S::Same(x) => { sub.insert(v, x); continue; }
                S::New(o) => { f.ops[v as usize] = o; work.push(v); work.extend(pre.into_iter().rev()); continue; }
                S::Keep => {}
            }
            match f.ops[v as usize].clone() {
                Op::Load(p, i) => { let k = (p, i, f.ty[v as usize]); if let Some(&x) = mem.get(&k) { sub.insert(v, x); continue; } mem.insert(k, v); }
                Op::Store(t, p, i, x) => {
                    let r = root(f, p); mem.retain(|k, _| root(f, k.0) != r);
                    if t == f.ty[x as usize] { mem.insert((p, i, t), x); }
                }
                Op::Call(..) | Op::Rt(..) => mem.clear(),
                Op::Check(c, _) => {
                    if ci(f, c) == Some(1) { continue; }
                    if checked.get(&c).is_some_and(|bs| bs.iter().any(|&a| dominates(&d, a, b))) { continue; }
                    checked.entry(c).or_default().push(b);
                }
                _ => if let Some(k) = key(f, v) {
                    if let Some(&(_, x)) = avail.get(&k).and_then(|l| l.iter().rev().find(|(a, _)| dominates(&d, *a, b))) { sub.insert(v, x); continue; }
                    avail.entry(k).or_default().push((b, v));
                }
            }
            out.push(v);
        }
        f.blocks[b].ins = out;
    }
    rewrite(f, &sub);
}

/// Natural loops, innermost first: (header, blocks).
pub fn loops(f: &Func) -> Vec<(B, HashSet<B>)> {
    let order = rpo(f); let d = idoms(f, &order); let p = preds(f, &order);
    let mut m: Vec<(B, HashSet<B>)> = vec![];
    for &b in &order { for (h, _) in f.blocks[b].term.succ() { if dominates(&d, h, b) {
        let mut s = HashSet::from([h]); let mut w = vec![b];
        while let Some(x) = w.pop() { if s.insert(x) { w.extend(&p[x]); } }
        if let Some(e) = m.iter_mut().find(|e| e.0 == h) { e.1.extend(s); } else { m.push((h, s)); }
    } } }
    m.sort_by_key(|(h, s)| (s.len(), *h));
    m
}
/// Moves invariant computations to a preheader. Loads move only when they run on every
/// iteration and nothing in the loop can write to the same array.
fn licm(f: &mut Func) {
    for (h, body) in loops(f) {
        let order = rpo(f); let p = preds(f, &order); let d = idoms(f, &order);
        if !order.contains(&h) { continue; }
        let outs: Vec<B> = p[h].iter().copied().filter(|q| !body.contains(q)).collect();
        if outs.is_empty() { continue; }
        // Reuse a unique unconditional predecessor, or create a preheader.
        let pre = if outs.len() == 1 && matches!(f.blocks[outs[0]].term, Term::Jmp(..)) { outs[0] } else {
            let n = f.blocks.len();
            let ps: Vec<V> = f.blocks[h].params.clone().into_iter().map(|x| { let t = f.ty[x as usize]; f.val(Op::Param, t) }).collect();
            let depth = f.blocks[h].depth.saturating_sub(1);
            f.blocks.push(Block { params: ps.clone(), ins: vec![], term: Term::Jmp(h, ps), depth });
            for q in outs { match &mut f.blocks[q].term { Term::Jmp(t, _) => if *t == h { *t = n }, Term::Br(_, t, _, e, _) => { if *t == h { *t = n } if *e == h { *e = n } } _ => {} } }
            n
        };
        let exiting: Vec<B> = body.iter().copied().filter(|&b| f.blocks[b].term.succ().iter().any(|(s, _)| !body.contains(s))).collect();
        // A load may rely on an earlier check, so it never moves above one that stays behind.
        let mut barrier = false;
        let latches: Vec<B> = p[h].iter().copied().filter(|q| body.contains(q)).collect();
        let mut inside: HashSet<V> = HashSet::new();
        let (mut stores, mut clobber) = (HashSet::new(), false);
        for &b in &body { inside.extend(f.blocks[b].params.iter().chain(&f.blocks[b].ins)); for &v in &f.blocks[b].ins { match &f.ops[v as usize] { Op::Store(_, p, ..) => { stores.insert(root(f, *p)); } Op::Call(..) | Op::Rt(..) => clobber = true, _ => {} } } }
        for &b in order.iter().filter(|b| body.contains(b)) {
            // Runs in every iteration, before any way out of the loop.
            let always = latches.iter().chain(&exiting).all(|&l| dominates(&d, b, l));
            let ins = std::mem::take(&mut f.blocks[b].ins);
            for v in ins {
                let o = &f.ops[v as usize];
                let inv = o.uses().iter().all(|u| !inside.contains(u));
                let ok = inv && match o {
                    Op::Load(p, _) => always && !clobber && !barrier && !stores.contains(&root(f, *p)),
                    // A trap may fire earlier as long as no I/O is skipped (see SPEC, "Traps").
                    Op::Check(..) => always && !clobber && !barrier,
                    // Division faults on zero, and its proof may depend on a guard inside the loop.
                    Op::Bin(BO::DivS | BO::DivU | BO::RemS | BO::RemU, _, y) => ci(f, *y).is_some_and(|c| c != 0 && c != -1),
                    o => o.pure(),
                };
                if !ok && matches!(o, Op::Check(..) | Op::OvBin(..) | Op::Call(..) | Op::Rt(..)) { barrier = true; }
                if ok { inside.remove(&v); f.blocks[pre].ins.push(v); } else { f.blocks[b].ins.push(v); }
            }
        }
    }
}
