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
# A snapshot at load time can precede the async Wasm compilation.
# Drive the runner's Chrome and wait for the exported calls to finish.
npm install --prefix "$profile" --ignore-scripts --no-audit --no-fund playwright-core@1.55.1 || exit 1
NODE_PATH="$profile/node_modules" node - "$CHROME" "$url" <<'JS'
const { chromium } = require('playwright-core');
const assert = require('node:assert/strict');
(async () => {
  const browser = await chromium.launch({ executablePath: process.argv[2] });
  try {
    const page = await browser.newPage();
    page.on('pageerror', err => console.error(err));
    await page.goto(process.argv[3]);
    await page.waitForFunction(() => document.querySelector('#result').textContent.length > 0);
    assert.equal(await page.textContent('#result'), 'RESULT [5,75025,"Hello, Zoë 🌍! (from NovaJS/wasm)",3]');
    assert.ok((await page.textContent('#out')).includes('fib(20) = 6765'));
    console.log('PASS: browser wasm test', browser.version());
  } finally {
    await browser.close();
  }
})().catch(err => { console.error(err); process.exitCode = 1; });
JS
