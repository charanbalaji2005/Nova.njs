package main
import ("fmt"; "strings"; "strconv")
func main(){ p:=make([]string,0); for i:=0;i<300000;i++ { p=append(p,"item-"+strconv.Itoa(i)) }; s:=strings.Join(p,","); u:=strings.ToUpper(s); fmt.Println(len(s), strings.Contains(u,"ITEM-299999"), len(strings.Split(s,","))) }
