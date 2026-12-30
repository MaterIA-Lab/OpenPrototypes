//! Type checking, proof obligations and lowering to SSA, in one walk over the tree.
//!
//! Every operation that can go wrong creates an obligation. The prover tries to discharge it;
//! an accepted certificate removes the runtime check. Otherwise the check stays in the program,
//! and the function must declare the `trap` effect. Nothing is ever silently assumed.
use crate::ast::*;
use crate::ir::{self, Func, Op, Rt, Term, BO, CC, Ov, UO, V};
use crate::kernel;
use crate::prove::{self, atom, cst, lin, Poly};
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Clone, Debug)]
struct Sc { p: P, lo: Option<V>, hi: Option<V> }
#[derive(Clone, Debug)]
enum Bind { S { v: V, ty: Sc, mutable: bool }, A { ptr: V, len: V, elem: Sc, mutable: bool } }
type Env = Vec<(String, Bind)>;

#[derive(Clone, Debug)]
pub struct Trap { pub what: String, pub pos: Pos, pub std: bool }
#[derive(Default, Debug)]
pub struct Stats { pub proved: usize, pub trivial: usize, pub checked: usize }
pub struct FnReport { pub name: String, pub std: bool, pub proved: usize, pub trivial: usize, pub pending: Vec<(Pos, String)> }
pub struct Module { pub fns: Vec<Func>, pub traps: Vec<Trap>, pub strs: Vec<Vec<u8>>, pub report: Vec<FnReport> }

struct Loop { brk: ir::B, cont: ir::B, vars: Vec<usize>, env_len: usize, regions: usize, has_break: bool, inv: Vec<Expr>, step: Option<(V, V)> }

struct Cx<'a> {
    prog: &'a Program, ids: &'a HashMap<String, usize>, consts: &'a HashMap<String, (P, EK)>,
    traps: &'a mut Vec<Trap>, strs: &'a mut Vec<Vec<u8>>,
    decl: &'a Fn, f: Func, cur: ir::B, dead: bool, depth: u32,
    env: Env, facts: Vec<Poly>, poly: Vec<Poly>, itv: Vec<(i128, i128)>, names: HashMap<V, String>,
    loops: Vec<Loop>, regions: Vec<V>, stats: Stats, pending: Vec<(Pos, String)>, ghost: bool,
    /// Evaluating a contract the other side already checked: obligations become facts.
    trust: bool,
}
type R<T> = Res<T>;

pub fn lower(prog: &Program) -> Result<Module, Vec<Diag>> {
    let mut errs = vec![];
    let (mut ids, mut consts) = (HashMap::new(), HashMap::new());
    for (n, p, e) in &prog.consts {
        let ok = match &e.k { EK::Int(v) => p.int() && *v >= p.range().0 && *v <= p.range().1, EK::Float(_) => p.float(), EK::Bool(_) => *p == P::Bool, _ => false };
        if !ok { errs.push(Diag { code: "E-CONST", pos: e.pos, msg: format!("constant `{n}` must be a literal that fits {}", p.name()), notes: vec![] }); }
        if consts.insert(n.clone(), (*p, e.k.clone())).is_some() { errs.push(Diag { code: "E-NAME", pos: e.pos, msg: format!("duplicate constant `{n}`"), notes: vec![] }); }
    }
    for (i, f) in prog.fns.iter().enumerate() {
        if ids.insert(f.name.clone(), i).is_some() || BUILTINS.contains(&f.name.as_str()) { errs.push(Diag { code: "E-NAME", pos: f.pos, msg: format!("duplicate function `{}`", f.name), notes: vec![] }); }
    }
    let mut m = Module { fns: vec![], traps: vec![], strs: vec![], report: vec![] };
    for d in &prog.fns {
        let mut cx = Cx { prog, ids: &ids, consts: &consts, traps: &mut m.traps, strs: &mut m.strs, decl: d, f: Func::new(&d.name, d.ret.as_ref().map(|t| t.p)), cur: 0, dead: false, depth: 0,
            env: vec![], facts: vec![], poly: vec![], itv: vec![], names: HashMap::new(), loops: vec![], regions: vec![], stats: Stats::default(), pending: vec![], ghost: false, trust: false };
        match cx.func() {
            Ok(()) => {
                m.report.push(FnReport { name: d.name.clone(), std: d.std, proved: cx.stats.proved, trivial: cx.stats.trivial, pending: cx.pending });
                m.fns.push(cx.f);
            }
            Err(e) => errs.push(e),
        }
    }
    if errs.is_empty() { Ok(m) } else { Err(errs) }
}

pub const BUILTINS: &[&str] = &["sqrt", "min", "max", "select", "sys_write", "sys_read", "clock_ns", "bits", "from_bits"];

fn assigned(b: &[Stmt], out: &mut HashSet<String>) {
    for s in b { match &s.k {
        SK::Assign(n, _) => { out.insert(n.clone()); }
        SK::If(_, a, b) => { assigned(a, out); assigned(b, out) }
        SK::While(_, _, b) | SK::Region(b) | SK::For { body: b, .. } => assigned(b, out),
        _ => {}
    } }
}
fn hull(a: (i128, i128), b: (i128, i128)) -> (i128, i128) { (a.0.min(b.0), a.1.max(b.1)) }

impl<'a> Cx<'a> {
    // ---- values -----------------------------------------------------------
    fn note(&mut self, v: V, p: Poly, itv: (i128, i128)) {
        let i = v as usize;
        while self.poly.len() <= i { let k = self.poly.len() as u32; self.poly.push(atom(k)); self.itv.push(self.f.ty[k as usize].range()); }
        self.poly[i] = p; self.itv[i] = itv;
    }
    fn emit(&mut self, op: Op, ty: P) -> V {
        let v = self.f.val(op, ty);
        if !self.dead { let c = self.cur; self.f.blocks[c].ins.push(v); }
        self.note(v, atom(v), ty.range());
        v
    }
    fn int(&mut self, c: i128, p: P) -> V {
        let v = self.emit(Op::CI(c as u64 as i64), p);
        self.note(v, cst(c), (c, c));
        v
    }
    fn fresh(&mut self, ty: P, name: &str) -> V { let v = self.f.val(Op::Param, ty); self.note(v, atom(v), ty.range()); self.names.insert(v, name.into()); v }
    fn p(&self, v: V) -> Poly { self.poly[v as usize].clone() }
    /// An empty interval means unreachable code (an operation that always traps); fall back to the type.
    fn iv(&self, v: V) -> (i128, i128) { let i = self.itv[v as usize]; if i.0 > i.1 { self.f.ty[v as usize].range() } else { i } }
    fn block(&mut self) -> ir::B { self.f.blocks.push(ir::Block { depth: self.depth, ..Default::default() }); self.f.blocks.len() - 1 }
    fn term(&mut self, t: Term) { if !self.dead { let c = self.cur; self.f.blocks[c].term = t; } self.dead = true; }
    fn enter(&mut self, b: ir::B) { self.cur = b; self.dead = false; }

