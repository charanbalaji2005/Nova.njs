#!/usr/bin/env bash
# Tests NovaJS's side of the external accelerator adapter contract (the GPUX
# integration point) with a reference adapter that runs on the CPU.
# The reference adapter is NOT GPUX; this does not test GPUX.
set -u
NOVA=${NOVA:-$(pwd)/target/release/nova}
T=$(mktemp -d); LIB=$T/libref_adapter.so
cc -O2 -shared -fPIC tests/accel_adapter/reference_adapter.c -o $LIB -lm || { echo "FAIL: cannot build reference adapter"; exit 1; }
pass=0; failn=0
check(){ if eval "$2"; then pass=$((pass+1)); echo "  ok   $1"; else failn=$((failn+1)); echo "  FAIL $1"; fi; }
cd tests/accel_adapter
check "contract program output" "[ \"\$(NOVA_GPUX_LIB=$LIB $NOVA run contract.njs 2>&1)\" == \"\$(cat contract.out)\" ]"
check "explain-plan names the adapter backend" "NOVA_GPUX_LIB=$LIB $NOVA run contract.njs --explain-plan 2>&1 | grep -q 'operands live on gpux'"
out=$(NOVA_GPUX_LIB=$LIB REF_ADAPTER_REPORT=1 $NOVA run gc_release.njs 2>&1)
check "GC releases all device buffers" "echo \"\$out\" | grep -q '^600000$' && [ \$(echo \"\$out\" | grep -oP '\\d+(?= live buffers)') -eq 0 ]"
check "explicit device op failure aborts with the adapter's message" "out=\$(NOVA_GPUX_LIB=$LIB REF_ADAPTER_FAIL=matmul $NOVA run contract.njs 2>&1); [ \$? -eq 2 ] && echo \"\$out\" | grep -q 'injected failure in matmul'"
printf 'let a = tensor.ones(300000)\nprintln(accelerate { (a + a).sum() })\n' > $T/auto.njs
check "auto mode survives a failing adapter (falls back to cpu)" "[ \"\$(NOVA_GPUX_LIB=$LIB REF_ADAPTER_FAIL=binop $NOVA run $T/auto.njs 2>/dev/null)\" == '600000' ]"
check "ABI version mismatch is rejected" "NOVA_GPUX_LIB=$LIB REF_ADAPTER_ABI=2 $NOVA run contract.njs 2>&1 | grep -q 'ABI version 2 is not supported'"
check "missing adapter reported (no simulated success)" "NOVA_GPUX_LIB=/nonexistent/libgpux_nova.so $NOVA run contract.njs 2>&1 | grep -q 'GPUX adapter not found'"
check "without NOVA_GPUX_LIB gpux is unavailable" "printf 'println(device.available(\"gpux\"))\n' > $T/a.njs && [ \"\$($NOVA run $T/a.njs)\" == false ]"
echo "adapter contract: $pass passed, $failn failed (reference CPU adapter; GPUX itself not tested)"
[ $failn -eq 0 ]
