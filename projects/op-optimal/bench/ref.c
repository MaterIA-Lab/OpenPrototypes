// Same algorithms as kernels/*.opt. Kernels are noinline so the compiler cannot specialise them for the driver.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <stdbool.h>
#include <time.h>
#include <math.h>
#define NI __attribute__((noinline))
#define R restrict
static int64_t now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec * 1000000000LL + t.tv_nsec; }
static uint64_t bits(double x) { uint64_t u; memcpy(&u, &x, 8); return u; }
#define TIME(reps, call, after) int64_t best = INT64_MAX; for (int64_t r = 0; r < reps; r++) { int64_t t = now(); call; t = now() - t; if (t < best) best = t; after; }
NI int64_t sieve(int64_t n, bool *R c) { for (int64_t i = 0; i < n; i++) c[i] = false; int64_t k = 0; for (int64_t i = 2; i < n; i++) if (!c[i]) { k++; if (i <= 10000) for (int64_t j = i * i; j < n; j += i) c[j] = true; } return k; }
NI void matmul(int64_t n, const double *R a, const double *R b, double *R c) { for (int64_t i = 0; i < n * n; i++) c[i] = 0; for (int64_t i = 0; i < n; i++) for (int64_t k = 0; k < n; k++) { double x = a[i * n + k]; for (int64_t j = 0; j < n; j++) c[i * n + j] += x * b[k * n + j]; } }
NI int64_t chase(const int32_t *R nx, int64_t steps) { int32_t at = 0; int64_t s = 0; for (int64_t i = 0; i < steps; i++) { s += at; at = nx[at]; } return s; }
NI void spmv(int64_t n, const int32_t *R row, const int32_t *R col, const double *R v, const double *R x, double *R y) { for (int64_t i = 0; i < n; i++) { double s = 0; for (int32_t k = row[i]; k < row[i + 1]; k++) s += v[k] * x[col[k]]; y[i] = s; } }
NI void blur(int64_t w, int64_t h, const uint8_t *R s, uint8_t *R d) { for (int64_t y = 1; y < h - 1; y++) for (int64_t x = 1; x < w - 1; x++) { const uint8_t *p = s + y * w + x; int a = p[-w - 1] + p[-w] + p[-w + 1], b = p[-1] + p[0] + p[1], c = p[w - 1] + p[w] + p[w + 1]; d[y * w + x] = (uint8_t)(((a + b + c) * 7282) >> 16); } }
static inline uint32_t rot(uint32_t x, int k) { return x >> k | x << (32 - k); }
NI void sha(int64_t n, const uint32_t *R k, const uint32_t *R m, uint32_t *R h, uint32_t *R w) { for (int64_t B = 0; B < n; B++) { for (int i = 0; i < 16; i++) w[i] = m[B * 16 + i]; for (int i = 16; i < 64; i++) { uint32_t x = w[i - 15], y = w[i - 2]; w[i] = w[i - 16] + (rot(x, 7) ^ rot(x, 18) ^ x >> 3) + w[i - 7] + (rot(y, 17) ^ rot(y, 19) ^ y >> 10); }
  uint32_t a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], hh = h[7]; for (int i = 0; i < 64; i++) { uint32_t t1 = hh + (rot(e, 6) ^ rot(e, 11) ^ rot(e, 25)) + ((e & f) ^ (~e & g)) + k[i] + w[i], t2 = (rot(a, 2) ^ rot(a, 13) ^ rot(a, 22)) + ((a & b) ^ (a & c) ^ (b & c)); hh = g; g = f; f = e; e = d + t1; d = c; c = b; b = a; a = t1 + t2; } h[0] += a; h[1] += b; h[2] += c; h[3] += d; h[4] += e; h[5] += f; h[6] += g; h[7] += hh; } }
int main(int argc, char **argv) {
  char *K = argv[1]; (void)argc;
  if (!strcmp(K, "sieve")) { int64_t n = 2000000, s = 0; bool *c = calloc(n, 1); TIME(15, s += sieve(n, c), ) printf("%ld %ld\n", best, s); }
  if (!strcmp(K, "matmul")) { int64_t n = 256; double *a = malloc(n * n * 8), *b = malloc(n * n * 8), *c = calloc(n * n, 8), s = 0; for (int64_t i = 0; i < n * n; i++) { a[i] = (i % 7) * 0.25; b[i] = (i % 11) - 3.0; } TIME(15, matmul(n, a, b, c), s += c[(r * 7919) % (n * n)]) printf("%ld %lu\n", best, bits(s)); }
  if (!strcmp(K, "chase")) { int64_t n = 4096, s = 0; int32_t *x = malloc(n * 4); for (int64_t i = 0; i < n; i++) x[i] = (i * 1597 + 51) % n; TIME(15, s += chase(x, 4000000), ) printf("%ld %ld\n", best, s); }
  if (!strcmp(K, "spmv")) { int64_t n = 20000, m = n * 16; int32_t *row = malloc((n + 1) * 4), *col = malloc(m * 4); double *v = malloc(m * 8), *x = malloc(n * 8), *y = calloc(n, 8), s = 0; for (int64_t i = 0; i <= n; i++) row[i] = i * 16; for (int64_t k = 0; k < m; k++) { col[k] = (k * 7919 + 13) % n; v[k] = (k % 13) * 0.5; } for (int64_t i = 0; i < n; i++) x[i] = (i % 17) - 8.0; TIME(40, spmv(n, row, col, v, x, y), s += y[(r * 7919) % n]) printf("%ld %lu\n", best, bits(s)); }
  if (!strcmp(K, "blur")) { int64_t w = 1920, h = 1080, sum = 0; uint8_t *s = malloc(w * h), *d = calloc(w * h, 1); uint32_t z = 12345; for (int64_t i = 0; i < w * h; i++) { z = z * 1664525 + 1013904223; s[i] = z >> 24; } TIME(15, blur(w, h, s, d), sum += d[(r * 131071) % (h * w)]) for (int64_t i = 0; i < w * h; i++) sum = (int64_t)((uint64_t)sum * 31 + d[i]); printf("%ld %ld\n", best, sum); }
  if (!strcmp(K, "sha256")) { uint32_t k[64], w[64] = {0}, h[8] = {0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19}; for (int p = 2, c = 0; c < 64; p++) { int q = 2; while (q < p && p % q) q++; if (q == p) k[c++] = (uint32_t)(uint64_t)(cbrtl(p) * 4294967296.0L); } int64_t n = 4096; uint32_t *m = malloc(n * 64); for (int64_t i = 0; i < n * 16; i++) m[i] = (uint32_t)(i * 2654435761LL); TIME(25, sha(n, k, m, h, w), ) printf("%ld %lu\n", best, (uint64_t)h[0] << 32 | h[7]); }
}
