/* Reference implementation of the NovaJS accelerator adapter contract
 * (include/nova_accel_adapter.h), running on the CPU with host memory.
 *
 * Purpose: test NovaJS's side of the contract (loading, ABI checks, buffer
 * life cycle, residency, error propagation). It is NOT GPUX and is not an
 * accelerator; results obtained with it say nothing about GPUX.
 *
 * Fault injection for tests: REF_ADAPTER_FAIL=<op> makes that op fail;
 * REF_ADAPTER_ABI=<n> reports a different ABI version.
 */
#include "../../crates/nova-runtime/include/nova_accel_adapter.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static char err[256];
static long live_buffers = 0;
static int fail(const char *op) {
    const char *f = getenv("REF_ADAPTER_FAIL");
    if (f && strcmp(f, op) == 0) { snprintf(err, sizeof err, "injected failure in %s", op); return 1; }
    return 0;
}
static int count(void) { return 1; }
static const char *dname(int d) { (void)d; return "reference CPU adapter (host memory, not a GPU)"; }
static int sel(int d) { return d == 0 ? 0 : 1; }
static void *alloc_(size_t n) { live_buffers++; return calloc(n ? n : 1, sizeof(double)); }
static void release(void *b) { if (b) { live_buffers--; free(b); } }
static int up(void *dst, const double *src, size_t n) { if (fail("upload")) return 1; memcpy(dst, src, n * 8); return 0; }
static int down(double *dst, const void *src, size_t n) { if (fail("download")) return 1; memcpy(dst, src, n * 8); return 0; }
static double ap(int op, double x, double y) { return op == 0 ? x + y : op == 1 ? x - y : op == 2 ? x * y : x / y; }
static int binop(int op, size_t n, const void *a, const void *b, void *o) {
    if (fail("binop")) return 1;
    const double *x = a, *y = b; double *z = o;
    for (size_t i = 0; i < n; i++) z[i] = ap(op, x[i], y[i]);
    return 0;
}
static int scalar(int op, size_t n, const void *a, double s, int rev, void *o) {
    if (fail("scalar")) return 1;
    const double *x = a; double *z = o;
    for (size_t i = 0; i < n; i++) z[i] = rev ? ap(op, s, x[i]) : ap(op, x[i], s);
    return 0;
}
static int unary(int code, size_t n, const void *a, void *o) {
    if (fail("unary")) return 1;
    const double *x = a; double *z = o;
    for (size_t i = 0; i < n; i++) z[i] = code == 0 ? (x[i] > 0 ? x[i] : 0) : code == 1 ? sqrt(x[i]) : fabs(x[i]);
    return 0;
}
static int reduce(int code, size_t n, const void *a, double *r) {
    if (fail("reduce")) return 1;
    const double *x = a; double acc = code == 0 ? 0 : x[0];
    for (size_t i = 0; i < n; i++) acc = code == 0 ? acc + x[i] : code == 1 ? fmax(acc, x[i]) : fmin(acc, x[i]);
    *r = acc;
    return 0;
}
static int matmul(size_t m, size_t k, size_t n, const void *a, const void *b, void *c) {
    if (fail("matmul")) return 1;
    const double *A = a, *B = b; double *C = c;
    for (size_t i = 0; i < m; i++) for (size_t j = 0; j < n; j++) { double s = 0; for (size_t t = 0; t < k; t++) s += A[i * k + t] * B[t * n + j]; C[i * n + j] = s; }
    return 0;
}
static int transpose(size_t r, size_t c, const void *a, void *o) {
    const double *x = a; double *z = o;
    for (size_t i = 0; i < r; i++) for (size_t j = 0; j < c; j++) z[j * r + i] = x[i * c + j];
    return 0;
}
static const char *last(void) { return err; }

static NovaAccelAdapterV1 V = {NOVA_ACCEL_ADAPTER_ABI, "nova-reference-cpu-adapter", count, dname, sel, alloc_, release, up, down,
                               binop, scalar, unary, reduce, matmul, transpose, last};

const NovaAccelAdapterV1 *nova_accel_adapter_v1(void) {
    const char *abi = getenv("REF_ADAPTER_ABI");
    if (abi) V.abi_version = (uint32_t)atoi(abi);
    return &V;
}

__attribute__((destructor)) static void report(void) {
    if (getenv("REF_ADAPTER_REPORT")) fprintf(stderr, "reference adapter: %ld live buffers at exit\n", live_buffers);
}
