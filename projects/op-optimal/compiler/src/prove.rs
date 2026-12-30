//! Untrusted proof search: an exact rational simplex looks for the multipliers, over the
//! hypotheses and the of pairs of hypotheses (needed for non-linear indices such as `y*w + x < h*w`).
//! Whatever it finds is re-checked by `kernel::verify` before anybody relies on it.
use crate::kernel::{Cert, Raw};
use std::collections::BTreeSet;

pub type Poly = Raw;
pub fn cst(c: i128) -> Poly { if c == 0 { Poly::new() } else { Poly::from([(vec![], c)]) } }
pub fn atom(v: u32) -> Poly { Poly::from([(vec![v], 1)]) }
pub fn lin(a: &Poly, ka: i128, b: &Poly, kb: i128) -> Option<Poly> {
    let mut r = Poly::new();
    for (p, k) in [(a, ka), (b, kb)] {
        for (m, c) in p { let e = r.entry(m.clone()).or_insert(0); *e = e.checked_add(c.checked_mul(k)?)?; }
    }
    r.retain(|_, c| *c != 0);
    Some(r)
}
pub fn mul(a: &Poly, b: &Poly) -> Option<Poly> {
    let mut r = Poly::new();
    for (ma, ca) in a { for (mb, cb) in b {
        let mut m = ma.clone(); m.extend(mb); m.sort();
        let e = r.entry(m).or_insert(0); *e = e.checked_add(ca.checked_mul(*cb)?)?;
    } }
    r.retain(|_, c| *c != 0);
    Some(r)
}
pub fn as_const(p: &Poly) -> Option<i128> { match p.len() { 0 => Some(0), 1 => p.get(&vec![] as &Vec<u32>).copied(), _ => None } }

fn gcd(a: i128, b: i128) -> i128 { let (mut a, mut b) = (a.unsigned_abs(), b.unsigned_abs()); while b != 0 { (a, b) = (b, a % b); } a as i128 }

/// Exact fraction, denominator > 0. Overflow gives None and the search gives up.
#[derive(Clone, Copy, PartialEq)]
struct Q(i128, i128);
impl Q {
    fn new(n: i128, d: i128) -> Q { if d == 1 { return Q(n, 1); } let g = gcd(n, d); if d < 0 { Q(-n / g, -d / g) } else { Q(n / g, d / g) } }
    fn mul(self, o: Q) -> Option<Q> {
        if self.0 == 0 || o.0 == 0 { return Some(Q(0, 1)); }
        let (g, h) = (gcd(self.0, o.1), gcd(o.0, self.1));
        Some(Q::new((self.0 / g).checked_mul(o.0 / h)?, (self.1 / h).checked_mul(o.1 / g)?))
    }
    fn sub(self, o: Q) -> Option<Q> {
        if o.0 == 0 { return Some(self); }
        if self.1 == 1 && o.1 == 1 { return Some(Q(self.0.checked_sub(o.0)?, 1)); }
        let g = gcd(self.1, o.1);
        Some(Q::new(self.0.checked_mul(o.1 / g)?.checked_sub(o.0.checked_mul(self.1 / g)?)?, self.1.checked_mul(o.1 / g)?))
    }
    fn less(self, o: Q) -> Option<bool> { Some(self.0.checked_mul(o.1)? < o.0.checked_mul(self.1)?) }
}

/// Finds x >= 0 with sum_j x_j * col_j = (0, ..., 0, -1), where the last entry is the constant term.
fn simplex(cols: &[&Poly]) -> Option<Vec<(usize, i128)>> {
    let one: Vec<u32> = vec![];
    let mut mons: Vec<&Vec<u32>> = cols.iter().flat_map(|c| c.keys()).filter(|m| !m.is_empty()).collect::<BTreeSet<_>>().into_iter().collect();
    mons.push(&one);
    let (m, n) = (mons.len(), cols.len());
    // Tableau rows are monomials; the right-hand side is column n. Each row starts with an artificial basis variable.
    let mut t: Vec<Vec<Q>> = mons.iter().enumerate().map(|(i, k)| {
        let last = i == m - 1;
        let mut r: Vec<Q> = cols.iter().map(|c| { let v = c.get(*k).copied().unwrap_or(0); Q(if last { -v } else { v }, 1) }).collect();
        r.push(Q(last as i128, 1)); r
    }).collect();
    let mut basis: Vec<usize> = (0..m).map(|i| n + 1 + i).collect();
    // Phase-1 objective: the sum of the rows that still hold an artificial variable.
    let mut obj: Vec<Q> = vec![Q(0, 1); n + 1];
    for r in &t { for (o, x) in obj.iter_mut().zip(r) { *o = o.sub(Q(-x.0, x.1))?; } }
    for it in 0..400 {
        if obj[n].0 == 0 {
            let mut den = 1i128;
            for (i, b) in basis.iter().enumerate() { if *b < n { let d = t[i][n].1; den = (den / gcd(den, d)).checked_mul(d)?; } }
            return basis.iter().enumerate().filter(|(i, b)| **b < n && t[*i][n].0 != 0).map(|(i, b)| Some((*b, t[i][n].0.checked_mul(den / t[i][n].1)?))).collect();
        }
        let pos = (0..n).filter(|&j| obj[j].0 > 0);
        // Largest gain first; Bland's rule later, so degenerate problems still terminate.
        let e = if it < 60 { pos.max_by(|&a, &b| (obj[a].0 as f64 / obj[a].1 as f64).total_cmp(&(obj[b].0 as f64 / obj[b].1 as f64)))? } else { let mut p = pos; p.next()? };
        let mut out: Option<(usize, Q)> = None;
        for i in 0..m { if t[i][e].0 > 0 {
            let r = t[i][n].mul(Q(t[i][e].1, t[i][e].0))?;
            let better = match out { None => true, Some((k, q)) => r.less(q)? || (r == q && basis[i] < basis[k]) };
            if better { out = Some((i, r)); }
        } }
        let (k, _) = out?;
        let inv = Q(t[k][e].1, t[k][e].0);
        for x in t[k].iter_mut() { *x = x.mul(inv)?; }
        let piv = t[k].clone();
        for (i, r) in t.iter_mut().enumerate() { if i != k && r[e].0 != 0 { let f = r[e]; for (x, p) in r.iter_mut().zip(&piv) { if p.0 != 0 { *x = x.sub(f.mul(*p)?)?; } } } }
        let f = obj[e];
        for (x, p) in obj.iter_mut().zip(&piv) { if p.0 != 0 { *x = x.sub(f.mul(*p)?)?; } }
        basis[k] = e;
    }
    None
}

