// NovaJS CUDA kernels (float64 tensors).
//
// This one source is compiled three ways:
//   * clang's NVPTX backend at development time -> nova_kernels.ptx (embedded
//     in the runtime; regenerate with scripts/gen_ptx.sh);
//   * NVRTC at run time, for the exact GPU architecture, when the embedded PTX
//     cannot be loaded or NOVA_CUDA_NVRTC=1 is set;
//   * a host C++ compiler with a thread-model emulation (tests only:
//     scripts/cuda_kernel_logic_test.sh) to check indexing and reductions.
//
// Launch configuration expected by the runtime (crates/nova-runtime/src/cuda.rs):
//   element-wise / unary / scalar / partial reductions: 1-D grid, 256 threads
//   matmul: 2-D grid of 16x16 tiles, block (16,16)
//   transpose: 2-D grid of 16x16 tiles, block (16,16)

#if defined(NOVA_EMULATE)
#include "emulate.h"
#elif defined(__CUDACC_RTC__)
#define TID_X threadIdx.x
#define TID_Y threadIdx.y
#define BID_X blockIdx.x
#define BID_Y blockIdx.y
#define BDIM_X blockDim.x
#define GDIM_X gridDim.x
#define NOVA_SYNC() __syncthreads()
#define NOVA_SQRT(x) sqrt(x)
#define NOVA_ABS(x) fabs(x)
#else // clang -x cuda -nocudainc
#define __global__ __attribute__((global))
#define __shared__ __attribute__((shared))
#define __device__ __attribute__((device))
#define TID_X __nvvm_read_ptx_sreg_tid_x()
#define TID_Y __nvvm_read_ptx_sreg_tid_y()
#define BID_X __nvvm_read_ptx_sreg_ctaid_x()
#define BID_Y __nvvm_read_ptx_sreg_ctaid_y()
#define BDIM_X __nvvm_read_ptx_sreg_ntid_x()
#define GDIM_X __nvvm_read_ptx_sreg_nctaid_x()
#define NOVA_SYNC() __syncthreads()
#define NOVA_SQRT(x) __builtin_sqrt(x)
#define NOVA_ABS(x) __builtin_fabs(x)
#endif

#define GRID_STRIDE(i, n) for (long long i = (long long)BID_X * BDIM_X + TID_X; i < (n); i += (long long)GDIM_X * BDIM_X)

typedef long long i64;

__device__ static inline double nova_apply(int op, double x, double y) {
    return op == 0 ? x + y : op == 1 ? x - y : op == 2 ? x * y : x / y;
}

// out = a (op) b, same shape. op: 0 add, 1 sub, 2 mul, 3 div
extern "C" __global__ void nova_ew_binop(int op, i64 n, const double *a, const double *b, double *out) {
    GRID_STRIDE(i, n) out[i] = nova_apply(op, a[i], b[i]);
}

// out = a (op) s, or s (op) a when rev != 0
extern "C" __global__ void nova_ew_scalar(int op, i64 n, const double *a, double s, int rev, double *out) {
    GRID_STRIDE(i, n) out[i] = rev ? nova_apply(op, s, a[i]) : nova_apply(op, a[i], s);
}

// code: 0 relu, 1 sqrt, 2 abs (other unary functions run on the CPU so that
// results match the CPU libm bit-for-bit)
extern "C" __global__ void nova_unary(int code, i64 n, const double *a, double *out) {
    GRID_STRIDE(i, n) {
        double x = a[i];
        out[i] = code == 0 ? (x > 0.0 ? x : 0.0) : code == 1 ? NOVA_SQRT(x) : NOVA_ABS(x);
    }
}

// partial[block] = reduction of the block's grid-stride slice.
// code: 0 sum, 1 max, 2 min. blockDim.x must be 256.
extern "C" __global__ void nova_reduce_partial(int code, i64 n, const double *a, double *partial) {
    __shared__ double buf[256];
    double acc = code == 0 ? 0.0 : a[0];
    GRID_STRIDE(i, n) {
        double x = a[i];
        acc = code == 0 ? acc + x : code == 1 ? (x > acc ? x : acc) : (x < acc ? x : acc);
    }
    buf[TID_X] = acc;
    NOVA_SYNC();
    for (unsigned k = 128; k > 0; k >>= 1) {
        if (TID_X < k) {
            double o = buf[TID_X + k], m = buf[TID_X];
            buf[TID_X] = code == 0 ? m + o : code == 1 ? (o > m ? o : m) : (o < m ? o : m);
        }
        NOVA_SYNC();
    }
    if (TID_X == 0) partial[BID_X] = buf[0];
}

// C[m,n] = A[m,k] @ B[k,n], row-major; 16x16 shared-memory tiles.
// Used when cuBLAS is not available.
extern "C" __global__ void nova_matmul_tiled(i64 m, i64 k, i64 n, const double *A, const double *B, double *C) {
    __shared__ double ta[16][16];
    __shared__ double tb[16][16];
    i64 row = (i64)BID_Y * 16 + TID_Y, col = (i64)BID_X * 16 + TID_X;
    double acc = 0.0;
    for (i64 t = 0; t < k; t += 16) {
        ta[TID_Y][TID_X] = (row < m && t + TID_X < k) ? A[row * k + t + TID_X] : 0.0;
        tb[TID_Y][TID_X] = (col < n && t + TID_Y < k) ? B[(t + TID_Y) * n + col] : 0.0;
        NOVA_SYNC();
        for (int j = 0; j < 16; j++) acc += ta[TID_Y][j] * tb[j][TID_X];
        NOVA_SYNC();
    }
    if (row < m && col < n) C[row * n + col] = acc;
}

// out[c,r] = a[r,c] for an r x c matrix
extern "C" __global__ void nova_transpose(i64 rows, i64 cols, const double *a, double *out) {
    __shared__ double tile[16][17];
    i64 r = (i64)BID_Y * 16 + TID_Y, c = (i64)BID_X * 16 + TID_X;
    if (r < rows && c < cols) tile[TID_Y][TID_X] = a[r * cols + c];
    NOVA_SYNC();
    i64 orow = (i64)BID_X * 16 + TID_Y, ocol = (i64)BID_Y * 16 + TID_X;
    if (orow < cols && ocol < rows) out[orow * rows + ocol] = tile[TID_X][TID_Y];
}
