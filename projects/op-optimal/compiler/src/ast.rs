//! Surface syntax tree. No types are resolved here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pos { pub line: u32, pub col: u32 }

#[derive(Clone, Debug)]
pub struct Diag { pub code: &'static str, pub pos: Pos, pub msg: String, pub notes: Vec<String> }
pub type Res<T> = Result<T, Diag>;
pub fn err<T>(code: &'static str, pos: Pos, msg: impl Into<String>) -> Res<T> {
    Err(Diag { code, pos, msg: msg.into(), notes: vec![] })
}

/// Primitive value types.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum P { I8, I16, I32, I64, U8, U16, U32, U64, Bool, F32, F64, Ptr }
impl P {
    pub fn size(self) -> i64 {
        match self { P::I8 | P::U8 | P::Bool => 1, P::I16 | P::U16 => 2, P::I32 | P::U32 | P::F32 => 4, _ => 8 }
    }
    pub fn float(self) -> bool { matches!(self, P::F32 | P::F64) }
    pub fn int(self) -> bool { !self.float() && self != P::Bool && self != P::Ptr }
    pub fn signed(self) -> bool { matches!(self, P::I8 | P::I16 | P::I32 | P::I64) }
    pub fn range(self) -> (i128, i128) {
        match self {
            P::I8 => (-128, 127), P::I16 => (-32768, 32767),
            P::I32 => (i32::MIN as i128, i32::MAX as i128), P::I64 => (i64::MIN as i128, i64::MAX as i128),
            P::U8 => (0, 255), P::U16 => (0, 65535), P::U32 => (0, u32::MAX as i128), P::U64 => (0, u64::MAX as i128),
            P::Bool => (0, 1), _ => (i64::MIN as i128, u64::MAX as i128),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            P::I8 => "i8", P::I16 => "i16", P::I32 => "i32", P::I64 => "i64", P::U8 => "u8", P::U16 => "u16",
            P::U32 => "u32", P::U64 => "u64", P::Bool => "bool", P::F32 => "f32", P::F64 => "f64", P::Ptr => "ptr",
        }
    }
    pub fn from_name(s: &str) -> Option<P> {
        [P::I8, P::I16, P::I32, P::I64, P::U8, P::U16, P::U32, P::U64, P::Bool, P::F32, P::F64].into_iter().find(|p| p.name() == s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp { Add, Sub, Mul, Div, Rem, AddW, SubW, MulW, AddR, MulR, And, Or, Xor, Shl, Shr, Lt, Le, Gt, Ge, Eq, Ne, LAnd, LOr }

#[derive(Clone, Debug)]
pub struct Expr { pub k: EK, pub pos: Pos }
#[derive(Clone, Debug)]
pub enum EK {
    Int(i128), Float(f64), Bool(bool), Str(Vec<u8>), Var(String), Infer,
    Neg(Box<Expr>), Not(Box<Expr>), Bin(BinOp, Box<Expr>, Box<Expr>),
    Cast(P, bool, Box<Expr>), Index(String, Box<Expr>), Call(String, Vec<Expr>), Ref(bool, String),
}

/// Scalar type with an optional refinement `T{lo..hi}` (hi exclusive).
#[derive(Clone, Debug)]
pub struct STy { pub p: P, pub lo: Option<Expr>, pub hi: Option<Expr> }
#[derive(Clone, Debug)]
pub enum Ty { S(STy), Arr { mutable: bool, elem: STy, len: Expr } }

#[derive(Clone, Debug)]
pub struct Stmt { pub k: SK, pub pos: Pos }
#[derive(Clone, Debug)]
pub enum SK {
    Let { name: String, mutable: bool, ty: Option<STy>, init: Expr },
    Alloc { name: String, elem: STy, len: Expr },
    Assign(String, Expr),
    Store(String, Expr, Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Expr>, Vec<Stmt>),
    For { var: String, lo: Expr, hi: Expr, inv: Vec<Expr>, body: Vec<Stmt> },
    Region(Vec<Stmt>),
    Return(Option<Expr>), Break, Continue,
    Check(Expr), Prove(Expr), Expr(Expr),
}

#[derive(Clone, Debug)]
pub struct Fn {
    pub name: String, pub pos: Pos, pub params: Vec<(String, Ty)>, pub ret: Option<STy>,
    pub effects: Vec<String>, pub requires: Vec<Expr>, pub ensures: Vec<Expr>, pub body: Vec<Stmt>,
    pub std: bool,
}
#[derive(Clone, Debug, Default)]
pub struct Program { pub consts: Vec<(String, P, Expr)>, pub fns: Vec<Fn> }
