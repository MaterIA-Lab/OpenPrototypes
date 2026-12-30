//! The proof kernel: the ONLY code trusted to accept a proof.
//!
//! A certificate shows that hypotheses H1 >= 0, ..., Hk >= 0 entail G >= 0 over the integers,
//! by refutation. The negated goal is -G - 1 >= 0. If non-negative multipliers exist with
//!     sum_i  m_i * (product of hypotheses in term i)  +  g * (-G - 1)  =  c,   c < 0,
//! the hypotheses and the negated goal cannot all hold, because the left side is >= 0.
//!
//! This file deliberately shares nothing with the prover: it has its own polynomial
//! arithmetic, every operation is overflow-checked, and any doubt means rejection.
use std::collections::BTreeMap;

/// Polynomial: sorted variable list (monomial) -> coefficient. The empty monomial is the constant.
pub type Raw = BTreeMap<Vec<u32>, i128>;

#[derive(Clone, Debug)]
pub struct Cert { pub terms: Vec<(i128, Vec<usize>)>, pub goal_mult: i128 }

fn mul(a: &Raw, b: &Raw) -> Option<Raw> {
    let mut r = Raw::new();
    for (ma, ca) in a {
        for (mb, cb) in b {
            let mut m = ma.clone();
            m.extend(mb);
            m.sort();
            let e = r.entry(m).or_insert(0);
            *e = e.checked_add(ca.checked_mul(*cb)?)?;
        }
    }
    Some(r)
}
fn add_scaled(acc: &mut Raw, k: i128, p: &Raw) -> Option<()> {
    for (m, c) in p {
        let e = acc.entry(m.clone()).or_insert(0);
        *e = e.checked_add(c.checked_mul(k)?)?;
    }
    Some(())
}

/// True only if `cert` proves `goal >= 0` from `hyps[i] >= 0`.
pub fn verify(hyps: &[Raw], goal: &Raw, cert: &Cert) -> bool {
    fn go(hyps: &[Raw], goal: &Raw, cert: &Cert) -> Option<bool> {
        let one = Raw::from([(vec![], 1)]);
        let mut acc = Raw::new();
        for (m, factors) in &cert.terms {
            if *m < 0 { return Some(false); }
            let mut prod = one.clone();
            for f in factors { prod = mul(&prod, hyps.get(*f)?)?; }
            add_scaled(&mut acc, *m, &prod)?;
        }
        if cert.goal_mult < 0 { return Some(false); }
        let mut neg = one.clone();
        neg.insert(vec![], -1);
        add_scaled(&mut neg, -1, goal)?;
        add_scaled(&mut acc, cert.goal_mult, &neg)?;
        let constant = acc.remove(&vec![]).unwrap_or(0);
        Some(constant < 0 && acc.values().all(|c| *c == 0))
    }
    go(hyps, goal, cert).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(t: &[(&[u32], i128)]) -> Raw { t.iter().map(|(m, c)| (m.to_vec(), *c)).collect() }
    #[test]
    fn accepts_a_valid_proof_and_rejects_tampering() {
        // i >= 0, n - 1 - i >= 0  |-  n - 1 >= 0
        let h = [p(&[(&[1], 1)]), p(&[(&[2], 1), (&[], -1), (&[1], -1)])];
        let g = p(&[(&[2], 1), (&[], -1)]);
        let ok = Cert { terms: vec![(1, vec![0]), (1, vec![1])], goal_mult: 1 };
        assert!(verify(&h, &g, &ok));
        assert!(!verify(&h, &g, &Cert { terms: vec![(1, vec![0])], goal_mult: 1 }));
        assert!(!verify(&h, &g, &Cert { terms: vec![(-1, vec![0]), (1, vec![1])], goal_mult: 1 }));
        assert!(!verify(&h, &g, &Cert { terms: vec![(1, vec![9])], goal_mult: 1 }));
        // n - 2 >= 0 does not follow
        assert!(!verify(&h, &p(&[(&[2], 1), (&[], -2)]), &ok));
        // the empty certificate proves nothing
        assert!(!verify(&h, &g, &Cert { terms: vec![], goal_mult: 0 }));
        // overflow is rejection, never acceptance
        assert!(!verify(&h, &g, &Cert { terms: vec![(i128::MAX, vec![1]), (i128::MAX, vec![1])], goal_mult: 1 }));
    }
}