/// Finds a certificate for `hyps |- goal >= 0`.
pub fn prove(hyps: &[Poly], goal: &Poly) -> Option<Cert> {
    let mut neg = lin(goal, -1, &Poly::new(), 0)?;
    neg = lin(&neg, 1, &cst(1), -1)?;
    if let Some(c) = as_const(&neg) { if c < 0 { return Some(Cert { terms: vec![], goal_mult: 1 }); } }
    // Relevance: hypotheses connected to the goal through shared variables.
    let mut vars: BTreeSet<u32> = neg.keys().flatten().copied().collect();
    let mut sel: Vec<usize> = vec![];
    for round in 0..4 {
        let mut add = vec![];
        for (i, h) in hyps.iter().enumerate() {
            if !sel.contains(&i) && h.keys().flatten().any(|v| vars.contains(v)) { add.push(i); }
        }
        if add.is_empty() || (round > 1 && sel.len() + add.len() > 60) { break; }
        for &i in &add { vars.extend(hyps[i].keys().flatten()); }
        sel.extend(add);
        if let Some(c) = attempt(hyps, &sel, &neg) { return Some(c); }
    }
    attempt(hyps, &sel, &neg)
}

fn attempt(hyps: &[Poly], sel: &[usize], neg: &Poly) -> Option<Cert> {
    let mut src: Vec<Vec<usize>> = sel.iter().map(|&i| vec![i]).collect();
    let mut prods: Vec<Poly> = vec![];
    let nl: BTreeSet<&Vec<u32>> = neg.keys().chain(sel.iter().flat_map(|&i| hyps[i].keys())).filter(|m| m.len() > 1).collect();
    if !nl.is_empty() {
        let nlv: BTreeSet<u32> = nl.iter().flat_map(|m| m.iter()).copied().collect();
        // Constants near the type limits only add noise to products.
        let cand: Vec<usize> = sel.iter().copied().filter(|&i| hyps[i].keys().all(|m| m.len() <= 1)
            && hyps[i].keys().flatten().any(|v| nlv.contains(v)) && hyps[i].values().all(|c| c.abs() < 1 << 40)).take(40).collect();
        for (x, &i) in cand.iter().enumerate() { for &j in &cand[x..] {
            if let Some(p) = mul(&hyps[i], &hyps[j]) {
                if p.keys().all(|m| m.len() <= 1 || nl.contains(m)) && p.keys().any(|m| m.len() > 1) { prods.push(p); src.push(vec![i, j]); }
            }
        } }
    }
    let mut cols: Vec<&Poly> = sel.iter().map(|&i| &hyps[i]).collect();
    cols.extend(&prods);
    cols.push(neg);
    let g = src.len();
    let sol = simplex(&cols)?;
    Some(Cert { goal_mult: sol.iter().find(|s| s.0 == g).map_or(0, |s| s.1), terms: sol.iter().filter(|s| s.0 != g).map(|(i, m)| (*m, src[*i].clone())).collect() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::verify;
    #[test]
    fn row_major_index_is_in_bounds() {
        // 0<=y<h, 0<=x<w |- y*w + x < h*w
        let (y, x, h, w) = (atom(1), atom(2), atom(3), atom(4));
        let m1 = |a: &Poly, b: &Poly| lin(&lin(a, 1, b, -1).unwrap(), 1, &cst(1), -1).unwrap();
        let hy = [y.clone(), m1(&h, &y), x.clone(), m1(&w, &x), w.clone()];
        let g = m1(&mul(&h, &w).unwrap(), &lin(&mul(&y, &w).unwrap(), 1, &x, 1).unwrap());
        let c = prove(&hy, &g).expect("provable");
        assert!(verify(&hy, &g, &c));
        assert!(prove(&hy[..4], &lin(&g, 1, &cst(1), -1).unwrap()).is_none(), "off by one must not be provable");
    }
}
