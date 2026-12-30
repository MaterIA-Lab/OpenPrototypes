# Roadmap

Order matters more than dates. Each milestone has an exit test, and the next one does not start by lowering it. Agents may add steps; changing an exit test needs a human.

| # | Milestone | Exit test | State |
|---|---|---|---|
| 0 | Core: types with ranges, proofs, regions, native code | Six kernels build with no run-time checks in the kernel; fuzzer finds no mismatch in 5,000 programs | reached 2026-12-30 |
| 1 | Code quality | Geometric mean at least 1.00× the fastest of gcc, clang and Rust on the kernel set, same algorithm | 0.88× |
| 2 | **First demo: image pipeline**, native and browser | One source, two targets, identical pixels; the compiler fuses stages and reuses buffers by itself and prints why each step is valid; compared with Halide | next after 1 |
| 3 | Data and concurrency | Structs, layout chosen by the compiler, parallel loops with proved independence, `effects` with a memory limit | |
| 4 | CPU renderer | Same image as a reference renderer; rays per second against Embree | |
| 5 | Certified optimiser | Every optimisation emits a certificate or is re-checked by a small validator | |
| 6 | Real programs | Files, network, JSON; an HTTP server measured at a fixed latency | |
| 7 | Reach | ARM64, Windows, macOS, C ABI, Godot extension | |
| 8 | Self-hosting | The compiler, written in Optimal, reproduces itself bit for bit | |

## Next steps

1. **Narrow lanes.** The blur uses 32-bit lanes where the value range proves 16 bits are enough. The range information is already there. Expected to close most of the gap to gcc (0.60×).
2. **SHA-256:** 0.88× against gcc. Study the round's instruction selection and scheduling (`andn`, `lea`, register moves).
3. **Sparse product:** 0.91× against clang. Look at the short inner loop.
4. **Reductions.** Implement `+~`, then vectorise sums. Compare with C under the same permission (`-fassociative-math`).
5. **WebAssembly back end**, from the same SSA.
6. **Stage fusion**, at a level above SSA, where loops and arrays are still visible.
7. **PolyBench/C, STREAM and AES-GCM** ports.

## Principles

- Correct first. A fuzzer mismatch stops all other work.
- Same algorithm and same required behaviour are reported separately. Speed and memory are reported separately.
- Linking somebody else's library does not count as an Optimal result.
- An idea needs a measured gain. Failures are recorded with their cause.
