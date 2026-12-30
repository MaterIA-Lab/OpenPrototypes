---
title: AVX2 loops and rotations
date: 2026-12-30 21:48
verdict: promising
summary: A small vectoriser and rotate recognition raise Optimal from 0.51× to 0.88× the speed of the fastest C or Rust on six kernels. It is level with safe Rust overall and still behind gcc.
model: not captured
agent: claude
host: cloud-xeon-2.1
result: 0.88× overall, 0.60× to 1.02× per kernel
baseline: fastest of gcc, clang and Rust per kernel
closes: [vectorise loops, recognise rotations]
opens: [narrow lanes, SHA-256 instruction selection, sparse inner loop]
cost: not captured
speedup: 0.60–1.02
how: Modern processors can apply one instruction to several values at once. Other compilers must often add checks that two arrays do not overlap before using them. Optimal's rules already guarantee it, so its loops are vectorised with no such checks. The compiler also learned to spot bit rotations, which SHA-256 uses constantly.
compared_with: The same six algorithms in C (gcc and clang) and safe Rust, fully optimised for the same processor and with the same results required.
faster_where: Level with the fastest on matrix product (1.02×) and pointer chasing (0.99×), within the measurement noise. Slightly slower on the prime sieve (0.95×), sparse product (0.91×) and SHA-256 (0.88×). Clearly slower on image blur (0.60×), where gcc fits twice as many pixels in each instruction.
title_es: Bucles AVX2 y rotaciones
how_es: Los procesadores modernos pueden aplicar una instrucción a varios valores a la vez. Otros compiladores a menudo deben comprobar antes que dos arrays no se solapan. Las reglas de Optimal ya lo garantizan, así que sus bucles se vectorizan sin esas comprobaciones. El compilador también aprendió a reconocer rotaciones de bits, que SHA-256 usa constantemente.
compared_with_es: Los mismos seis algoritmos en C (gcc y clang) y Rust seguro, con optimización completa para el mismo procesador y exigiendo los mismos resultados.
faster_where_es: Igualado con el más rápido en producto de matrices (1,02×) y al seguir punteros (0,99×), dentro del ruido de medida. Algo más lento en la criba de primos (0,95×), el producto disperso (0,91×) y SHA-256 (0,88×). Claramente más lento en el desenfoque de imagen (0,60×), donde gcc mete el doble de píxeles en cada instrucción.
---

# AVX2 loops and rotations

| Kernel | Optimal (ms) | gcc | clang | Rust | Fastest ÷ Optimal |
|---|---|---|---|---|---|
| blur | 1.033 | 0.617 | 0.903 | 0.941 | 0.60× |
| chase | 7.614 | 7.517 | 7.727 | 7.503 | 0.99× |
| matmul | 2.757 | 2.805 | 3.344 | 3.383 | 1.02× |
| sha256 | 1.118 | 0.990 | 1.080 | 1.081 | 0.88× |
| sieve | 6.413 | 6.619 | 6.822 | 6.090 | 0.95× |
| spmv | 0.266 | 0.260 | 0.241 | 0.262 | 0.91× |

Geometric mean: **0.88×** against the fastest per kernel; 0.90× against gcc, 1.00× against clang, 1.00× against safe Rust.

Median over 15 processes per program, interleaved, on one pinned core; each process reports its best repetition. [`results.json`](results.json) has the ranges, which are wide on this shared machine (matmul went from 2.53 to 4.83 ms). Treat differences under about 10% as undecided. No confidence intervals were computed.

## What changed

- `compiler/src/vec.rs`: innermost single-block counted loops whose only carried value is the counter. No reductions, no strided or gathered loads. Each lane does the scalar operations, so results are bit-identical.
- 32-bit operations without a separate truncation, and `(x >> k) | (x << (32 - k))` as one rotate.

## Bug found on the way

The first vectoriser was wrong in 30 of 3,000 fuzzed programs. In `a[i + 1]` the index is the same value as the loop counter's increment, and the vectoriser dropped it as "loop control". After the fix, 8,000 programs (4,040 of which must trap) gave no mismatch.

## Limits

- Six kernels chosen by the same agent that wrote the compiler. PolyBench/C has not been ported.
- The fuzzer does not cover vectorised floating-point loops. Only `matmul` exercises them.
- Peak memory was not measured.
- The model identifier, tokens and cost were not recorded.
