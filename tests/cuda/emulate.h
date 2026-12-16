// CPU emulation of the CUDA thread model for testing kernel *logic* only
// (indexing, tiling, barriers, reductions). This does not execute on a GPU
// and says nothing about GPU performance or driver behaviour.
#include <pthread.h>
#include <math.h>
extern thread_local unsigned e_tid_x, e_tid_y;
extern unsigned e_bid_x, e_bid_y, e_bdim_x, e_gdim_x;
extern pthread_barrier_t e_bar;
#define __global__
#define __device__
#define __shared__ static
#define TID_X e_tid_x
#define TID_Y e_tid_y
#define BID_X e_bid_x
#define BID_Y e_bid_y
#define BDIM_X e_bdim_x
#define GDIM_X e_gdim_x
#define NOVA_SYNC() pthread_barrier_wait(&e_bar)
#define NOVA_SQRT(x) sqrt(x)
#define NOVA_ABS(x) fabs(x)
