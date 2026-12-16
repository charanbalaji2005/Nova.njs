#include <stdio.h>
#include <stdlib.h>
int main(){ int n=1024; double*a=malloc(8*n*n),*b=malloc(8*n*n),*c=calloc(n*n,8); unsigned s=7; for(int i=0;i<n*n;i++){s=s*1103515245+12345;a[i]=(s>>8)/16777216.0;s=s*1103515245+12345;b[i]=(s>>8)/16777216.0;}
for(int i=0;i<n;i++)for(int k=0;k<n;k++){double aik=a[i*n+k];for(int j=0;j<n;j++)c[i*n+j]+=aik*b[k*n+j];}
double t=0;for(int i=0;i<n*n;i++)t+=c[i];printf("[1024, 1024] %s\n",t>0?"true":"false");}
