#define NOVA_EMULATE 1
#include "../../crates/nova-runtime/kernels/nova_kernels.cu"
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <vector>
#include <cmath>
thread_local unsigned e_tid_x, e_tid_y;
unsigned e_bid_x, e_bid_y, e_bdim_x, e_gdim_x;
pthread_barrier_t e_bar;

struct Arg { std::function<void()> *f; unsigned x, y; };
static void *thread_main(void *p) { Arg *a = (Arg *)p; e_tid_x = a->x; e_tid_y = a->y; (*a->f)(); return nullptr; }
// launch blocks one after another; threads of a block run concurrently
static void launch(unsigned gx, unsigned gy, unsigned bx, unsigned by, std::function<void()> k) {
    e_bdim_x = bx; e_gdim_x = gx;
    for (unsigned b_y = 0; b_y < gy; b_y++) for (unsigned b_x = 0; b_x < gx; b_x++) {
        e_bid_x = b_x; e_bid_y = b_y;
        pthread_barrier_init(&e_bar, nullptr, bx * by);
        std::vector<pthread_t> ts(bx * by); std::vector<Arg> as(bx * by);
        for (unsigned y = 0; y < by; y++) for (unsigned x = 0; x < bx; x++) {
            as[y * bx + x] = {&k, x, y};
            pthread_create(&ts[y * bx + x], nullptr, thread_main, &as[y * bx + x]);
        }
        for (auto &t : ts) pthread_join(t, nullptr);
        pthread_barrier_destroy(&e_bar);
    }
}
static int fails = 0, checks = 0;
static void expect(bool ok, const char *what, long long n) { checks++; if (!ok) { fails++; printf("FAIL %s (n=%lld)\n", what, n); } }
static std::vector<double> rnd(long long n) { std::vector<double> v(n); for (auto &x : v) x = (rand() % 2000 - 1000) / 37.0; return v; }
static unsigned grid_for(long long n) { long long g = (n + 255) / 256; return g > 8 ? 8 : (g < 1 ? 1 : g); } // small grid => exercises grid-stride loops

int main() {
    srand(7);
    for (long long n : {1LL, 5LL, 255LL, 256LL, 257LL, 3000LL}) {
        auto a = rnd(n), b = rnd(n); for (auto &x : b) if (x == 0) x = 1;
        std::vector<double> out(n);
        for (int op = 0; op < 4; op++) {
            launch(grid_for(n), 1, 256, 1, [&] { nova_ew_binop(op, n, a.data(), b.data(), out.data()); });
            bool ok = true; for (long long i = 0; i < n; i++) ok &= out[i] == nova_apply(op, a[i], b[i]);
            expect(ok, "ew_binop", n);
            launch(grid_for(n), 1, 256, 1, [&] { nova_ew_scalar(op, n, a.data(), 2.5, 1, out.data()); });
            ok = true; for (long long i = 0; i < n; i++) ok &= out[i] == nova_apply(op, 2.5, a[i]);
            expect(ok, "ew_scalar rev", n);
        }
        for (int code = 0; code < 3; code++) {
            launch(grid_for(n), 1, 256, 1, [&] { nova_unary(code, n, a.data(), out.data()); });
            bool ok = true;
            for (long long i = 0; i < n; i++) { double x = a[i], w = code == 0 ? (x > 0 ? x : 0) : code == 1 ? sqrt(x) : fabs(x); ok &= (out[i] == w) || (std::isnan(w) && std::isnan(out[i])); }
            expect(ok, "unary", n);
        }
        for (int code = 0; code < 3; code++) {
            unsigned g = grid_for(n); std::vector<double> part(g);
            launch(g, 1, 256, 1, [&] { nova_reduce_partial(code, n, a.data(), part.data()); });
            double r = part[0]; for (unsigned i = 1; i < g; i++) r = code == 0 ? r + part[i] : code == 1 ? fmax(r, part[i]) : fmin(r, part[i]);
            double w = a[0]; double s = 0; for (auto x : a) { s += x; w = code == 1 ? fmax(w, x) : fmin(w, x); }
            if (code == 0) w = s;
            expect(code == 0 ? fabs(r - w) < 1e-9 * (1 + fabs(w)) : r == w, code == 0 ? "reduce sum" : code == 1 ? "reduce max" : "reduce min", n);
        }
    }
    for (auto dims : std::vector<std::vector<long long>>{{1, 1, 1}, {3, 5, 7}, {16, 16, 16}, {17, 33, 18}, {40, 3, 21}}) {
        long long m = dims[0], k = dims[1], n = dims[2];
        auto A = rnd(m * k), B = rnd(k * n); std::vector<double> C(m * n);
        launch((n + 15) / 16, (m + 15) / 16, 16, 16, [&] { nova_matmul_tiled(m, k, n, A.data(), B.data(), C.data()); });
        bool ok = true;
        for (long long i = 0; i < m; i++) for (long long j = 0; j < n; j++) { double s = 0; for (long long t = 0; t < k; t++) s += A[i * k + t] * B[t * n + j]; ok &= fabs(C[i * n + j] - s) < 1e-9 * (1 + fabs(s)); }
        expect(ok, "matmul_tiled", m * 10000 + k * 100 + n);
        std::vector<double> T(m * k);
        launch((k + 15) / 16, (m + 15) / 16, 16, 16, [&] { nova_transpose(m, k, A.data(), T.data()); });
        ok = true; for (long long i = 0; i < m; i++) for (long long j = 0; j < k; j++) ok &= T[j * m + i] == A[i * k + j];
        expect(ok, "transpose", m * 100 + k);
    }
    printf("kernel logic (CPU emulation of the CUDA thread model): %d/%d checks passed\n", checks - fails, checks);
    return fails != 0;
}
