# Optimal: language specification (v0, what stage 0 implements)

Optimal gives the compiler enough mathematics to decide which checks are needed and which transformations are valid. It is written by machines, so it prefers being explicit over being short. This document describes what works today. Planned features are only in [ROADMAP.md](ROADMAP.md).

## Program

```
const N: i64 = 1024;

fn sum(n: i64{0..1000000}, a: &[i32; n]) -> i64 {
    var s: i64 = 0;
    for i in 0..n { s = s +% i64(a[i]); }
    return s;
}

fn main() -> i32 effects io, alloc {
    region { let a = alloc [i32; N]; print_i64(sum(_, &a)); newline(); }
    return 0;
}
```

There are no implicit conversions, no shadowing, no global mutable state, no undefined behaviour in accepted programs (see "Trust" for what that claim rests on), and no `unsafe`.

## Types

| Type | Meaning |
|---|---|
| `i8 i16 i32 i64 u8 u16 u32 u64` | integers of exact width |
| `f32 f64` | IEEE 754, evaluated strictly in the order written, never fused |
| `bool` | `true` or `false` |
| `T{lo..hi}` | integer with `lo <= x < hi`; either side may be missing; the bounds may name earlier parameters. No space before `{` |
| `&[T; n]`, `&mut [T; n]` | array parameter whose length is the expression `n`; shared or exclusive |

Arrays exist only as region allocations and parameters. They cannot be stored or returned, so nothing can outlive its region. Elements may be refined: `[i32{0..n}; n]` is an array whose values are valid indices of an array of length `n`.

## Operations

| Written | Meaning |
|---|---|
| `+ - *` on integers | the exact result; that it fits the type must be proved, or it is checked |
| `+% -% *%` | wrap modulo 2^width, always |
| `/ %` on integers | truncate toward zero; the divisor must not be 0, and `MIN / -1` is not allowed |
| `<< >>` | the amount must be in `0..width`; `<<` discards high bits; `>>` keeps the sign on signed types |
| `+ - * /` on floats | IEEE 754, round to nearest |
| `i32(x)` | conversion that must preserve the value (float to integer truncates and must be in range) |
| `i32%(x)` | wrapping conversion between integers |
| `&& \|\| !` | booleans, short-circuit |

Comparisons do not chain. `+~ *~` (float arithmetic the compiler may reassociate) are reserved: using them is an error today.

Built in: `sqrt`, `min`, `max`, `select(c, a, b)`, `bits`, `from_bits`, `clock_ns`, `sys_read(fd, &mut buf, from, count)`, `sys_write(fd, &buf, from, count)`.

## Proof obligations

Every index, exact operation, conversion, division, shift, range type, call precondition and postcondition creates an obligation. Three things can happen:

1. **Proved.** No code is generated for it.
2. **Not proved, and the function declares `effects trap`.** It is checked at run time.
3. **Not proved, and it does not.** The program is rejected with `E-PROOF`, listing the inequality needed and the facts known.

`optimal check` reports how many of each a function has. Facts come from range types, conditions, `for` bounds, and:

- `requires e` / `ensures e` (with `result`): function contract.
- `invariant e` after a `while` or `for` header: must hold on entry and after every iteration.
- `check e;`: a run-time check that becomes a fact. Needs `trap`.
- `prove e;`: must be proved at compile time. Never generates code.

An argument written `_` is inferred when it is the length of an array argument.

## Effects

`io`, `alloc` and `trap`. A function must declare the ones it uses or inherits from calls. A function without `alloc` allocates nothing; one without `trap` can never stop the program with a failed check.

## Memory

`region { ... }` opens an arena. `let a = alloc [T; n];` allocates in the innermost one, zeroed (so 0 must belong to the element range). Everything is freed when the region closes, with no other bookkeeping.

An array passed as `&mut` cannot be passed a second time in the same call (`E-ALIAS`). Two array parameters therefore never overlap when one is mutable, and the optimiser relies on it.

## Traps

A failed check prints `trap: <what> failed at <file>:<line>:<column>` to standard error and exits with code 101. A check may run earlier than written, for example before the loop that contains it, but never before an input or output operation that precedes it.

## Errors

`E-LEX E-PARSE E-NAME E-TYPE E-PROOF E-EFFECT E-MUT E-ALIAS E-REGION E-RANGE E-CONST E-DEAD E-INFER E-MAIN E-TODO`. With `--json`, errors and proof reports are machine-readable.

## Compiler

`parse → sema (types, obligations, SSA) → opt (inline, value numbering, loop-invariant motion, vectorise) → x64 (registers, encoding) → elf`. It writes machine code and the ELF file itself: no LLVM, C compiler, assembler, linker or libc. Stage 0 is written in Rust with no dependencies.

The target is Linux on x86-64-v3 (AVX2, BMI2).

## Trust

What "proved" rests on today, stated plainly:

- The **prover is not trusted**. It searches for a certificate, and `compiler/src/kernel.rs` (82 lines, independent arithmetic) re-checks every one.
- **Still trusted, not verified:** the translation from source to obligations and facts (`sema.rs`), every optimisation, instruction encoding, and the Rust compiler that builds stage 0. A bug there can break safety. Tests and a differential fuzzer look for such bugs; they do not prove their absence.
- Running out of stack is not checked.