    // ---- proofs -----------------------------------------------------------
    /// a - b - strict >= 0
    fn diff(&self, a: V, b: V, strict: bool) -> Option<Poly> { lin(&lin(&self.p(a), 1, &self.p(b), -1)?, 1, &cst(1), -(strict as i128)) }
    fn fact(&mut self, p: Option<Poly>) { if let Some(p) = p { if prove::as_const(&p).is_none_or(|c| c < 0) && !self.facts.contains(&p) { self.facts.push(p); } } }
    fn entails(&self, g: &Poly) -> Option<bool> {
        // Some(true): needs hypotheses. Some(false): arithmetic only (a constant goal).
        if let Some(c) = prove::as_const(g) { return if c >= 0 { Some(false) } else if self.facts.is_empty() { None } else { self.search(g) }; }
        self.search(g)
    }
    fn search(&self, g: &Poly) -> Option<bool> {
        let mut hyps = self.facts.clone();
        let atoms: BTreeSet<u32> = g.keys().chain(hyps.iter().flat_map(|h| h.keys())).flatten().copied().collect();
        for a in atoms {
            let (lo, hi) = self.iv(a);
            hyps.extend(lin(&atom(a), 1, &cst(1), -lo)); hyps.extend(lin(&atom(a), -1, &cst(1), hi));
        }
        let c = prove::prove(&hyps, g)?;
        // The kernel decides. The search is not trusted.
        if kernel::verify(&hyps, g, &c) { Some(true) } else { None }
    }
    fn show(&self, p: &Poly) -> String {
        let mut s = String::new();
        for (m, c) in p.iter().rev() {
            let n = m.iter().map(|v| self.names.get(v).cloned().unwrap_or(format!("#{v}"))).collect::<Vec<_>>().join("*");
            let sep = if s.is_empty() { if *c < 0 { "-" } else { "" } } else if *c < 0 { " - " } else { " + " };
            let a = c.unsigned_abs();
            s += sep; s += &if n.is_empty() { a.to_string() } else if a == 1 { n } else { format!("{a}*{n}") };
        }
        if s.is_empty() { "0".into() } else { s }
    }
    /// Obligation `a cc b`. Proved: no code. Not proved: a runtime check, and the `trap` effect.
    fn require(&mut self, cc: CC, a: V, b: V, what: &str, pos: Pos) -> R<()> {
        let goals = match cc {
            CC::Ge => vec![self.diff(a, b, false)], CC::Gt => vec![self.diff(a, b, true)],
            CC::Le => vec![self.diff(b, a, false)], CC::Lt => vec![self.diff(b, a, true)],
            CC::Eq => vec![self.diff(a, b, false), self.diff(b, a, false)],
            _ => vec![None],
        };
        if self.trust { for g in goals { self.fact(g); } return Ok(()); }
        let mut res = vec![];
        for g in &goals { res.push(g.as_ref().and_then(|g| self.entails(g))); }
        if cc == CC::Ne { for (x, y) in [(a, b), (b, a)] { if let Some(g) = self.diff(x, y, true) { if let Some(r) = self.entails(&g) { res = vec![Some(r)]; } } } }
        if self.dead { return Ok(()); }
        if res.iter().all(|r| r.is_some()) { if res.iter().any(|r| *r == Some(true)) { self.stats.proved += 1 } else { self.stats.trivial += 1 } return Ok(()); }
        let miss = goals.iter().zip(&res).find(|(_, r)| r.is_none()).and_then(|(g, _)| g.as_ref()).map(|g| self.show(g));
        // A 64-bit unsigned compare is only meaningful if the signed side is not negative.
        for (x, y) in [(a, b), (b, a)] {
            if self.f.ty[x as usize] == P::U64 && self.f.ty[y as usize] != P::U64 && self.iv(y).0 < 0 && !self.entails(&self.p(y)).is_some() {
                return err("E-PROOF", pos, format!("cannot prove {what}, and it cannot be checked at run time: it compares u64 with a signed value that may be negative"));
            }
        }
        self.pend(what, pos, miss)?;
        let uns = self.f.ty[a as usize] == P::U64 || self.f.ty[b as usize] == P::U64;
        // An exact u32 product can exceed i64::MAX; it is never negative, so compare it unsigned.
        let uns = uns || self.iv(a).1 > i64::MAX as i128 || self.iv(b).1 > i64::MAX as i128;
        let c = self.emit(Op::Cmp(ucc(cc, uns), a, b), P::Bool);
        let t = self.trap(what, pos);
        self.emit(Op::Check(c, t), P::Bool);
        for g in goals { self.fact(g); }
        Ok(())
    }
    fn trap(&mut self, what: &str, pos: Pos) -> u32 { self.traps.push(Trap { what: what.into(), pos, std: self.decl.std }); (self.traps.len() - 1) as u32 }
    fn pend(&mut self, what: &str, pos: Pos, goal: Option<String>) -> R<()> {
        if self.ghost { return Err(Diag { code: "E-PROOF", pos, msg: format!("cannot prove {what}"), notes: goal.into_iter().map(|g| format!("needed: {g} >= 0")).collect() }); }
        if !self.decl.effects.iter().any(|e| e == "trap") {
            let mut notes: Vec<String> = goal.into_iter().map(|g| format!("needed: {g} >= 0")).collect();
            notes.extend(self.facts.iter().rev().take(12).map(|f| format!("known: {} >= 0", self.show(f))));
            notes.push(format!("fix: add a `requires`, `invariant`, range type or `check`; or declare `effects trap` on `{}` to keep a runtime check", self.decl.name));
            return Err(Diag { code: "E-PROOF", pos, msg: format!("cannot prove {what}"), notes });
        }
        self.pending.push((pos, what.to_string()));
        self.stats.checked += 1;
        Ok(())
    }

    // ---- types ------------------------------------------------------------
    fn sty(&mut self, t: &STy) -> R<Sc> {
        let mut side = |e: &Option<Expr>| -> R<Option<V>> { e.as_ref().map(|e| self.spec_int(e)).transpose() };
        Ok(Sc { p: t.p, lo: side(&t.lo)?, hi: side(&t.hi)? })
    }
    fn spec_int(&mut self, e: &Expr) -> R<V> {
        let v = self.expr(e, Some(P::I64))?;
        if !self.f.ty[v as usize].int() { return err("E-TYPE", e.pos, "expected an integer"); }
        Ok(v)
    }
    /// Facts that hold for any value of this type.
    fn assume_ty(&mut self, v: V, t: &Sc) {
        if let Some(l) = t.lo { let d = self.diff(v, l, false); self.fact(d); let x = self.iv(l).0; let i = &mut self.itv[v as usize]; i.0 = i.0.max(x); }
        if let Some(h) = t.hi { let d = self.diff(h, v, true); self.fact(d); let x = self.iv(h).1 - 1; let i = &mut self.itv[v as usize]; i.1 = i.1.min(x); }
    }
    fn fits(&mut self, v: V, t: &Sc, what: &str, pos: Pos) -> R<()> {
        let have = self.f.ty[v as usize];
        if have != t.p { return err("E-TYPE", pos, format!("expected {}, found {}; conversions are explicit: `{}(...)`", t.p.name(), have.name(), t.p.name())); }
        if let Some(l) = t.lo { self.require(CC::Ge, v, l, &format!("{what}: lower bound of its range type"), pos)?; }
        if let Some(h) = t.hi { self.require(CC::Lt, v, h, &format!("{what}: upper bound of its range type"), pos)?; }
        Ok(())
    }

    // ---- functions --------------------------------------------------------
    fn declare(&mut self, n: &str, b: Bind, pos: Pos) -> R<()> {
        if self.env.iter().any(|(m, _)| m == n) || self.consts.contains_key(n) { return err("E-NAME", pos, format!("`{n}` is already defined; shadowing is not allowed")); }
        self.env.push((n.into(), b)); Ok(())
    }
    fn func(&mut self) -> R<()> {
        let d = self.decl;
        // Scalars first, so array types can mention any scalar parameter.
        // The caller has proved or checked the contract, including its arithmetic.
        self.trust = true;
        let vals: Vec<V> = d.params.iter().map(|(n, t)| { let v = self.fresh(match t { Ty::S(s) => s.p, _ => P::Ptr }, n); self.f.params.push(v); v }).collect();
        for ((n, t), v) in d.params.iter().zip(&vals) { if let Ty::S(s) = t { self.declare(n, Bind::S { v: *v, ty: Sc { p: s.p, lo: None, hi: None }, mutable: false }, d.pos)?; } }
        for ((_, t), v) in d.params.iter().zip(&vals) { if let Ty::S(s) = t { let sc = self.sty(s)?; self.assume_ty(*v, &sc); } }
        for r in &d.requires { self.contract_ok(r)?; self.assume(r, true); }
        for ((n, t), v) in d.params.iter().zip(&vals) { if let Ty::Arr { mutable, elem, len } = t {
            let e = self.sty(elem)?; let l = self.spec_int(len)?;
            let (zero, cap) = (self.int(0, P::I64), self.int(1 << 40, P::I64)); let (f, g) = (self.diff(l, zero, false), self.diff(cap, l, false)); self.fact(f); self.fact(g);
            self.declare(n, Bind::A { ptr: *v, len: l, elem: e, mutable: *mutable }, d.pos)?;
        } }
        self.trust = false;
        self.stmts(&d.body)?;
        if !self.dead { if d.ret.is_some() { return err("E-TYPE", d.pos, format!("`{}` can end without returning a value", d.name)); } self.ret(None, d.pos)?; }
        Ok(())
    }
    fn contract_ok(&mut self, e: &Expr) -> R<()> {
        // Type-check the contract; its own arithmetic must be provable or simple enough not to matter.
        let (c, dead) = (self.cur, self.dead);
        let tmp = self.block(); self.enter(tmp);
        let r = self.expr(e, Some(P::Bool)); self.cur = c; self.dead = dead;
        let v = r?;
        if self.f.ty[v as usize] != P::Bool { return err("E-TYPE", e.pos, "a contract must be a bool"); }
        Ok(())
    }
    fn ret(&mut self, v: Option<V>, pos: Pos) -> R<()> {
        let d = self.decl;
        if let (Some(v), Some(t)) = (v, &d.ret) {
            // Contracts speak about parameters, which are immutable, so the current env is enough.
            let sc = self.sty(t)?;
            self.fits(v, &sc, "return value", pos)?;
            if !d.ensures.is_empty() {
                let env = self.env.clone();
                self.env.push(("result".into(), Bind::S { v, ty: Sc { p: t.p, lo: None, hi: None }, mutable: false }));
                for e in &d.ensures { self.demand(e, "postcondition (ensures)", pos)?; }
                self.env = env;
            }
        }
        if let Some(&m) = self.regions.first() { self.emit(Op::Rt(Rt::Reset, vec![m], 0), P::Bool); }
        self.term(Term::Ret(v));
        Ok(())
    }

