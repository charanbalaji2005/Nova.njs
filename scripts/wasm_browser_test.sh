#!/usr/bin/env bash
# Browser test for the wasm32 target: builds examples/wasm/hello_wasm.njs with
# --target=web, serves it with `nova serve --wasm`, loads a test page in
# headless Chrome/Chromium, and checks program output and exported calls.
# If no Chrome/Chromium is installed the test is reported as SKIPPED (not passed).
set -u
NOVA=${NOVA:-$(pwd)/target/release/nova}
CHROME=$(command -v google-chrome || command -v chromium || command -v chromium-browser || true)
if [ -z "$CHROME" ]; then echo "SKIPPED: no Chrome/Chromium found (browser test not run)"; exit 0; fi
out=$(mktemp -d); port=$((20000 + RANDOM % 20000))
$NOVA build --target=web examples/wasm/hello_wasm.njs -o "$out" >/dev/null || { echo "FAIL: build"; exit 1; }
cat > "$out/test.html" <<'HTML'
<!doctype html><meta charset="utf-8"><pre id="out"></pre><pre id="result"></pre>
<script type="module">
  const out = document.getElementById("out");
  globalThis.__novaOutput = (t) => { out.textContent += t; };
  const m = await import("./hello_wasm.js");
  const r = [m.add(2, 3), m.fib(25), m.greet("Zoë 🌍"), m.wordCount("a b a c")];
  document.getElementById("result").textContent = "RESULT " + JSON.stringify(r);
</script>
HTML
$NOVA serve --wasm "$out" --port=$port >/dev/null 2>&1 & srv=$!
sleep 1
dom=$(timeout 60 "$CHROME" --headless=new --no-sandbox --disable-gpu --virtual-time-budget=5000 --dump-dom "http://localhost:$port/test.html" 2>/dev/null)
kill $srv 2>/dev/null
want='RESULT [5,75025,"Hello, Zoë 🌍! (from NovaJS/wasm)",3]'
if echo "$dom" | grep -qF "$want" && echo "$dom" | grep -q "fib(20) = 6765"; then
  echo "PASS: browser wasm test ($("$CHROME" --version 2>/dev/null))"
else
  echo "FAIL: browser wasm test"; echo "$dom" | grep -A12 '<pre id="out">'; exit 1
fi
