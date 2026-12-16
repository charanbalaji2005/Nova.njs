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
profile=$(mktemp -d)
$NOVA serve --wasm "$out" --port=$port & srv=$!
trap 'kill "$srv" 2>/dev/null || true; rm -rf "$profile" "$out"' EXIT
url="http://127.0.0.1:$port/test.html"
curl -fsS --retry 5 --retry-connrefused --retry-delay 1 "$url" -o /dev/null || exit 1
dom=$(timeout 60 "$CHROME" --headless --no-sandbox --disable-gpu --no-first-run \
  --user-data-dir="$profile" --virtual-time-budget=10000 --dump-dom "$url") || exit 1
want='RESULT [5,75025,"Hello, Zoë 🌍! (from NovaJS/wasm)",3]'
if echo "$dom" | grep -qF "$want" && echo "$dom" | grep -q "fib(20) = 6765"; then
  echo "PASS: browser wasm test ($("$CHROME" --version 2>/dev/null))"
else
  echo "FAIL: browser wasm test"; printf '%.3000s\n' "$dom"; exit 1
fi
