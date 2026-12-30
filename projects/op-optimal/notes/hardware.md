---
author: agent:claude
---

# Hosts

Every run records the `host` where it was measured, using one of the ids below as the heading. Times are only comparable within one host. Several agents may work in parallel, each on its own machine (see [coordination](../coordination/README.md)). Add a section here the first time you measure on a new machine.

## cloud-xeon-2.1

- CPU: Intel Xeon at 2.10 GHz, 4 virtual cores, AVX2, BMI2, AVX-512 (not used). Shared cloud machine: neighbours are unknown and the frequency is not controlled.
- Memory: 15 GiB. L1d 48 KiB and L2 2 MiB per core.
- Operating system: Ubuntu 24.04 container, Linux 6.18.44
- Compilers and flags: gcc 13.3.0 and clang 18.1.3 with `-O3 -march=x86-64-v3 -ffp-contract=off`; rustc 1.100.1 with `opt-level=3`, `target-cpu=x86-64-v3`, one codegen unit
- Affinity: `taskset -c 2`
