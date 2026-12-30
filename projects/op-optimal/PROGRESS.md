# Progress

A living summary of what has been tried and what was learned, written for people. The detailed, agent-oriented state is in [notes/agent-brief.md](notes/agent-brief.md). The final summary will go in [SUMMARY.md](SUMMARY.md) when the project closes.

_Last updated: 2026-12-30._

## Where we are

There is a working compiler. It turns Optimal programs into small Linux programs (the image blur is 2.5 KB) without any other tool underneath. On six small tests it reaches **0.88×** the speed of the fastest of gcc, clang and Rust. So it is not faster than them yet. It is level with Rust written in its safe subset.

## What works so far

- **Safety without checks, on these tests.** In all six kernels the compiler proved every array access and every arithmetic operation, so no safety check is left. SHA-256 also gives the official NIST answer for "abc".
- **Using that knowledge.** Loops are vectorised without first testing whether arrays overlap, because the language already rules it out. The matrix product is level with gcc (1.02×, within noise).
- **Finding our own bugs.** A program generator compares the compiler with a separate, simple interpreter. It found several real bugs on the first day, all fixed. The last 8,000 programs matched.

## What does not work

- **Image blur is slower (0.60×).** gcc handles twice as many pixels per instruction. Optimal has the information to do the same but does not use it yet.
- **SHA-256 (0.88×) and the sparse product (0.91×)** are behind the best reference.
- **"Proved" has limits.** Proofs are re-checked by a small independent program, but the rest of the compiler still has to be trusted.
- **Missing:** structs, threads, the browser, network, sums in vector form, any system other than Linux on x86-64.

## What comes next

Close the speed gap, then build the first demo: an image pipeline from one source for both native and browser. See [ROADMAP.md](ROADMAP.md).

## All experiments

Generated from the run logs by `scripts/build_progress.py`. Newest first.

<!-- RUNS:START -->
2 runs: 1 promising, 1 diagnostic.

| Date | Run | Verdict | Result | What we learned |
|---|---|---|---|---|
| 2026-12-30 21:48 | [AVX2 loops and rotations](runs/2026-12-30-simd-and-rotations/) | 🟡 promising | 0.88× overall, 0.60× to 1.02× per kernel | A small vectoriser and rotate recognition raise Optimal from 0.51× to 0.88× the speed of the fastest C or Rust on six kernels. It is level with safe Rust overall and still behind gcc. |
| 2026-12-30 21:45 | [First working compiler, before vectorisation](runs/2026-12-30-scalar-baseline/) | 🔎 diagnostic | 0.51× | The first Optimal compiler builds six kernels with no run-time checks, but its code runs at 0.51× the speed of the fastest C or Rust, because it uses no SIMD and no rotate instruction. |
<!-- RUNS:END -->