    // ---- logic ------------------------------------------------------------
    /// Mathematical value of an expression, if it is a polynomial over known values. Emits nothing.
    fn math(&self, e: &Expr) -> Option<Poly> {
        Some(match &e.k {
            EK::Int(c) => cst(*c),
            EK::Var(n) => match self.env.iter().rev().find(|(m, _)| m == n) {
                Some((_, Bind::S { v, .. })) if self.f.ty[*v as usize].int() => self.p(*v),
                None => match self.consts.get(n)? { (p, EK::Int(c)) if p.int() => cst(*c), _ => return None },
                _ => return None,
            },
            EK::Neg(a) => lin(&self.math(a)?, -1, &Poly::new(), 0)?,
            EK::Cast(p, false, a) if p.int() => self.math(a)?,
            EK::Bin(BinOp::Add, a, b) => lin(&self.math(a)?, 1, &self.math(b)?, 1)?,
            EK::Bin(BinOp::Sub, a, b) => lin(&self.math(a)?, 1, &self.math(b)?, -1)?,
            EK::Bin(BinOp::Mul, a, b) => prove::mul(&self.math(a)?, &self.math(b)?)?,
            _ => return None,
        })
    }
    /// Adds what is learned from `e` being true (or false).
    fn assume(&mut self, e: &Expr, truth: bool) {
        use BinOp::*;
        match &e.k {
            EK::Not(a) => self.assume(a, !truth),
            EK::Bin(LAnd, a, b) if truth => { self.assume(a, true); self.assume(b, true) }
            EK::Bin(LOr, a, b) if !truth => { self.assume(a, false); self.assume(b, false) }
            EK::Bin(op, a, b) => {
                let (Some(x), Some(y)) = (self.math(a), self.math(b)) else { return };
                let op = if truth { *op } else { match op { Lt => Ge, Ge => Lt, Gt => Le, Le => Gt, Eq => Ne, Ne => Eq, _ => return } };
                if op == Ne {
                    // x != y sharpens a known x <= y into x < y.
                    for (a, b) in [(&x, &y), (&y, &x)] { if let Some(d) = lin(a, 1, b, -1) { if self.entails(&d).is_some() { let s = lin(&d, 1, &cst(1), -1); self.fact(s); } } }
                    return;
                }
                let mut ge = |a: &Poly, b: &Poly, s: i128| { let d = lin(a, 1, b, -1).and_then(|d| lin(&d, 1, &cst(1), -s)); self.fact(d) };
                match op { Lt => ge(&y, &x, 1), Le => ge(&y, &x, 0), Gt => ge(&x, &y, 1), Ge => ge(&x, &y, 0), Eq => { ge(&x, &y, 0); ge(&y, &x, 0) } _ => {} }
            }
            _ => {}
        }
    }
    /// Obligation given as a source expression, in the current environment.
    fn demand(&mut self, e: &Expr, what: &str, pos: Pos) -> R<()> {
        use BinOp::*;
        if let EK::Bin(LAnd, a, b) = &e.k { self.demand(a, what, pos)?; return self.demand(b, what, pos); }
        if let EK::Bin(op @ (Lt | Le | Gt | Ge | Eq | Ne), a, b) = &e.k {
            let (x, y) = self.pair(a, b)?;
            if self.f.ty[x as usize].int() {
                let cc = match op { Lt => CC::Lt, Le => CC::Le, Gt => CC::Gt, Ge => CC::Ge, Eq => CC::Eq, _ => CC::Ne };
                return self.require(cc, x, y, what, pos);
            }
        }
        let v = self.expr(e, Some(P::Bool))?;
        self.pend(what, pos, None)?;
        let t = self.trap(what, pos);
        self.emit(Op::Check(v, t), P::Bool);
        self.assume(e, true);
        Ok(())
    }

