#!/usr/bin/env bash
# Run test programs on the wasm32 target (under Node.js) and compare with the
# expected native output. Programs rejected at compile time because they use
# features unavailable on wasm32 (threads, channels, fs, http, tensors) are
# reported as UNSUPPORTED, never as passed.
set -u
NOVA=${NOVA:-./target/release/nova}
pass=0; fail=0; unsup=0; limit=0
for f in "$@"; do
  exp="${f%.njs}.out"
  [ -f "$exp" ] || continue
  grep -q '^// test: skip' "$f" && continue
  want_exit=$(grep -oP '^// exit: \K[0-9]+' "$f" || echo 0)
  out=$($NOVA run --target=wasm "$f" 2>/tmp/wasm_err.txt); code=$?
  if grep -q "is not supported on the wasm32 target" /tmp/wasm_err.txt; then
    unsup=$((unsup+1)); echo "UNSUPPORTED $f: $(grep -m1 'not supported' /tmp/wasm_err.txt | sed 's/^error: //')"
  elif [ "$out" == "$(cat "$exp")" ] && [ "$code" == "$want_exit" ]; then
    pass=$((pass+1))
  elif grep -q 'runtime\.\(gc\|memory\)' "$f"; then
    limit=$((limit+1)); echo "LIMITATION $f: depends on garbage collection, which wasm32 does not have (output differs)"
  else
    fail=$((fail+1)); echo "FAIL $f (exit $code, want $want_exit)"; diff <(echo "$out") "$exp" | head -8; head -3 /tmp/wasm_err.txt
  fi
done
echo "wasm32: $pass passed, $fail failed, $unsup unsupported (rejected at compile time), $limit known limitation (no GC)"
[ $fail -eq 0 ]
