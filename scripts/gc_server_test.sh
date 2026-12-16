#!/usr/bin/env bash
# Long-running server under allocation load: 3000 requests that each build
# strings and JSON must not grow the heap without bound.
set -euo pipefail
NOVA=${NOVA:-./target/release/nova}
cat > /tmp/nova_gc_server.njs <<'NJS'
let app = http.server()
app.get("/work", (req, res) => {
    let parts: string[] = []
    for i in 0..200 {
        parts.push(`value-${i}-${req.query("n")}`)
    }
    res.json({ count: len(parts), joined: parts.join(",").length })
})
app.listen(3099)
NJS
NOVA_HTTP_MAX_REQUESTS=3000 NOVA_GC_STATS=1 timeout 120 "$NOVA" run /tmp/nova_gc_server.njs 2> /tmp/nova_gc_server.err &
PID=$!
python3 - <<'PY'
import http.client, time, json
for _ in range(100):
    try:
        c = http.client.HTTPConnection("localhost", 3099, timeout=5); c.request("GET", "/work?n=0"); c.getresponse().read(); break
    except OSError:
        time.sleep(0.1)
c = http.client.HTTPConnection("localhost", 3099, timeout=5)
for i in range(1, 3000):
    try:
        c.request("GET", f"/work?n={i}")
        body = json.loads(c.getresponse().read())
    except (http.client.HTTPException, OSError):
        c = http.client.HTTPConnection("localhost", 3099, timeout=5)
        c.request("GET", f"/work?n={i}")
        body = json.loads(c.getresponse().read())
    assert body["count"] == 200, body
print("3000 requests ok")
PY
wait $PID || true
cat /tmp/nova_gc_server.err
python3 - <<'PY'
import re
s = open("/tmp/nova_gc_server.err").read()
m = re.search(r"peak (\d+) KiB\), allocated (\d+) KiB", s)
peak, alloc = int(m.group(1)), int(m.group(2))
print(f"peak heap {peak} KiB, allocated {alloc} KiB in total")
assert alloc > 3 * peak, "heap was not reclaimed during the run"
assert peak < 64 * 1024, "peak heap too large"
print("PASS bounded heap under sustained load")
PY
