---
title: First working compiler, before vectorisation
date: 2026-12-30 21:45
verdict: diagnostic
summary: The first Optimal compiler builds six kernels with no run-time checks, but its code runs at 0.51× the speed of the fastest C or Rust, because it uses no SIMD and no rotate instruction.
model: not captured
agent: claude
host: cloud-xeon-2.1
result: 0.51×
baseline: fastest of gcc, clang and Rust per kernel
opens: [vectorise loops, recognise rotations, narrow lanes]
cost: not captured
speedup: 0.51
how: Optimal asks the program to state value ranges and array sizes, proves that every access is valid, and so emits no safety checks. This run measures how good the remaining code is before any vector instructions, which process several values at once.
compared_with: The same six algorithms in C (gcc and clang) and safe Rust, fully optimised for the same processor and with the same results required.
faster_where: Slower than the fastest reference in all six. Close on pointer chasing, the prime sieve and the sparse matrix product (0.90× to 0.93×); far behind on SHA-256 (0.50×), matrix product (0.30×) and image blur (0.16×).
title_es: Primer compilador funcional, sin vectorización
how_es: Optimal pide al programa que declare rangos de valores y tamaños de arrays, demuestra que cada acceso es válido y por eso no genera comprobaciones de seguridad. Esta prueba mide la calidad del resto del código antes de usar instrucciones vectoriales, que procesan varios valores a la vez.
compared_with_es: Los mismos seis algoritmos en C (gcc y clang) y Rust seguro, con optimización completa para el mismo procesador y exigiendo los mismos resultados.
faster_where_es: Más lento que la mejor referencia en los seis. Cerca al seguir punteros, en la criba de primos y en el producto de matriz dispersa (de 0,90× a 0,93×); muy lejos en SHA-256 (0,50×), producto de matrices (0,30×) y desenfoque de imagen (0,16×).
---

# First working compiler, before vectorisation

Geometric mean against the fastest reference per kernel: **0.51×**. Against gcc with its vectoriser off, SHA-256 is 0.50×, blur 0.71× and matmul 0.86×, so SIMD explains only part of the gap.

- Raw data: [`results.json`](results.json): median, minimum and maximum over 7 processes per program, interleaved, each reporting the best of 15 to 40 repetitions.
- Timing covers the kernel only, not process start or input creation. References are `bench/ref.c` and `bench/ref.rs`.
- All five programs printed the same checksum for every kernel.
- Ranges between runs reach about 15%, so differences under roughly 10% on a single kernel are not evidence.
- The model identifier, tokens and cost were not recorded.