    // ---- statements -------------------------------------------------------
    fn stmts(&mut self, b: &[Stmt]) -> R<()> {
        for s in b {
            if self.dead { return err("E-DEAD", s.pos, "unreachable statement"); }
            self.stmt(s)?;
        }
        Ok(())
    }
    fn scoped(&mut self, b: &[Stmt]) -> R<()> { let n = self.env.len(); self.stmts(b)?; self.env.truncate(n); Ok(()) }
    fn find(&self, n: &str, pos: Pos) -> R<usize> { self.env.iter().rposition(|(m, _)| m == n).ok_or(Diag { code: "E-NAME", pos, msg: format!("unknown name `{n}`"), notes: vec![] }) }
    fn array(&self, n: &str, pos: Pos) -> R<(V, V, Sc, bool)> {
        match &self.env[self.find(n, pos)?].1 { Bind::A { ptr, len, elem, mutable } => Ok((*ptr, *len, elem.clone(), *mutable)), _ => err("E-TYPE", pos, format!("`{n}` is not an array")) }
    }
    fn index(&mut self, n: &str, i: &Expr, pos: Pos) -> R<(V, V, Sc, bool)> {
        let (ptr, len, elem, m) = self.array(n, pos)?;
        let i = self.expr(i, Some(P::I64))?;
        if !self.f.ty[i as usize].int() { return err("E-TYPE", pos, "an index must be an integer"); }
        let zero = self.int(0, self.f.ty[i as usize]);
        self.require(CC::Ge, i, zero, &format!("index into `{n}` is not negative"), pos)?;
        self.require(CC::Lt, i, len, &format!("index into `{n}` is below its length"), pos)?;
        Ok((ptr, i, elem, m))
    }
    fn cur_vals(&self, vars: &[usize]) -> Vec<V> { vars.iter().map(|&i| match &self.env[i].1 { Bind::S { v, .. } => *v, _ => unreachable!() }).collect() }
    /// Gives each variable a fresh block parameter, knowing only what its type guarantees.
    fn havoc(&mut self, vars: &[usize]) -> Vec<V> {
        let mut out = vec![];
        for &i in vars {
            let n = self.env[i].0.clone();
            let Bind::S { ty, .. } = self.env[i].1.clone() else { unreachable!() };
            let v = self.fresh(ty.p, &n);
            self.assume_ty(v, &ty);
            if let Bind::S { v: x, .. } = &mut self.env[i].1 { *x = v; }
            out.push(v);
        }
        out
    }
    fn loop_vars(&self, b: &[Stmt]) -> Vec<usize> {
        let mut s = HashSet::new(); assigned(b, &mut s);
        (0..self.env.len()).filter(|&i| s.contains(&self.env[i].0) && matches!(self.env[i].1, Bind::S { mutable: true, .. })).collect()
    }
    fn stmt(&mut self, s: &Stmt) -> R<()> {
        let pos = s.pos;
        match &s.k {
            SK::Let { name, mutable, ty, init } => {
                let sc = ty.as_ref().map(|t| self.sty(t)).transpose()?;
                let v = self.expr(init, sc.as_ref().map(|t| t.p))?;
                let sc = match sc { Some(sc) => { self.fits(v, &sc, &format!("initial value of `{name}`"), pos)?; sc } None => Sc { p: self.f.ty[v as usize], lo: None, hi: None } };
                if self.poly[v as usize] == atom(v) { self.names.entry(v).or_insert(name.clone()); }
                self.declare(name, Bind::S { v, ty: sc, mutable: *mutable }, pos)
            }
            SK::Alloc { name, elem, len } => {
                if self.regions.is_empty() { return err("E-REGION", pos, "`alloc` must be inside a `region` block of the same function"); }
                if !self.decl.effects.iter().any(|e| e == "alloc") { return err("E-EFFECT", pos, format!("`{}` allocates; declare `effects alloc`", self.decl.name)); }
                let e = self.sty(elem)?; let l = self.spec_int(len)?;
                let (z, cap) = (self.int(0, P::I64), self.int(1 << 40, P::I64));
                self.require(CC::Ge, l, z, "allocation length is not negative", pos)?;
                self.require(CC::Le, l, cap, "allocation length is at most 2^40", pos)?;
                // Memory starts zeroed, so zero must belong to the element type.
                let ze = self.int(0, e.p);
                if e.lo.is_some() || e.hi.is_some() { self.fits(ze, &e, "zero-initialised element", pos)?; }
                let sz = self.int(e.p.size() as i128, P::I64);
                let bytes = self.emit(Op::Bin(BO::Mul, l, sz), P::I64);
                let t = self.trap("out of memory", pos);
                let ptr = self.emit(Op::Rt(Rt::Alloc, vec![bytes], t), P::Ptr);
                self.declare(name, Bind::A { ptr, len: l, elem: e, mutable: true }, pos)
            }
            SK::Assign(n, e) => {
                let i = self.find(n, pos)?;
                let Bind::S { ty, mutable, .. } = self.env[i].1.clone() else { return err("E-TYPE", pos, format!("`{n}` is an array")) };
                if !mutable { return err("E-MUT", pos, format!("`{n}` is immutable; declare it with `var`")); }
                let v = self.expr(e, Some(ty.p))?;
                self.fits(v, &ty, &format!("value assigned to `{n}`"), pos)?;
                if let Bind::S { v: x, .. } = &mut self.env[i].1 { *x = v; }
                Ok(())
            }
            SK::Store(n, i, e) => {
                let (ptr, i, elem, m) = self.index(n, i, pos)?;
                if !m { return err("E-MUT", pos, format!("`{n}` is a shared array; take it as `&mut`")); }
                let v = self.expr(e, Some(elem.p))?;
                self.fits(v, &elem, &format!("element stored in `{n}`"), pos)?;
                self.emit(Op::Store(elem.p, ptr, i, v), P::Bool);
                Ok(())
            }
            SK::If(c, a, b) => {
                let (bt, bf) = (self.block(), self.block());
                let env0 = self.env.clone();
                let nf = self.facts.len();
                self.branch(c, bt, bf)?;
                self.enter(bt); self.assume(c, true); self.scoped(a)?;
                let (ea, da, ca, fa) = (std::mem::replace(&mut self.env, env0.clone()), self.dead, self.cur, self.facts.split_off(nf));
                self.enter(bf); self.assume(c, false); self.scoped(b)?;
                match (da, self.dead) {
                    (true, _) => {}
                    (false, true) => { self.env = ea; self.facts.truncate(nf); self.facts.extend(fa); self.enter(ca); }
                    _ => {
                        let eb = std::mem::replace(&mut self.env, env0);
                        self.facts.truncate(nf);
                        let cb = self.cur;
                        let j = self.block();
                        let val = |b: &Bind| if let Bind::S { v, .. } = b { *v } else { 0 };
                        let vars: Vec<usize> = (0..self.env.len()).filter(|&i| val(&ea[i].1) != val(&eb[i].1)).collect();
                        let (va, vb): (Vec<V>, Vec<V>) = (vars.iter().map(|&i| val(&ea[i].1)).collect(), vars.iter().map(|&i| val(&eb[i].1)).collect());
                        self.enter(ca); self.term(Term::Jmp(j, va.clone()));
                        self.enter(cb); self.term(Term::Jmp(j, vb.clone()));
                        let ps = self.havoc(&vars);
                        for ((&p, &x), &y) in ps.iter().zip(&va).zip(&vb) { let h = hull(self.iv(x), self.iv(y)); let i = &mut self.itv[p as usize]; *i = (i.0.max(h.0), i.1.min(h.1)); }
                        self.f.blocks[j].params = ps;
                        self.enter(j);
                    }
                }
                Ok(())
            }
            SK::While(c, inv, body) => {
                let vars = self.loop_vars(body);
                for e in inv { self.demand(e, "loop invariant on entry", pos)?; }
                let nf = self.facts.len();
                self.depth += 1; let (head, cont) = (self.block(), self.block()); self.depth -= 1;
                let exit = self.block();
                let init = self.cur_vals(&vars);
                self.branch_args(c, (head, init.clone()), (exit, init))?;
                self.depth += 1;
                let env0 = self.env.clone();
                let ps = self.havoc(&vars); self.f.blocks[head].params = ps; self.enter(head);
                for e in inv { self.assume(e, true); }
                self.assume(c, true);
                let nb = self.facts.len();
                self.loops.push(Loop { brk: exit, cont, vars: vars.clone(), env_len: self.env.len(), regions: self.regions.len(), has_break: false, inv: inv.clone(), step: None });
                self.scoped(body)?;
                if !self.dead { self.go_continue(pos)?; }
                // Latch: re-test at the bottom, so the loop has one branch per iteration.
                // `continue` also lands here, so facts learned inside the body do not hold.
                self.env = env0.clone();
                self.facts.truncate(nb);
                let ps = self.havoc(&vars); self.f.blocks[cont].params = ps.clone(); self.enter(cont);
                for e in inv { self.assume(e, true); }
                self.branch_args(c, (head, ps.clone()), (exit, ps))?;
                self.facts.truncate(nf);
                let l = self.loops.pop().unwrap();
                self.depth -= 1;
                self.env = env0;
                let ps = self.havoc(&vars); self.f.blocks[exit].params = ps; self.enter(exit);
                if !l.has_break { for e in inv { self.assume(e, true); } self.assume(c, false); }
                Ok(())
            }
            SK::For { var, lo, hi, inv, body } => {
                let vars = self.loop_vars(body);
                let (a, b) = self.pair(lo, hi)?;
                let ty = self.f.ty[a as usize];
                if !ty.int() { return err("E-TYPE", pos, "loop bounds must be integers"); }
                let n0 = self.env.len();
                let nf = self.facts.len();
                let bind = |v| Bind::S { v, ty: Sc { p: ty, lo: None, hi: None }, mutable: false };
                self.declare(var, bind(a), pos)?;
                for e in inv { self.demand(e, "loop invariant on entry", pos)?; }
                self.env.truncate(n0);
                self.facts.truncate(nf);
                self.depth += 1; let (head, cont) = (self.block(), self.block()); self.depth -= 1;
                let exit = self.block();
                let init = self.cur_vals(&vars);
                let g = self.emit(Op::Cmp(ucc(CC::Lt, ty == P::U64), a, b), P::Bool);
                let mut ia = vec![a]; ia.extend(&init);
                self.term(Term::Br(g, head, ia, exit, init));
                self.depth += 1;
                let env0 = self.env.clone();
                let i = self.fresh(ty, var);
                let mut ps = vec![i]; ps.extend(self.havoc(&vars)); self.f.blocks[head].params = ps; self.enter(head);
                let (x, y) = (self.diff(i, a, false), self.diff(b, i, true)); self.fact(x); self.fact(y);
                self.itv[i as usize] = (self.iv(a).0, self.iv(b).1 - 1);
                self.declare(var, bind(i), pos)?;
                for e in inv { self.assume(e, true); }
                self.loops.push(Loop { brk: exit, cont, vars: vars.clone(), env_len: n0, regions: self.regions.len(), has_break: false, inv: inv.clone(), step: Some((i, b)) });
                self.scoped(body)?;
                if !self.dead { self.go_continue(pos)?; }
                self.facts.truncate(nf);
                self.env = env0.clone();
                let ps = self.havoc(&vars); self.f.blocks[cont].params = ps.clone(); self.enter(cont);
                let one = self.int(1, ty);
                // i < hi <= max, so i + 1 cannot overflow.
                let nx = self.emit(Op::Bin(BO::Add, i, one), ty);
                let g = self.emit(Op::Cmp(ucc(CC::Lt, ty == P::U64), nx, b), P::Bool);
                let mut na = vec![nx]; na.extend(&ps);
                self.term(Term::Br(g, head, na, exit, ps));
                let l = self.loops.pop().unwrap();
                self.depth -= 1;
                self.facts.truncate(nf);
                self.env = env0;
                let ps = self.havoc(&vars); self.f.blocks[exit].params = ps; self.enter(exit);
                // After a complete loop the invariant holds at i = max(lo, hi); usable when lo <= hi is known.
                if !l.has_break && !inv.is_empty() && self.diff(b, a, false).is_some_and(|g| self.entails(&g).is_some()) {
                    self.env.push((var.clone(), bind(b)));
                    for e in inv { self.assume(e, true); }
                    self.env.pop();
                }
                Ok(())
            }
            SK::Region(b) => {
                if !self.decl.effects.iter().any(|e| e == "alloc") { return err("E-EFFECT", pos, format!("`{}` uses a region; declare `effects alloc`", self.decl.name)); }
                let m = self.emit(Op::Rt(Rt::Mark, vec![], 0), P::I64);
                self.regions.push(m);
                self.scoped(b)?;
                self.regions.pop();
                if !self.dead { self.emit(Op::Rt(Rt::Reset, vec![m], 0), P::Bool); }
                Ok(())
            }
            SK::Return(e) => {
                let v = match (e, &self.decl.ret) {
                    (Some(e), Some(t)) => Some(self.expr(e, Some(t.p))?), (None, None) => None,
                    _ => return err("E-TYPE", pos, "return does not match the function signature"),
                };
                self.ret(v, pos)
            }
            SK::Break => {
                let Some(l) = self.loops.last_mut() else { return err("E-PARSE", pos, "`break` outside a loop") };
                l.has_break = true;
                let (b, vars, r) = (l.brk, l.vars.clone(), l.regions);
                if let Some(&m) = self.regions.get(r) { self.emit(Op::Rt(Rt::Reset, vec![m], 0), P::Bool); }
                let a = self.cur_vals(&vars); self.term(Term::Jmp(b, a)); Ok(())
            }
            SK::Continue => {
                let Some(l) = self.loops.last() else { return err("E-PARSE", pos, "`continue` outside a loop") };
                if let Some(&m) = self.regions.get(l.regions) { self.emit(Op::Rt(Rt::Reset, vec![m], 0), P::Bool); }
                self.go_continue(pos)
            }
            SK::Check(e) => {
                if !self.decl.effects.iter().any(|x| x == "trap") { return err("E-EFFECT", pos, "`check` may trap; declare `effects trap`"); }
                let v = self.expr(e, Some(P::Bool))?;
                if self.f.ty[v as usize] != P::Bool { return err("E-TYPE", pos, "`check` needs a bool"); }
                let t = self.trap("check", pos); self.emit(Op::Check(v, t), P::Bool);
                self.pending.push((pos, "explicit check".into()));
                self.assume(e, true); Ok(())
            }
            SK::Prove(e) => { self.ghost = true; let r = self.demand(e, "`prove` statement", pos); self.ghost = false; r }
            SK::Expr(e) => match &e.k { EK::Call(n, a) => self.call(n, a, None, e.pos).map(|_| ()), _ => err("E-PARSE", pos, "only calls can be used as statements") },
        }
    }
    fn go_continue(&mut self, pos: Pos) -> R<()> {
        let l = self.loops.last().unwrap();
        let (cont, vars, inv, step, n) = (l.cont, l.vars.clone(), l.inv.clone(), l.step, l.env_len);
        if !inv.is_empty() {
            let saved = self.env.clone();
            if let Some((i, _)) = step {
                // The invariant must hold for the next iteration, i + 1.
                let name = self.env[n].0.clone();
                self.env.truncate(n);
                let one = self.int(1, self.f.ty[i as usize]);
                let nx = self.emit(Op::Bin(BO::Add, i, one), self.f.ty[i as usize]);
                let p = lin(&self.p(i), 1, &cst(1), 1).unwrap(); let t = self.iv(i);
                self.note(nx, p, (t.0 + 1, t.1 + 1));
                self.env.push((name, Bind::S { v: nx, ty: Sc { p: self.f.ty[i as usize], lo: None, hi: None }, mutable: false }));
            }
            for e in &inv { self.demand(e, "loop invariant after an iteration", pos)?; }
            self.env = saved;
        }
        let a = self.cur_vals(&vars);
        self.term(Term::Jmp(cont, a));
        Ok(())
    }

