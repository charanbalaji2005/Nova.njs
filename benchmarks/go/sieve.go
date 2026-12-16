package main
import "fmt"
func main(){ n:=20000000; c:=make([]bool,n+1); count:=0; for i:=2;i<=n;i++ { if !c[i] { count++; for j:=i*i;j<=n;j+=i { c[j]=true } } }; fmt.Println(count) }
