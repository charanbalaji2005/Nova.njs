#include <stdio.h>
#include <stdlib.h>
int main(){ int n=256; double*a=malloc(8*n*n),*b=malloc(8*n*n),*c=calloc(n*n,8); for(int i=0;i<n*n;i++){a[i]=(i%13)*0.5;b[i]=(i%7)*0.25;}
for(int i=0;i<n;i++)for(int k=0;k<n;k++){double aik=a[i*n+k];for(int j=0;j<n;j++)c[i*n+j]+=aik*b[k*n+j];}
double s=0;for(int i=0;i<n*n;i++)s+=c[i];printf("%lld\n",(long long)s);}
