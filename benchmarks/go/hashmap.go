package main
import "fmt"
func main(){ c:=map[int64]int64{}; for i:=int64(0);i<1000000;i++ { c[(i*7919)%100003]++ }; var hits int64; for i:=int64(0);i<1000000;i++ { if v,ok:=c[i]; ok { hits+=v } }; fmt.Println(len(c), hits) }
