package main
import "fmt"
func main(){ ch:=make(chan int64,1024); n:=int64(1000000); go func(){ for i:=int64(0);i<n;i++ { ch<-i }; close(ch) }(); var s int64; for v:=range ch { s+=v }; fmt.Println(s) }
