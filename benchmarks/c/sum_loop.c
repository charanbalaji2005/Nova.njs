#include <stdio.h>
#include <stdint.h>
int main(){ int64_t s=0; for(int64_t i=0;i<50000000;i++){ int64_t m=i%1000; s+=m*m%7; } printf("%lld\n",(long long)s); }
