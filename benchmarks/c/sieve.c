#include <stdio.h>
#include <stdlib.h>
#include <stdbool.h>
int main(){ long n=20000000; bool*c=calloc(n+1,1); long count=0; for(long i=2;i<=n;i++){ if(!c[i]){count++; for(long j=i*i;j<=n;j+=i) c[j]=true;} } printf("%ld\n",count); }