    // ---- conditions -------------------------------------------------------
    fn branch(&mut self, c: &Expr, t: ir::B, f: ir::B) -> R<()> { self.branch_args(c, (t, vec![]), (f, vec![])) }
    fn branch_args(&mut self, c: &Expr, t: (ir::B, Vec<V>), f: (ir::B, Vec<V>)) -> R<()> {
        match &c.k {
            EK::Not(a) => self.branch_args(a, f, t),
            EK::Bin(op @ (BinOp::LAnd | BinOp::LOr), a, b) => {
                let and = *op == BinOp::LAnd;
                let mid = self.block();
                if and { self.branch_args(a, (mid, vec![]), f.clone())?; } else { self.branch_args(a, t.clone(), (mid, vec![]))?; }
                self.enter(mid);
                let nf = self.facts.len();
                self.assume(a, and);
                self.branch_args(b, t, f)?;
                self.facts.truncate(nf);
                Ok(())
            }
            _ => {
                let v = self.expr(c, Some(P::Bool))?;
                if self.f.ty[v as usize] != P::Bool { return err("E-TYPE", c.pos, "a condition must be a bool"); }
                self.term(Term::Br(v, t.0, t.1, f.0, f.1)); Ok(())
            }
        }
    }

    // ---- expressions ------------------------------------------------------
    /// Lowers two operands of the same type; a literal takes the type of the other side.
    fn pair(&mut self, a: &Expr, b: &Expr) -> R<(V, V)> { self.pair_as(a, b, None) }
    fn pair_as(&mut self, a: &Expr, b: &Expr, want: Option<P>) -> R<(V, V)> {
        fn lit(e: &Expr) -> bool { match &e.k { EK::Int(_) | EK::Float(_) => true, EK::Neg(a) => lit(a), EK::Bin(_, a, b) => lit(a) && lit(b), _ => false } }
        let (x, y) = if lit(a) && !lit(b) { let y = self.expr(b, want)?; let t = self.f.ty[y as usize]; (self.expr(a, Some(t))?, y) }
            else { let x = self.expr(a, want)?; let t = self.f.ty[x as usize]; (x, self.expr(b, Some(t))?) };
        let (tx, ty) = (self.f.ty[x as usize], self.f.ty[y as usize]);
        if tx != ty { return err("E-TYPE", b.pos, format!("operands have different types: {} and {}; convert explicitly", tx.name(), ty.name())); }
        Ok((x, y))
    }
    /// The result of exact arithmetic must fit its type.
    fn ranged(&mut self, v: V, t: P, itv: (i128, i128), math: Option<Poly>, what: &str, pos: Pos) -> R<V> {
        let (lo, hi) = t.range();
        let math = math.filter(|m| m.len() <= 12 && m.keys().all(|k| k.len() <= 3));
        self.note(v, math.unwrap_or(atom(v)), itv);
        if itv.0 >= lo && itv.1 <= hi { self.stats.trivial += !self.dead as usize; return Ok(v); }
        for (cc, b, bad) in [(CC::Ge, lo, itv.0 < lo), (CC::Le, hi, itv.1 > hi)] {
            if bad { let k = self.int(b, t); self.require(cc, v, k, &format!("{what} does not overflow {}", t.name()), pos)?; }
        }
        self.itv[v as usize] = (itv.0.max(lo), itv.1.min(hi));
        Ok(v)
    }
    fn expr(&mut self, e: &Expr, want: Option<P>) -> R<V> {
        let pos = e.pos;
        Ok(match &e.k {
            EK::Int(c) => {
                let t = want.unwrap_or(P::I64);
                if t.float() { return err("E-TYPE", pos, format!("write a float literal, e.g. `{c}.0`")); }
                if !t.int() { return err("E-TYPE", pos, format!("expected {}, found an integer", t.name())); }
                if *c < t.range().0 || *c > t.range().1 { return err("E-RANGE", pos, format!("{c} does not fit {}", t.name())); }
                self.int(*c, t)
            }
            EK::Float(x) => { let t = want.filter(|t| t.float()).unwrap_or(P::F64); self.emit(Op::CF(if t == P::F32 { (*x as f32).to_bits() as u64 } else { x.to_bits() }), t) }
            EK::Bool(b) => { let v = self.emit(Op::CI(*b as i64), P::Bool); v }
            EK::Str(_) | EK::Ref(..) | EK::Infer => return err("E-TYPE", pos, "strings, references and `_` are only valid as call arguments"),
            EK::Var(n) => match self.env.iter().rev().find(|(m, _)| m == n) {
                Some((_, Bind::S { v, .. })) => *v,
                Some(_) => return err("E-TYPE", pos, format!("`{n}` is an array; index it, or pass it as `&{n}`")),
                None => match self.consts.get(n) { Some((t, k)) => { let k = Expr { k: k.clone(), pos }; self.expr(&k, Some(*t))? } None => return err("E-NAME", pos, format!("unknown name `{n}`")) },
            },
            EK::Neg(a) => {
                let v = self.expr(a, want)?; let t = self.f.ty[v as usize];
                if t.float() { let m = self.emit(Op::CF(if t == P::F32 { (-0.0f32).to_bits() as u64 } else { (-0.0f64).to_bits() }), t); return Ok(self.emit(Op::Bin(BO::FSub, m, v), t)); }
                let z = self.int(0, t); self.arith(BinOp::Sub, z, v, pos)?
            }
            EK::Not(a) => { let v = self.expr(a, Some(P::Bool))?; if self.f.ty[v as usize] != P::Bool { return err("E-TYPE", pos, "`!` needs a bool"); } let o = self.emit(Op::CI(1), P::Bool); self.emit(Op::Bin(BO::Xor, v, o), P::Bool) }
            EK::Bin(BinOp::LAnd | BinOp::LOr, ..) => {
                let (t, f, j) = (self.block(), self.block(), self.block());
                self.branch(e, t, f)?;
                for (b, c) in [(t, 1), (f, 0)] { self.enter(b); let v = self.emit(Op::CI(c), P::Bool); self.term(Term::Jmp(j, vec![v])); }
                let v = self.fresh(P::Bool, "cond"); self.f.blocks[j].params = vec![v]; self.enter(j); v
            }
            EK::Bin(op, a, b) => {
                use BinOp::*;
                if matches!(op, Shl | Shr) { let x = self.expr(a, want)?; let t = self.f.ty[x as usize]; let y = self.expr(b, Some(t))?; return self.arith(*op, x, y, pos); }
                let cmp = matches!(op, Lt | Le | Gt | Ge | Eq | Ne);
                let (x, y) = self.pair_as(a, b, if cmp { None } else { want })?;
                let t = self.f.ty[x as usize];
                if cmp {
                    let cc = match op { Lt => CC::Lt, Le => CC::Le, Gt => CC::Gt, Ge => CC::Ge, Eq => CC::Eq, _ => CC::Ne };
                    return Ok(if t.float() { self.emit(Op::FCmp(cc, x, y), P::Bool) } else { self.emit(Op::Cmp(ucc(cc, t == P::U64), x, y), P::Bool) });
                }
                self.arith(*op, x, y, pos)?
            }
            EK::Index(n, i) => {
                let (ptr, i, elem, _) = self.index(n, i, pos)?;
                let v = self.emit(Op::Load(ptr, i), elem.p);
                self.names.insert(v, format!("{n}[..]"));
                self.assume_ty(v, &elem);
                v
            }
            EK::Cast(t, wrap, a) => self.cast(*t, *wrap, a, pos)?,
            EK::Call(n, a) => match self.call(n, a, want, pos)? { Some(v) => v, None => return err("E-TYPE", pos, format!("`{n}` returns nothing")) },
        })
    }
    fn cast(&mut self, t: P, wrap: bool, a: &Expr, pos: Pos) -> R<V> {
        if let EK::Int(c) = a.k { if t.int() { return self.expr(&Expr { k: EK::Int(if wrap { wrapc(c, t) } else { c }), pos }, Some(t)); } }
        let v = self.expr(a, None)?;
        let s = self.f.ty[v as usize];
        if t == s { return Ok(v); }
        if s == P::Bool && t.int() { let r = self.emit(Op::Un(UO::Wrap, v), t); self.itv[r as usize] = (0, 1); return Ok(r); }
        if t.float() {
            if s.float() { return Ok(self.emit(Op::Un(UO::FToF, v), t)); }
            if !s.int() { return err("E-TYPE", pos, "cannot convert to float"); }
            return Ok(self.emit(Op::Un(if s == P::U64 { UO::UToF } else { UO::IToF }, v), t));
        }
        if !t.int() { return err("E-TYPE", pos, format!("cannot convert {} to {}", s.name(), t.name())); }
        if s.float() {
            if wrap { return err("E-TYPE", pos, "a float has no wrapping conversion"); }
            if t == P::U64 { return err("E-TYPE", pos, "convert to i64 first"); }
            // lo - 1 < x < hi + 1 excludes NaN; bounds that a float cannot represent use the next safe value.
            self.pend("float fits the integer type", pos, None)?;
            let (lo, hi) = t.range();
            let (cl, l, h) = if t == P::I64 { (CC::Ge, -9223372036854775808.0f64, 9223372036854775808.0) } else { (CC::Gt, lo as f64 - 1.0, hi as f64 + 1.0) };
            let w = if s == P::F32 { self.emit(Op::Un(UO::FToF, v), P::F64) } else { v };
            for (cc, b) in [(cl, l), (CC::Lt, h)] {
                let k = self.emit(Op::CF(b.to_bits()), P::F64); let c = self.emit(Op::FCmp(cc, w, k), P::Bool);
                let tr = self.trap("float to integer conversion", pos); self.emit(Op::Check(c, tr), P::Bool);
            }
            return Ok(self.emit(Op::Un(UO::FToI, w), t));
        }
        if !s.int() { return err("E-TYPE", pos, format!("cannot convert {} to {}", s.name(), t.name())); }
        let i = self.iv(v);
        if wrap && !(i.0 >= t.range().0 && i.1 <= t.range().1) { return Ok(self.emit(Op::Un(UO::Wrap, v), t)); }
        // Checked: same mathematical value, so the obligation is on the source value.
        if i.0 < t.range().0 { let k = self.int(t.range().0.max(s.range().0), s); self.require(CC::Ge, v, k, &format!("value fits {}", t.name()), pos)?; }
        if i.1 > t.range().1 { let k = self.int(t.range().1.min(s.range().1), s); self.require(CC::Le, v, k, &format!("value fits {}", t.name()), pos)?; }
        let r = self.emit(Op::Un(UO::Wrap, v), t);
        let p = self.p(v); self.note(r, p, (i.0.max(t.range().0), i.1.min(t.range().1)));
        Ok(r)
    }
    fn arith(&mut self, op: BinOp, x: V, y: V, pos: Pos) -> R<V> {
        use BinOp::*;
        let t = self.f.ty[x as usize];
        if t.float() {
            let o = match op { Add => BO::FAdd, Sub => BO::FSub, Mul => BO::FMul, Div => BO::FDiv,
                AddR | MulR => return err("E-TODO", pos, "`+~` and `*~` (reassociable float arithmetic) are specified but not implemented yet"),
                _ => return err("E-TYPE", pos, "this operator does not work on floats") };
            return Ok(self.emit(Op::Bin(o, x, y), t));
        }
        if t == P::Bool { let o = match op { And => BO::And, Or => BO::Or, Xor => BO::Xor, _ => return err("E-TYPE", pos, "this operator does not work on bools") }; return Ok(self.emit(Op::Bin(o, x, y), t)); }
        let ((a, b), (c, d)) = (self.iv(x), self.iv(y));
        let (px, py) = (self.p(x), self.p(y));
        let wide = matches!(t, P::I64 | P::U64);
        let u = t == P::U64;
        match op {
            Add | Sub | Mul => {
                let (bo, itv, m, what) = match op {
                    Add => (BO::Add, (a + c, b + d), lin(&px, 1, &py, 1), "sum"),
                    Sub => (BO::Sub, (a - d, b - c), lin(&px, 1, &py, -1), "difference"),
                    _ => {
                        let c4 = [a.saturating_mul(c), a.saturating_mul(d), b.saturating_mul(c), b.saturating_mul(d)];
                        (BO::Mul, (*c4.iter().min().unwrap(), *c4.iter().max().unwrap()), prove::mul(&px, &py), "product")
                    }
                };
                if wide && (itv.0 < t.range().0 || itv.1 > t.range().1) {
                    // 64-bit: decide first, because the wrapped machine value cannot be range-checked afterwards.
                    let ok = self.trust || m.as_ref().is_some_and(|m| {
                        let lo = lin(m, 1, &cst(1), -t.range().0); let hi = lin(m, -1, &cst(1), t.range().1);
                        (itv.0 >= t.range().0 || lo.is_some_and(|g| self.entails(&g).is_some())) && (itv.1 <= t.range().1 || hi.is_some_and(|g| self.entails(&g).is_some()))
                    });
                    let clamp = (itv.0.max(t.range().0), itv.1.min(t.range().1));
                    let v = if ok || self.dead { self.stats.proved += !self.dead as usize; self.emit(Op::Bin(bo, x, y), t) } else {
                        let g = m.as_ref().map(|m| if itv.1 > t.range().1 { lin(m, -1, &cst(1), t.range().1) } else { lin(m, 1, &cst(1), -t.range().0) }).flatten().map(|g| self.show(&g));
                        let what = format!("{what} does not overflow {}", t.name());
                        self.pend(&what, pos, g)?;
                        let tr = self.trap(&what, pos);
                        let o = match (bo, u) { (BO::Add, false) => Ov::AddS, (BO::Sub, false) => Ov::SubS, (_, false) => Ov::MulS, (BO::Add, _) => Ov::AddU, (BO::Sub, _) => Ov::SubU, _ => Ov::MulU };
                        self.emit(Op::OvBin(o, x, y, tr), t)
                    };
                    let m = m.filter(|m| m.len() <= 12 && m.keys().all(|k| k.len() <= 3));
                    if !ok || self.trust { if let Some(m) = &m { let (l, h) = (lin(m, 1, &cst(1), -clamp.0), lin(m, -1, &cst(1), clamp.1)); self.fact(l); self.fact(h); } }
                    self.note(v, m.unwrap_or(atom(v)), clamp);
                    return Ok(v);
                }
                let v = self.emit(Op::Bin(bo, x, y), t);
                self.ranged(v, t, itv, m, what, pos)
            }
            AddW | SubW | MulW => {
                let v = self.emit(Op::Bin(match op { AddW => BO::Add, SubW => BO::Sub, _ => BO::Mul }, x, y), t);
                Ok(if wide { v } else { self.emit(Op::Un(UO::Wrap, v), t) })
            }
            Div | Rem => {
                let z = self.int(0, t);
                self.require(CC::Ne, y, z, "divisor is not zero", pos)?;
                if t.signed() && a <= t.range().0 && c <= -1 && d >= -1 {
                    // MIN / -1 is the only overflowing quotient.
                    let (m1, mn) = (self.int(-1, t), self.int(t.range().0, t));
                    let safe = [self.diff(y, z, true), self.diff(m1, y, true), self.diff(x, mn, true)].into_iter().flatten().any(|g| self.entails(&g).is_some());
                    if !safe && !self.dead && !self.trust {
                        let what = "quotient does not overflow (MIN / -1)";
                        self.pend(what, pos, None)?;
                        let (p, q) = (self.emit(Op::Cmp(CC::Ne, x, mn), P::Bool), self.emit(Op::Cmp(CC::Ne, y, m1), P::Bool));
                        let ok = self.emit(Op::Bin(BO::Or, p, q), P::Bool);
                        let tr = self.trap(what, pos); self.emit(Op::Check(ok, tr), P::Bool);
                    }
                }
                let nn = a >= 0 || self.diff(x, z, false).is_some_and(|g| self.entails(&g).is_some());
                let dp = c >= 1 || self.diff(y, z, true).is_some_and(|g| self.entails(&g).is_some());
                let uns = u || (nn && dp);
                let v = self.emit(Op::Bin(match (op, uns) { (Div, true) => BO::DivU, (Div, _) => BO::DivS, (_, true) => BO::RemU, _ => BO::RemS }, x, y), t);
                if nn && dp {
                    if op == Div {
                        self.itv[v as usize] = (0, b / c.max(1));
                        // y*q <= x < y*q + y
                        if let Some(yq) = prove::mul(&py, &atom(v)) { let l = lin(&px, 1, &yq, -1); if let Some(l) = l { let h = lin(&py, 1, &l, -1).and_then(|h| lin(&h, 1, &cst(1), -1)); self.fact(Some(l)); self.fact(h); } }
                    } else {
                        self.itv[v as usize] = (0, (d - 1).min(b));
                        let (h, l) = (self.diff(y, v, true), self.diff(x, v, false)); self.fact(h); self.fact(l);
                    }
                } else if op == Rem && !u { let m = a.abs().max(b.abs()).min(c.abs().max(d.abs()) - 1); self.itv[v as usize] = (-m, m); }
                Ok(v)
            }
            And | Or | Xor => {
                let v = self.emit(Op::Bin(match op { And => BO::And, Or => BO::Or, _ => BO::Xor }, x, y), t);
                if op == And && (a >= 0 || c >= 0) {
                    self.itv[v as usize] = (0, if a >= 0 && c >= 0 { b.min(d) } else if a >= 0 { b } else { d });
                    if a >= 0 { let f = self.diff(x, v, false); self.fact(f); } if c >= 0 { let f = self.diff(y, v, false); self.fact(f); }
                } else if a >= 0 && c >= 0 { let m = b.max(d) as u128; self.itv[v as usize] = (0, ((m + 1).next_power_of_two() - 1) as i128); }
                Ok(v)
            }
            Shl | Shr => {
                let bits = t.size() as i128 * 8;
                let (z, w) = (self.int(0, t), self.int(bits - 1, t));
                self.require(CC::Ge, y, z, "shift amount is not negative", pos)?;
                self.require(CC::Le, y, w, "shift amount is below the bit width", pos)?;
                let k = prove::as_const(&py);
                if op == Shl {
                    let v = self.emit(Op::Bin(BO::Shl, x, y), t);
                    if let Some(k) = k { let (l, h) = (a << k.min(62), b << k.min(62)); if k <= 62 && l >= t.range().0 && h <= t.range().1 { let m = lin(&px, 1 << k, &Poly::new(), 0); self.note(v, m.unwrap_or(atom(v)), (l, h)); return Ok(v); } }
                    return Ok(if wide { v } else { self.emit(Op::Un(UO::Wrap, v), t) });
                }
                let v = self.emit(Op::Bin(if t.signed() { BO::Sar } else { BO::Shr }, x, y), t);
                if let Some(k) = k {
                    self.itv[v as usize] = (a >> k, b >> k);
                    // v*2^k <= x < v*2^k + 2^k
                    if let Some(l) = lin(&px, 1, &atom(v), -(1i128 << k)) { let h = lin(&l, -1, &cst(1), (1i128 << k) - 1); self.fact(Some(l)); self.fact(h); }
                } else if a >= 0 { self.itv[v as usize] = (0, b); let f = self.diff(x, v, false); self.fact(f); }
                Ok(v)
            }
            _ => err("E-TYPE", pos, "this operator only works on floats"),
        }
    }

