//! Lexer and recursive-descent parser. The grammar is LL(2) on purpose.
use crate::ast::*;

#[derive(Clone, Debug, PartialEq)]
pub enum T { Id(String), Int(i128), Float(f64), Str(Vec<u8>), Sym(&'static str), Eof }

const SYMS: &[&str] = &[
    "+%", "-%", "*%", "+~", "*~", "->", "<=", ">=", "==", "!=", "&&", "||", "<<", ">>", "..",
    "+", "-", "*", "/", "%", "&", "|", "^", "<", ">", "=", "!", "(", ")", "{", "}", "[", "]", ",", ";", ":",
];

pub fn lex(src: &str) -> Res<Vec<(T, Pos)>> {
    let s = src.as_bytes();
    let (mut i, mut line, mut bol) = (0, 1u32, 0usize);
    let mut out = vec![];
    while i < s.len() {
        let c = s[i];
        let pos = Pos { line, col: (i - bol + 1) as u32 };
        if c == b'\n' { line += 1; i += 1; bol = i; continue; }
        if c.is_ascii_whitespace() { i += 1; continue; }
        if s[i..].starts_with(b"//") { while i < s.len() && s[i] != b'\n' { i += 1; } continue; }
        if c.is_ascii_alphabetic() || c == b'_' {
            let st = i;
            while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == b'_') { i += 1; }
            out.push((T::Id(src[st..i].to_string()), pos)); continue;
        }
        if c.is_ascii_digit() {
            let st = i;
            if c == b'0' && i + 1 < s.len() && (s[i + 1] == b'x' || s[i + 1] == b'b') {
                let radix = if s[i + 1] == b'x' { 16 } else { 2 };
                i += 2;
                while i < s.len() && (s[i].is_ascii_alphanumeric() || s[i] == b'_') { i += 1; }
                let t = src[st + 2..i].replace('_', "");
                match i128::from_str_radix(&t, radix) { Ok(v) => out.push((T::Int(v), pos)), Err(_) => return err("E-LEX", pos, "bad integer literal") }
                continue;
            }
            while i < s.len() && (s[i].is_ascii_digit() || s[i] == b'_') { i += 1; }
            let mut fl = false;
            if i + 1 < s.len() && s[i] == b'.' && s[i + 1].is_ascii_digit() {
                fl = true; i += 1;
                while i < s.len() && (s[i].is_ascii_digit() || s[i] == b'_') { i += 1; }
            }
            if i < s.len() && s[i] == b'e' {
                fl = true; i += 1;
                if i < s.len() && (s[i] == b'-' || s[i] == b'+') { i += 1; }
                while i < s.len() && s[i].is_ascii_digit() { i += 1; }
            }
            let t = src[st..i].replace('_', "");
            let tok = if fl { t.parse().ok().map(T::Float) } else { t.parse().ok().map(T::Int) };
            match tok { Some(t) => out.push((t, pos)), None => return err("E-LEX", pos, "bad number") }
            continue;
        }
        if c == b'"' {
            i += 1;
            let mut b = vec![];
            loop {
                if i >= s.len() || s[i] == b'\n' { return err("E-LEX", pos, "unterminated string"); }
                if s[i] == b'"' { i += 1; break; }
                if s[i] == b'\\' {
                    i += 1;
                    b.push(match s.get(i) { Some(b'n') => b'\n', Some(b't') => b'\t', Some(b'0') => 0, Some(b'\\') => b'\\', Some(b'"') => b'"', _ => return err("E-LEX", pos, "bad escape") });
                } else { b.push(s[i]); }
                i += 1;
            }
            out.push((T::Str(b), pos)); continue;
        }
        if let Some(sy) = SYMS.iter().find(|y| s[i..].starts_with(y.as_bytes())) { out.push((T::Sym(sy), pos)); i += sy.len(); continue; }
        return err("E-LEX", pos, format!("unexpected character {:?}", src[i..].chars().next().unwrap()));
    }
    out.push((T::Eof, Pos { line, col: 1 }));
    Ok(out)
}

pub struct Parser { t: Vec<(T, Pos)>, i: usize, std: bool, depth: u32 }
const KEYWORDS: &[&str] = &["fn", "const", "let", "var", "if", "else", "while", "for", "in", "region", "alloc", "return", "break", "continue", "check", "prove",
    "effects", "requires", "ensures", "invariant", "true", "false", "mut", "result"];

impl Parser {
    pub fn parse(src: &str, std: bool, prog: &mut Program) -> Res<()> {
        let mut p = Parser { t: lex(src)?, i: 0, std, depth: 0 };
        while p.peek() != &T::Eof {
            if p.kw("const") {
                let n = p.ident()?; p.sym(":")?; let ty = p.prim()?; p.sym("=")?; let e = p.expr()?; p.sym(";")?;
                prog.consts.push((n, ty, e));
            } else if p.is_kw("fn") { let f = p.func()?; prog.fns.push(f); }
            else { return err("E-PARSE", p.pos(), "expected `fn` or `const`"); }
        }
        Ok(())
    }
    fn peek(&self) -> &T { &self.t[self.i].0 }
    fn pos(&self) -> Pos { self.t[self.i].1 }
    fn is(&self, s: &str) -> bool { matches!(self.peek(), T::Sym(x) if *x == s) }
    fn is_kw(&self, s: &str) -> bool { matches!(self.peek(), T::Id(x) if x == s) }
    fn eat(&mut self, s: &str) -> bool { if self.is(s) { self.i += 1; true } else { false } }
    fn kw(&mut self, s: &str) -> bool { if self.is_kw(s) { self.i += 1; true } else { false } }
    fn sym(&mut self, s: &str) -> Res<()> { if self.eat(s) { Ok(()) } else { err("E-PARSE", self.pos(), format!("expected `{s}`, found {}", self.show())) } }
    fn show(&self) -> String { match self.peek() { T::Id(s) => format!("`{s}`"), T::Sym(s) => format!("`{s}`"), T::Eof => "end of file".into(), t => format!("{t:?}") } }
    fn ident(&mut self) -> Res<String> {
        match self.peek().clone() {
            T::Id(s) if !KEYWORDS.contains(&s.as_str()) && P::from_name(&s).is_none() && s != "_" => { self.i += 1; Ok(s) }
            _ => err("E-PARSE", self.pos(), format!("expected a name, found {}", self.show())),
        }
    }
    fn prim(&mut self) -> Res<P> {
        if let T::Id(s) = self.peek() { if let Some(p) = P::from_name(s) { self.i += 1; return Ok(p); } }
        err("E-PARSE", self.pos(), format!("expected a type, found {}", self.show()))
    }
    fn sty(&mut self) -> Res<STy> {
        let pos = self.pos();
        let p = self.prim()?;
        let (mut lo, mut hi) = (None, None);
        // `i64{0..n}` is a range type; `i64 {` starts a block. The space decides.
        let end = Pos { line: pos.line, col: pos.col + p.name().len() as u32 };
        if self.is("{") && self.pos() == end {
            self.i += 1;
            if !p.int() { return err("E-TYPE", pos, "only integer types can be refined with a range"); }
            if !self.is("..") { lo = Some(self.expr()?); }
            self.sym("..")?;
            if !self.is("}") { hi = Some(self.expr()?); }
            self.sym("}")?;
        }
        Ok(STy { p, lo, hi })
    }
    fn arr(&mut self) -> Res<(STy, Expr)> { self.sym("[")?; let e = self.sty()?; self.sym(";")?; let n = self.expr()?; self.sym("]")?; Ok((e, n)) }
    fn ty(&mut self) -> Res<Ty> {
        if self.eat("&") { let mutable = self.kw("mut"); let (elem, len) = self.arr()?; return Ok(Ty::Arr { mutable, elem, len }); }
        Ok(Ty::S(self.sty()?))
    }
    fn list(&mut self) -> Res<Vec<Expr>> { let mut v = vec![self.expr()?]; while self.eat(",") { v.push(self.expr()?); } Ok(v) }
    fn func(&mut self) -> Res<Fn> {
        self.i += 1;
        let pos = self.pos();
        let name = self.ident()?;
        self.sym("(")?;
        let mut params = vec![];
        while !self.eat(")") {
            let n = self.ident()?; self.sym(":")?; params.push((n, self.ty()?));
            if !self.eat(",") { self.sym(")")?; break; }
        }
        let ret = if self.eat("->") { Some(self.sty()?) } else { None };
        let (mut effects, mut requires, mut ensures) = (vec![], vec![], vec![]);
        loop {
            if self.kw("effects") {
                loop {
                    let p = self.pos();
                    match self.peek().clone() { T::Id(s) if ["io", "trap", "alloc"].contains(&s.as_str()) => { self.i += 1; effects.push(s) }
                        _ => return err("E-PARSE", p, "unknown effect; expected io, trap or alloc") }
                    if !self.eat(",") { break; }
                }
            } else if self.kw("requires") { requires.extend(self.list()?); }
            else if self.kw("ensures") { ensures.extend(self.list()?); }
            else { break; }
        }
        let body = self.block()?;
        Ok(Fn { name, pos, params, ret, effects, requires, ensures, body, std: self.std })
    }
    fn block(&mut self) -> Res<Vec<Stmt>> {
        self.depth += 1;
        if self.depth > 200 { return err("E-PARSE", self.pos(), "nesting too deep"); }
        self.sym("{")?;
        let mut v = vec![];
        while !self.eat("}") { v.push(self.stmt()?); }
        self.depth -= 1;
        Ok(v)
    }
    fn invs(&mut self) -> Res<Vec<Expr>> { let mut v = vec![]; while self.kw("invariant") { v.extend(self.list()?); } Ok(v) }
    fn stmt(&mut self) -> Res<Stmt> {
        let pos = self.pos();
        let k = if self.is_kw("let") || self.is_kw("var") {
            let mutable = self.is_kw("var"); self.i += 1;
            let name = self.ident()?;
            let ty = if self.eat(":") { Some(self.sty()?) } else { None };
            self.sym("=")?;
            if self.kw("alloc") {
                if mutable || ty.is_some() { return err("E-PARSE", pos, "write `let name = alloc [T; n];`"); }
                let (elem, len) = self.arr()?; self.sym(";")?;
                SK::Alloc { name, elem, len }
            } else { let init = self.expr()?; self.sym(";")?; SK::Let { name, mutable, ty, init } }
        } else if self.kw("if") {
            let c = self.expr()?; let a = self.block()?;
            let b = if self.kw("else") { if self.is_kw("if") { vec![self.stmt()?] } else { self.block()? } } else { vec![] };
            SK::If(c, a, b)
        } else if self.kw("while") { let c = self.expr()?; let inv = self.invs()?; SK::While(c, inv, self.block()?) }
        else if self.kw("for") {
            let var = self.ident()?; if !self.kw("in") { return err("E-PARSE", self.pos(), "expected `in`"); }
            let lo = self.expr()?; self.sym("..")?; let hi = self.expr()?; let inv = self.invs()?;
            SK::For { var, lo, hi, inv, body: self.block()? }
        } else if self.kw("region") { SK::Region(self.block()?) }
        else if self.kw("return") { let e = if self.is(";") { None } else { Some(self.expr()?) }; self.sym(";")?; SK::Return(e) }
        else if self.kw("break") { self.sym(";")?; SK::Break }
        else if self.kw("continue") { self.sym(";")?; SK::Continue }
        else if self.kw("check") { let e = self.expr()?; self.sym(";")?; SK::Check(e) }
        else if self.kw("prove") { let e = self.expr()?; self.sym(";")?; SK::Prove(e) }
        else {
            let e = self.expr()?;
            if self.eat("=") {
                let r = self.expr()?; self.sym(";")?;
                match e.k { EK::Var(n) => SK::Assign(n, r), EK::Index(n, i) => SK::Store(n, *i, r), _ => return err("E-PARSE", pos, "cannot assign to this expression") }
            } else { self.sym(";")?; SK::Expr(e) }
        };
        Ok(Stmt { k, pos })
    }
    pub fn expr(&mut self) -> Res<Expr> {
        self.depth += 1;
        if self.depth > 200 { return err("E-PARSE", self.pos(), "nesting too deep"); }
        let r = self.bin(0); self.depth -= 1; r
    }
    fn bin(&mut self, lvl: usize) -> Res<Expr> {
        use BinOp::*;
        const L: &[&[(&str, BinOp)]] = &[
            &[("||", LOr)], &[("&&", LAnd)],
            &[("<", Lt), ("<=", Le), (">", Gt), (">=", Ge), ("==", Eq), ("!=", Ne)],
            &[("|", Or)], &[("^", Xor)], &[("&", And)], &[("<<", Shl), (">>", Shr)],
            &[("+", Add), ("-", Sub), ("+%", AddW), ("-%", SubW), ("+~", AddR)],
            &[("*", Mul), ("/", Div), ("%", Rem), ("*%", MulW), ("*~", MulR)],
        ];
        if lvl == L.len() { return self.unary(); }
        let mut a = self.bin(lvl + 1)?;
        while let Some(&(_, op)) = L[lvl].iter().find(|(s, _)| self.is(s)) {
            let pos = self.pos(); self.i += 1;
            let b = self.bin(lvl + 1)?;
            a = Expr { k: EK::Bin(op, Box::new(a), Box::new(b)), pos };
            if lvl == 2 { if L[2].iter().any(|(s, _)| self.is(s)) { return err("E-PARSE", self.pos(), "comparisons do not chain; use `&&`"); } break; }
        }
        Ok(a)
    }
    fn unary(&mut self) -> Res<Expr> {
        let pos = self.pos();
        if self.eat("-") {
            let e = self.unary()?;
            return Ok(Expr { pos, k: match e.k { EK::Int(v) => EK::Int(-v), EK::Float(v) => EK::Float(-v), k => EK::Neg(Box::new(Expr { k, pos: e.pos })) } });
        }
        if self.eat("!") { let e = self.unary()?; return Ok(Expr { pos, k: EK::Not(Box::new(e)) }); }
        if self.eat("&") { let m = self.kw("mut"); let n = self.ident()?; return Ok(Expr { pos, k: EK::Ref(m, n) }); }
        if self.eat("(") { let e = self.expr()?; self.sym(")")?; return Ok(e); }
        let k = match self.peek().clone() {
            T::Int(v) => { self.i += 1; EK::Int(v) }
            T::Float(v) => { self.i += 1; EK::Float(v) }
            T::Str(s) => { self.i += 1; EK::Str(s) }
            T::Id(s) => {
                if s == "true" || s == "false" { self.i += 1; EK::Bool(s == "true") }
                else if s == "_" { self.i += 1; EK::Infer }
                else if s == "result" { self.i += 1; EK::Var(s) }
                else if let Some(p) = P::from_name(&s) {
                    self.i += 1; let w = self.eat("%"); self.sym("(")?; let e = self.expr()?; self.sym(")")?;
                    EK::Cast(p, w, Box::new(e))
                } else {
                    let n = self.ident()?;
                    if self.eat("(") {
                        let mut a = vec![];
                        while !self.eat(")") { a.push(self.expr()?); if !self.eat(",") { self.sym(")")?; break; } }
                        EK::Call(n, a)
                    } else if self.eat("[") { let e = self.expr()?; self.sym("]")?; EK::Index(n, Box::new(e)) }
                    else { EK::Var(n) }
                }
            }
            _ => return err("E-PARSE", pos, format!("expected an expression, found {}", self.show())),
        };
        Ok(Expr { k, pos })
    }
}
