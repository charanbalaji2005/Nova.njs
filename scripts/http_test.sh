#!/usr/bin/env bash
# Scripted end-to-end check of the HTTP example (used by CI).
set -euo pipefail
NOVA=${NOVA:-./target/release/nova}
NOVA_HTTP_MAX_REQUESTS=4 timeout 30 "$NOVA" run examples/web_server.njs > /tmp/nova_http.log &
PID=$!
for _ in $(seq 1 50); do curl -s localhost:3000/ >/dev/null 2>&1 && break; sleep 0.2; done
check() { local got; got=$(curl -s -w ' %{http_code}' "localhost:3000$1"); [[ "$got" == "$2" ]] || { echo "FAIL $1: got '$got' expected '$2'"; kill $PID 2>/dev/null; exit 1; }; echo "PASS $1"; }
check /users/2 '{"id":2,"name":"Linus","active":false} 200'
check /users/9 '{"error":"no user 9"} 404'
check /users/x '{"error":"id must be a number"} 400'
wait $PID
grep -q "GET /users/2" /tmp/nova_http.log && echo "PASS middleware log"
