package main
import "fmt"
func main(){ var s int64; for i:=int64(0); i<50000000; i++ { m:=i%1000; s+=m*m%7 }; fmt.Println(s) }
