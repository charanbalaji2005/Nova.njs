// env: NOVA_TEST_ENV=hello
struct Item { id: int, name: string, price: float64, tags: string[], note: string? }
let it = Item { id: 1, name: "pen \"blue\"", price: 2.5, tags: ["a", "b"], note: nil }
print(json.encode(it))
print(json.encode([1, 2, 3]), json.encode("x\ny"), json.encode({ ok: true, n: 3 }))
let m: map<string, int> = { b: 2, a: 1 }
print(json.stringify(m), json.encode(0.1), json.encode(3.0))
let path = "/tmp/nova_conformance_fs.txt"
let werr = fs.write(path, "line1\nline2")
print(werr, fs.exists(path))
let data, rerr = fs.read(path)
print(data.split("\n"), rerr)
let missing, merr = fs.read("/nonexistent/file.txt")
print(missing == "", merr != nil)
print(len(os.args()) >= 1, os.env("NOVA_TEST_ENV"))
random.seed(42)
let r1 = random.int(0, 1000)
random.seed(42)
let r2 = random.int(0, 1000)
print(r1 == r2, random.float() < 1.0)
let t0 = time.now()
time.sleep(5)
print(time.now() - t0 >= 5000000)
