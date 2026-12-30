//! Loop vectoriser (AVX2). It needs no run-time alias or bounds tests: arrays with different
//! roots never overlap (`&mut` is exclusive) and every access is already proved.
//!
//! Handles innermost single-block counted loops whose only loop-carried value is the counter.
//! Floating-point results are bit-identical, because each lane does the scalar operations.
use crate::ir::*;
use crate::opt::{loops, root};
use std::collections::{HashMap, HashSet};

pub fn run(f: &mut Func) { for (h, body) in loops(f) { if body.len() == 1 { try_loop(f, h); } } }

enum Plan { Scalar, Vector }

fn try_loop(f: &mut Func, h: B) -> Option<()> {
    let bl = f.blocks[h].clone();
    let [iv] = bl.params[..] else { return None };
    let Term::Br(c, t, ta, exit, ea) = &bl.term else { return None };
    if *t != h || *exit == h { return None; }
    let Op::Cmp(CC::Lt, nx, bound) = f.ops[*c as usize] else { return None };
    let inside: HashSet<V> = bl.ins.iter().copied().chain([iv]).collect();
    let Op::Bin(BO::Add, x, one) = f.ops[nx as usize] else { return None };
    if x != iv || !matches!(f.ops[one as usize], Op::CI(1)) || ta[..] != [nx] || inside.contains(&bound) { return None; }
    if ea.iter().any(|a| inside.contains(a) && *a != nx) { return None; }
    // iv, or iv + constant
    let affine = |f: &Func, v: V| -> Option<i64> { if v == iv { return Some(0); } match f.ops[v as usize] { Op::Bin(BO::Add, a, k) if a == iv => if let Op::CI(c) = f.ops[k as usize] { Some(c) } else { None }, _ => None } };

    // Values that depend on loaded data become vectors; the rest is address arithmetic.
    let mut plan: HashMap<V, Plan> = HashMap::new();
    let mut lane = 0;
    let mut stores: Vec<(V, V, i64)> = vec![];
    let mut loads: Vec<(V, V, i64)> = vec![];
    let mut arith = false;
    for &v in &bl.ins {
        let is_v = |u: &V| matches!(plan.get(u), Some(Plan::Vector));
        let t = f.ty[v as usize];
        let p = match &f.ops[v as usize] {
            Op::Load(b, i) => { if inside.contains(b) { return None; } loads.push((root(f, *b), *b, affine(f, *i)?)); lane = lane.max(t.size()); Plan::Vector }
            Op::Store(p, b, i, x) => {
                if *p == P::I8 { return None; } // the byte pack saturates as unsigned
                if inside.contains(b) || (inside.contains(x) && !is_v(x) && !matches!(f.ops[*x as usize], Op::CI(_) | Op::CF(_))) { return None; }
                stores.push((root(f, *b), *b, affine(f, *i)?)); lane = lane.max(p.size()); Plan::Vector
            }
            Op::CI(_) | Op::CF(_) => Plan::Scalar,
            Op::Bin(o, a, b) if is_v(a) || is_v(b) => {
                let sz = t.size();
                let ok = match o {
                    BO::FAdd | BO::FSub | BO::FMul | BO::FDiv | BO::FMin | BO::FMax => true,
                    BO::Add | BO::Sub | BO::Add32 | BO::Sub32 | BO::Mul32 => { arith = true; true }
                    BO::And | BO::Or | BO::Xor => true,
                    BO::Mul => { arith = true; sz <= 4 }
                    BO::Shl | BO::Shr | BO::Sar | BO::Shl32 => { arith = true; is_v(a) && !(sz == 8 && *o == BO::Sar) && matches!(f.ops[*b as usize], Op::CI(_)) }
                    _ => false,
                };
                if !ok { return None; }
                lane = lane.max(sz); Plan::Vector
            }
            Op::Un(UO::Wrap, a) if is_v(a) => { arith = true; lane = lane.max(t.size()); Plan::Vector }
            Op::Un(UO::Sqrt, a) if is_v(a) => { lane = lane.max(t.size()); Plan::Vector }
            // A comparison is only allowed as the condition of a selection.
            Op::Cmp(cc, a, b) if is_v(a) || is_v(b) => { let ta = f.ty[*a as usize]; if matches!(cc, CC::B | CC::Be | CC::A | CC::Ae) || ta == P::U32 || ta.size() == 8 { return None; } arith = true; lane = lane.max(ta.size()); Plan::Vector }
            Op::Sel(c, _, _) if is_v(c) => { if !matches!(f.ops[*c as usize], Op::Cmp(..)) { return None; } arith = true; lane = lane.max(t.size()); Plan::Vector }
            Op::Bin(..) | Op::Cmp(..) | Op::Un(UO::Wrap, _) => Plan::Scalar,
            _ => return None,
        };
        plan.insert(v, p);
    }
    if stores.is_empty() { return None; }
    if arith && lane < 4 { lane = 4; }
    if lane == 2 { return None; }
    let vf = 32 / lane;
    // Every element type must be representable in the chosen lane.
    for &v in &bl.ins { if matches!(plan[&v], Plan::Vector) { let t = match &f.ops[v as usize] { Op::Store(p, ..) => *p, Op::Cmp(_, a, _) => f.ty[*a as usize], _ => f.ty[v as usize] }; if (lane == 8 && t.size() != 8) || (lane == 1 && t.size() != 1) || t == P::Ptr { return None; } if lane == 4 && t.size() == 2 { return None; } } }
    // Scalar in-loop values may only feed addresses, constants and the counter.
    for &v in &bl.ins { if matches!(plan[&v], Plan::Vector) { let us = match &f.ops[v as usize] { Op::Load(..) => vec![], Op::Store(_, _, _, x) => vec![*x], o => o.uses() };
        let cond = if let Op::Sel(c, ..) = &f.ops[v as usize] { Some(*c) } else { None };
        if us.iter().any(|u| Some(*u) != cond && matches!(f.ops[*u as usize], Op::Cmp(..))) || us[1.min(us.len())..].iter().any(|u| Some(*u) == cond && cond.is_some()) { return None; }
        for u in us { if inside.contains(&u) && !matches!(plan.get(&u), Some(Plan::Vector)) && !matches!(f.ops[u as usize], Op::CI(_) | Op::CF(_)) { return None; } } } }
    // Dependences: a stored array may only be read at the very same position.
    for (r, b, o) in &stores { for (r2, b2, o2) in loads.iter().chain(&stores) { if r == r2 && (b != b2 || o != o2) { return None; } } }

    // Build: guard -> preheader -> vector loop -> exit test -> scalar remainder (the old loop).
    let d = bl.depth;
    let base = f.blocks.len();
    let (guard, pre, vh, ve) = (base, base + 1, base + 2, base + 3);
    let ty = f.ty[iv as usize];
    for b in 0..base { if b != h { match &mut f.blocks[b].term { Term::Jmp(t, _) => if *t == h { *t = guard }, Term::Br(_, t, _, e, _) => { if *t == h { *t = guard } if *e == h { *e = guard } } _ => {} } } }
    let mk = |f: &mut Func, o: Op, t: P, l: i64| -> V { let v = f.val(o, t); f.lanes[v as usize] = l as u8; v };
    let g0 = mk(f, Op::Param, ty, 1);
    let k = mk(f, Op::CI(vf), ty, 1);
    let rem = mk(f, Op::Bin(BO::Sub, bound, g0), ty, 1);
    let gc = mk(f, Op::Cmp(CC::Ae, rem, k), P::Bool, 1);
    f.blocks.push(Block { params: vec![g0], ins: vec![k, rem, gc], term: Term::Br(gc, pre, vec![], h, vec![g0]), depth: d - 1 });
    let lim = mk(f, Op::Bin(BO::Sub, bound, k), ty, 1); // bound - vf >= g0, so it cannot wrap
    let mut pins = vec![lim];
    let i = mk(f, Op::Param, ty, 1);
    let mut m: HashMap<V, V> = HashMap::from([(iv, i)]);
    let mut splat: HashMap<V, V> = HashMap::new();
    let mut out = vec![];
    for &v in &bl.ins {
        let mut o = f.ops[v as usize].clone();
        let t = f.ty[v as usize];
        if matches!(plan[&v], Plan::Scalar) { if v == *c { continue; } o.map(&mut |x| *m.get(&x).unwrap_or(&x)); let n = mk(f, o, t, 1); m.insert(v, n); out.push(n); continue; }
        let mut vec_of = |f: &mut Func, x: V, m: &HashMap<V, V>| -> V {
            if inside.contains(&x) && matches!(plan[&x], Plan::Vector) { return m[&x]; }
            *splat.entry(x).or_insert_with(|| {
                let src = if inside.contains(&x) { let o = f.ops[x as usize].clone(); let t = f.ty[x as usize]; let n = mk(f, o, t, 1); pins.push(n); n } else { x };
                let t = f.ty[x as usize]; let s = mk(f, Op::VSplat(src), t, vf); pins.push(s); s
            })
        };
        let sc = |x: V, m: &HashMap<V, V>| *m.get(&x).unwrap_or(&x);
        let n = match o {
            Op::Load(b, x) => { let x = sc(x, &m); mk(f, Op::VLoad(b, x), t, vf) }
            Op::Store(p, b, x, y) => { let y = vec_of(f, y, &m); let x = sc(x, &m); mk(f, Op::VStore(p, b, x, y), P::Bool, vf) }
            Op::Bin(o @ (BO::Shl | BO::Shr | BO::Sar | BO::Shl32), a, b) => { let Op::CI(c) = f.ops[b as usize] else { unreachable!() }; let a = vec_of(f, a, &m); mk(f, Op::VShift(if o == BO::Shl32 { BO::Shl } else { o }, a, c as u8), t, vf) }
            Op::Bin(o, a, b) => { let (a, b) = (vec_of(f, a, &m), vec_of(f, b, &m)); let o = match o { BO::Add32 => BO::Add, BO::Sub32 => BO::Sub, BO::Mul32 => BO::Mul, o => o }; mk(f, Op::VBin(o, a, b), t, vf) }
            Op::Un(o, a) => { let a = vec_of(f, a, &m); mk(f, Op::VUn(o, a), t, vf) }
            Op::Cmp(..) => { m.insert(v, v); continue }
            Op::Sel(c, x, y) => { let Op::Cmp(cc, a, b) = f.ops[c as usize] else { unreachable!() }; let q = [a, b, x, y].map(|z| vec_of(f, z, &m)); mk(f, Op::VSel(cc, q), t, vf) }
            _ => unreachable!(),
        };
        m.insert(v, n); out.push(n);
    }
    let k2 = mk(f, Op::CI(vf), ty, 1);
    let ni = mk(f, Op::Bin(BO::Add, i, k2), ty, 1);
    let vc = mk(f, Op::Cmp(CC::Le, ni, lim), P::Bool, 1);
    out.extend([k2, ni, vc]);
    let e = mk(f, Op::Param, ty, 1);
    let ec = mk(f, Op::Cmp(CC::Lt, e, bound), P::Bool, 1);
    f.blocks.push(Block { params: vec![], ins: pins, term: Term::Jmp(vh, vec![g0]), depth: d - 1 });
    f.blocks.push(Block { params: vec![i], ins: out, term: Term::Br(vc, vh, vec![ni], ve, vec![ni]), depth: d });
    let ea = ea.iter().map(|a| if *a == nx { e } else { *a }).collect();
    f.blocks.push(Block { params: vec![e], ins: vec![ec], term: Term::Br(ec, h, vec![e], *exit, ea), depth: d - 1 });
    Some(())
}
