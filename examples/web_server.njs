// test: skip (serves forever; see docs/TESTING.md for the scripted curl check)
// A small REST API. Run with `nova run examples/web_server.njs`, then
//   curl localhost:3000/  and  curl localhost:3000/users/2
import "http"

struct User { id: int, name: string, active: bool }

let users = [User { id: 1, name: "Ada", active: true }, User { id: 2, name: "Linus", active: false }]
let app = http.server()

// log every request; returning false would stop the request here
app.use((req, res) => {
    print(req.method, req.path)
    return true
})

app.get("/", (req, res) => {
    res.json({ message: "Hello NovaJS", status: 200 })
})

app.get("/users", (req, res) => {
    res.json(users)
})

app.get("/users/:id", (req, res) => {
    let id, err = req.param("id").toInt()
    if err != nil {
        res.status(400)
        res.json({ error: "id must be a number" })
        return
    }
    for u in users {
        if u.id == id {
            res.json(u)
            return
        }
    }
    res.status(404)
    res.json({ error: `no user ${id}` })
})

print("listening on http://localhost:3000")
app.listen(3000)
