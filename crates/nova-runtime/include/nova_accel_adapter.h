/* NovaJS external accelerator adapter contract, ABI version 1.
 *
 * This is the integration point designed for GPUX (and usable by any other
 * accelerator runtime). An adapter is a shared library that exports
 *
 *     const NovaAccelAdapterV1 *nova_accel_adapter_v1(void);
 *
 * NovaJS loads it at run time from $NOVA_GPUX_LIB (default name
 * "libgpux_nova.so") when a program uses `accelerate(device: "gpux")`,
 * `device.gpux(i)`, or when the auto planner considers the adapter.
 *
 * STATUS: no GPUX adapter is bundled. The GPUX repository was not available
 * when this contract was written, so these signatures are NovaJS's proposal,
 * not GPUX's actual API. The contract is exercised by tests with a reference
 * adapter that runs on the CPU (tests/accel_adapter/reference_adapter.c);
 * that adapter is NOT GPUX and its results say nothing about GPUX.
 *
 * Conventions
 *   - all tensors are dense, row-major float64 arrays of `n` elements;
 *   - buffers are opaque handles returned by alloc(); NovaJS never
 *     dereferences them;
 *   - every int-returning function returns 0 on success and nonzero on
 *     failure, after which last_error() describes the failure;
 *   - calls are serialised by NovaJS (one at a time per process);
 *   - functions may block until the result is complete (NovaJS reads results
 *     right after the call returns).
 */
#ifndef NOVA_ACCEL_ADAPTER_H
#define NOVA_ACCEL_ADAPTER_H
#include <stddef.h>
#include <stdint.h>

#define NOVA_ACCEL_ADAPTER_ABI 1

typedef struct NovaAccelAdapterV1 {
    uint32_t abi_version; /* must be NOVA_ACCEL_ADAPTER_ABI */
    const char *name;     /* shown in `nova gpu info` and planner reports */

    int (*device_count)(void);
    const char *(*device_name)(int device);
    int (*select_device)(int device);

    void *(*alloc)(size_t n);                              /* n float64 elements; NULL on failure */
    void (*release)(void *buf);
    int (*upload)(void *dst, const double *src, size_t n); /* host -> device */
    int (*download)(double *dst, const void *src, size_t n);

    /* op: 0 add, 1 sub, 2 mul, 3 div */
    int (*binop)(int op, size_t n, const void *a, const void *b, void *out);
    /* out = a op s, or s op a when rev != 0 */
    int (*scalar)(int op, size_t n, const void *a, double s, int rev, void *out);
    /* code: 0 relu, 1 sqrt, 2 abs */
    int (*unary)(int code, size_t n, const void *a, void *out);
    /* code: 0 sum, 1 max, 2 min; n >= 1 */
    int (*reduce)(int code, size_t n, const void *a, double *result);
    /* row-major C[m,n] = A[m,k] @ B[k,n] */
    int (*matmul)(size_t m, size_t k, size_t n, const void *a, const void *b, void *c);
    /* optional (may be NULL): out[c,r] = a[r,c] */
    int (*transpose)(size_t rows, size_t cols, const void *a, void *out);

    const char *(*last_error)(void);
} NovaAccelAdapterV1;

typedef const NovaAccelAdapterV1 *(*nova_accel_adapter_v1_fn)(void);

#endif
