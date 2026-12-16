// `using` closes the file when the block exits: normally, by return, by break
let path = "/tmp/nova_using_test.txt"
fs.write(path, "hello")
using f = fs.open(path) {
    print(f.read())
}
func firstLine(p: string): string {
    using f = fs.open(p) {
        return f.read()
    }
    return ""
}
print(firstLine(path))
for i in 0..3 {
    using f = fs.open(path) {
        if i == 1 {
            break
        }
        print("iteration", i)
    }
}
let g = fs.open(path)
g.close()
print(g.write("x") != nil)
let missing = fs.open("/nonexistent/dir/file")
print(missing.error() != nil)