    // ---- calls ------------------------------------------------------------
    fn need_effect(&self, e: &str, who: &str, pos: Pos) -> R<()> {
        if self.decl.effects.iter().any(|x| x == e) { Ok(()) } else { err("E-EFFECT", pos, format!("`{who}` has effect `{e}`; declare it on `{}`", self.decl.name)) }
    }
    fn array_arg(&mut self, a: &Expr) -> R<(V, V, Sc, bool, Option<String>)> {
        match &a.k {
            EK::Str(s) => {
                self.strs.push(s.clone()); let id = self.strs.len() - 1;
                let ptr = self.emit(Op::Str(id), P::Ptr); let len = self.int(s.len() as i128, P::I64);
                Ok((ptr, len, Sc { p: P::U8, lo: None, hi: None }, false, None))
            }
            EK::Ref(m, n) => {
                let (ptr, len, elem, can) = self.array(n, a.pos)?;
                if *m && !can { return err("E-MUT", a.pos, format!("`{n}` is shared and cannot be passed as `&mut`")); }
                Ok((ptr, len, elem, *m, Some(n.clone())))
            }
            _ => err("E-TYPE", a.pos, "expected an array: `&name`, `&mut name` or a string"),
        }
    }
    fn call(&mut self, n: &str, args: &[Expr], want: Option<P>, pos: Pos) -> R<Option<V>> {
        if BUILTINS.contains(&n) { return self.builtin(n, args, want, pos).map(Some); }
        let Some(&id) = self.ids.get(n) else { return err("E-NAME", pos, format!("unknown function `{n}`")) };
        let d = &self.prog.fns[id];
        for e in &d.effects { self.need_effect(e, n, pos)?; }
        if args.len() != d.params.len() { return err("E-TYPE", pos, format!("`{n}` takes {} arguments, got {}", d.params.len(), args.len())); }
        // 1. Evaluate the arguments in our environment.
        let mut vals: Vec<Option<V>> = vec![None; args.len()];
        let mut arrs: Vec<Option<(V, V, Sc, bool, Option<String>)>> = vec![None; args.len()];
        for (i, (a, (_, t))) in args.iter().zip(&d.params).enumerate() {
            match t {
                Ty::S(s) => if !matches!(a.k, EK::Infer) { vals[i] = Some(self.expr(a, Some(s.p))?); },
                Ty::Arr { mutable, .. } => { let r = self.array_arg(a)?; if *mutable != r.3 { return err("E-MUT", a.pos, if *mutable { "this parameter needs `&mut`" } else { "this parameter is shared; pass `&name`" }); } vals[i] = Some(r.0); arrs[i] = Some(r); }
            }
        }
        // `_` is solved from an array whose declared length is exactly that parameter.
        for (i, (pn, _)) in d.params.iter().enumerate() { if vals[i].is_none() {
            let hit = d.params.iter().enumerate().find(|(_, (_, t))| matches!(t, Ty::Arr { len: Expr { k: EK::Var(x), .. }, .. } if x == pn));
            let Some((j, _)) = hit else { return err("E-INFER", args[i].pos, format!("`_` cannot be inferred: no array of `{n}` has length `{pn}`")) };
            vals[i] = Some(arrs[j].as_ref().unwrap().1);
        } }
        // Exclusive access: a mutable argument must not appear twice.
        for i in 0..arrs.len() { for j in 0..arrs.len() { if i != j { if let (Some((_, _, _, true, Some(a))), Some((_, _, _, _, Some(b)))) = (&arrs[i], &arrs[j]) { if a == b { return err("E-ALIAS", args[j].pos, format!("`{a}` is passed as `&mut` and used again in the same call")); } } } } }
        // 2. Check the contract in the callee's environment, with our values and our facts.
        let caller = std::mem::take(&mut self.env);
        let r = self.contract(d, n, &vals, &arrs, args, pos);
        let callee_env = std::mem::replace(&mut self.env, caller);
        r?;
        let v = self.emit(Op::Call(id, vals.iter().map(|v| v.unwrap()).collect()), d.ret.as_ref().map_or(P::Bool, |t| t.p));
        // 3. Learn the postcondition.
        let Some(t) = &d.ret else { return Ok(None) };
        self.names.insert(v, format!("{n}(..)"));
        let caller = std::mem::replace(&mut self.env, callee_env);
        self.trust = true; let sc = self.sty(t); self.trust = false; let sc = sc?; self.assume_ty(v, &sc);
        self.env.push(("result".into(), Bind::S { v, ty: sc, mutable: false }));
        for e in &d.ensures { self.assume(e, true); }
        self.env = caller;
        Ok(Some(v))
    }
    fn contract(&mut self, d: &Fn, n: &str, vals: &[Option<V>], arrs: &[Option<(V, V, Sc, bool, Option<String>)>], args: &[Expr], pos: Pos) -> R<()> {
        for ((pn, t), v) in d.params.iter().zip(vals) { if let Ty::S(s) = t { self.env.push((pn.clone(), Bind::S { v: v.unwrap(), ty: Sc { p: s.p, lo: None, hi: None }, mutable: false })); } }
        for (i, (pn, t)) in d.params.iter().enumerate() { if let Ty::S(s) = t { let sc = self.sty(s)?; self.fits(vals[i].unwrap(), &sc, &format!("argument `{pn}` of `{n}`"), args[i].pos)?; } }
        for r in &d.requires { self.demand(r, &format!("precondition of `{n}`"), pos)?; }
        for (i, (pn, t)) in d.params.iter().enumerate() { if let Ty::Arr { mutable, elem, len } = t {
            let (_, have, he, _, _) = arrs[i].clone().unwrap();
            let e = self.sty(elem)?; let l = self.spec_int(len)?;
            if e.p != he.p { return err("E-TYPE", args[i].pos, format!("argument `{pn}` of `{n}` needs elements {}, found {}", e.p.name(), he.p.name())); }
            let z = self.int(0, P::I64);
            self.require(CC::Ge, l, z, &format!("length of array argument `{pn}` of `{n}` is not negative"), args[i].pos)?;
            self.require(CC::Le, l, have, &format!("array argument `{pn}` of `{n}` is long enough"), args[i].pos)?;
            let side = |cx: &mut Self, need: Option<V>, got: Option<V>, le: CC| -> R<()> { match (need, got) {
                (None, None) => Ok(()),
                (Some(a), Some(b)) => cx.require(if *mutable { CC::Eq } else { le }, b, a, &format!("element range of `{pn}` matches"), args[i].pos),
                (None, Some(_)) if !*mutable => Ok(()),
                _ => err("E-TYPE", args[i].pos, format!("argument `{pn}` of `{n}`: element ranges differ")),
            } };
            side(self, e.lo, he.lo, CC::Ge)?; side(self, e.hi, he.hi, CC::Le)?;
        } }
        Ok(())
    }
    fn builtin(&mut self, n: &str, a: &[Expr], want: Option<P>, pos: Pos) -> R<V> {
        let argc = |k: usize| if a.len() == k { Ok(()) } else { err("E-TYPE", pos, format!("`{n}` takes {k} arguments")) };
        Ok(match n {
            "sqrt" => { argc(1)?; let v = self.expr(&a[0], want)?; let t = self.f.ty[v as usize]; if !t.float() { return err("E-TYPE", pos, "`sqrt` needs a float"); } self.emit(Op::Un(UO::Sqrt, v), t) }
            "bits" => { argc(1)?; let v = self.expr(&a[0], Some(P::F64))?; if self.f.ty[v as usize] != P::F64 { return err("E-TYPE", pos, "`bits` needs an f64"); } self.emit(Op::Un(UO::FToBits, v), P::U64) }
            "from_bits" => { argc(1)?; let v = self.expr(&a[0], Some(P::U64))?; if self.f.ty[v as usize] != P::U64 { return err("E-TYPE", pos, "`from_bits` needs a u64"); } self.emit(Op::Un(UO::BitsToF, v), P::F64) }
            "min" | "max" => {
                argc(2)?; let (x, y) = self.pair_as(&a[0], &a[1], want)?; let t = self.f.ty[x as usize]; let mn = n == "min";
                if t.float() { return Ok(self.emit(Op::Bin(if mn { BO::FMin } else { BO::FMax }, x, y), t)); }
                if !t.int() { return err("E-TYPE", pos, "`min`/`max` need numbers"); }
                let c = self.emit(Op::Cmp(ucc(if mn { CC::Lt } else { CC::Gt }, t == P::U64), x, y), P::Bool);
                let v = self.emit(Op::Sel(c, x, y), t);
                let ((l1, h1), (l2, h2)) = (self.iv(x), self.iv(y));
                self.itv[v as usize] = if mn { (l1.min(l2), h1.min(h2)) } else { (l1.max(l2), h1.max(h2)) };
                for o in [x, y] { let f = if mn { self.diff(o, v, false) } else { self.diff(v, o, false) }; self.fact(f); }
                // If both sides satisfy a known order against the other, the result inherits it.
                let z = self.int(0, t);
                if mn && [x, y].iter().all(|&o| self.diff(o, z, false).is_some_and(|g| self.entails(&g).is_some())) { let i = &mut self.itv[v as usize]; i.0 = i.0.max(0); }
                v
            }
            "select" => {
                argc(3)?; let c = self.expr(&a[0], Some(P::Bool))?; let (x, y) = self.pair_as(&a[1], &a[2], want)?;
                if self.f.ty[c as usize] != P::Bool { return err("E-TYPE", pos, "`select` needs a bool condition"); }
                let t = self.f.ty[x as usize];
                if t.float() { return err("E-TODO", pos, "`select` on floats is not implemented yet; use `if`"); }
                let v = self.emit(Op::Sel(c, x, y), t); self.itv[v as usize] = hull(self.iv(x), self.iv(y)); v
            }
            "clock_ns" => { argc(0)?; self.need_effect("io", n, pos)?; let v = self.emit(Op::Rt(Rt::Clock, vec![], 0), P::I64); self.itv[v as usize].0 = 0; v }
            _ => {
                // sys_write(fd, &buf, off, len) / sys_read(fd, &mut buf, off, len)
                argc(4)?; self.need_effect("io", n, pos)?;
                let w = n == "sys_write";
                let fd = self.expr(&a[0], Some(P::I64))?; let (ptr, blen, el, m, _) = self.array_arg(&a[1])?;
                if el.p != P::U8 || el.lo.is_some() || el.hi.is_some() { return err("E-TYPE", pos, "system calls work on plain u8 arrays"); }
                if !w && !m { return err("E-MUT", pos, "`sys_read` needs `&mut`"); }
                let (off, len) = (self.spec_int(&a[2])?, self.spec_int(&a[3])?);
                for v in [fd, off, len] { if self.f.ty[v as usize] != P::I64 { return err("E-TYPE", pos, "system call arguments are i64"); } }
                let z = self.int(0, P::I64);
                self.require(CC::Ge, off, z, "offset is not negative", pos)?; self.require(CC::Ge, len, z, "length is not negative", pos)?;
                let end = self.arith(BinOp::Add, off, len, pos)?;
                self.require(CC::Le, end, blen, "system call stays inside the buffer", pos)?;
                let p = self.emit(Op::PtrAdd(ptr, off, 1), P::Ptr);
                let v = self.emit(Op::Rt(if w { Rt::Write } else { Rt::Read }, vec![fd, p, len], 0), P::I64);
                self.itv[v as usize].0 = -4095; let f = self.diff(len, v, false); self.fact(f);
                v
            }
        })
    }
}
fn ucc(c: CC, u: bool) -> CC { if !u { return c; } match c { CC::Lt => CC::B, CC::Le => CC::Be, CC::Gt => CC::A, CC::Ge => CC::Ae, c => c } }
fn wrapc(c: i128, t: P) -> i128 { let b = t.size() * 8; let m = c & ((1i128 << b) - 1); if t.signed() && m >> (b - 1) & 1 == 1 { m - (1i128 << b) } else { m } }
