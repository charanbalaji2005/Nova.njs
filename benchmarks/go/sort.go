package main
import ("fmt"; "sort")
func main(){ n:=2000000; a:=make([]int64,n); x:=int64(12345); for i:=0;i<n;i++ { x=(x*1103515245+12345)%2147483648; a[i]=x }; sort.Slice(a, func(i,j int) bool { return a[i]<a[j] }); fmt.Println(a[0]+a[n/2]+a[n-1]) }
