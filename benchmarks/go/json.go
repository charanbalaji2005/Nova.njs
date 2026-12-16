package main
import ("encoding/json"; "fmt"; "strconv")
type Rec struct { Id int `json:"id"`; Name string `json:"name"`; Score float64 `json:"score"`; Tags []string `json:"tags"` }
func main(){ rs:=make([]Rec,0); for i:=0;i<100000;i++ { rs=append(rs, Rec{i,"user"+strconv.Itoa(i),float64(i%100)*0.5,[]string{"a","b"}}) }; b,_:=json.Marshal(rs); fmt.Println(len(b)) }
