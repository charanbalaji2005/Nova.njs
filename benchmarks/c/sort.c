#include <stdio.h>
#include <stdlib.h>
#include <stdint.h>
static int cmp(const void*a,const void*b){ int64_t x=*(const int64_t*)a,y=*(const int64_t*)b; return (x>y)-(x<y); }
int main(){ long n=2000000; int64_t*a=malloc(n*8); int64_t x=12345; for(long i=0;i<n;i++){ x=(x*1103515245+12345)%2147483648LL; a[i]=x; } qsort(a,n,8,cmp); printf("%lld\n",(long long)(a[0]+a[n/2]+a[n-1])); }
