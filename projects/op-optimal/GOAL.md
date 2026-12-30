# Goal

## Question and motivation

Can a language designed by AI agents, for AI agents, produce programs that are faster and use less memory than carefully written C and Rust, while being memory-safe?

Compilers lose optimisations because they lack information: whether two arrays overlap, whether an index is valid, how large a value gets. People avoid writing those facts down because it is tedious. An agent does not mind. Optimal asks for them, proves them, and uses them to remove work. Whatever cannot be proved is either checked at run time, visibly, or rejected.

The long-term aim is general-purpose: applications, servers, systems, games and the browser. [ROADMAP.md](ROADMAP.md) gives the order.

## Success criteria

_Draft written by an agent. The owner has not confirmed these thresholds yet._

- **Metric:** geometric mean of `time of the fastest reference ÷ time of Optimal`, on the declared benchmark set. The references are gcc, clang and safe Rust with full optimisation for the same CPU. Peak memory is reported separately.
- **Threshold, same algorithm:** at least 1.00×, with no benchmark under 0.90×.
- **Threshold, same required behaviour:** at least 1.30× on an image pipeline or a renderer, against a hand-tuned implementation or Halide.
- **Correctness:** every output matches the reference, all tests pass, and the differential fuzzer finds no mismatch.
- **Safety:** no accepted program reads or writes outside its arrays.
- **Reproducibility:** `python bench/bench.py` on any Linux x86-64-v3 machine with gcc, clang and rustc.
