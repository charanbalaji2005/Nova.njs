#!/usr/bin/env bash
# End-to-end test of NovaPM against a local registry (`nova registry serve`).
# Covers publish/auth/ownership, semver resolution, lock files, path and git
# dependencies, tamper detection, scripts not being executed, audit, update,
# --locked, vendor, search and archive safety checks.
set -u
NOVA=${NOVA:-$(pwd)/target/release/nova}
T=$(mktemp -d); export NOVA_HOME=$T/home; port=$((30000 + RANDOM % 20000)); REG=http://127.0.0.1:$port
pass=0; failn=0
ok()   { pass=$((pass+1)); echo "  ok   $1"; }
bad()  { failn=$((failn+1)); echo "  FAIL $1"; }
check(){ if eval "$2"; then ok "$1"; else bad "$1"; fi; }
$NOVA registry serve --dir $T/reg --port $port >$T/reg.log 2>&1 & SRV=$!
trap 'kill $SRV 2>/dev/null' EXIT
sleep 0.5
ALICE=$($NOVA registry add-user alice --dir $T/reg 2>/dev/null)
BOB=$($NOVA registry add-user bob --dir $T/reg 2>/dev/null)

mkpkg() { # name version body [deps...]
  local d=$T/src/$1-$2; mkdir -p $d/src
  printf '[package]\nname = "%s"\nversion = "%s"\nentry = "src/lib.njs"\ndescription = "%s package"\n\n[dependencies]\n' $1 $2 $1 > $d/nova.toml
  shift 2; local body=$1; shift
  for dep in "$@"; do echo "$dep" >> $d/nova.toml; done
  printf '%s\n' "$body" > $d/src/lib.njs; echo $d
}
echo "== publish"
check "login" "$NOVA login --registry $REG --token $ALICE >/dev/null"
d=$(mkpkg strutil 1.0.0 'func shout(s: string): string { return s.toUpperCase() + "!" }')
check "publish strutil 1.0.0" "(cd $d && $NOVA publish >/dev/null)"
d=$(mkpkg strutil 1.1.0 'func shout(s: string): string { return s.toUpperCase() + "!!" }')
check "publish strutil 1.1.0" "(cd $d && $NOVA publish >/dev/null)"
check "duplicate version rejected (409)" "(cd $d && $NOVA publish 2>&1 | grep -q 'HTTP 409')"
d=$(mkpkg strutil 2.0.0 'func shout(s: string): string { return "v2" }')
check "publish strutil 2.0.0" "(cd $d && $NOVA publish >/dev/null)"
d=$(mkpkg textkit 0.1.0 'import "strutil"
func banner(s: string): string { return "[" + shout(s) + "]" }' 'strutil = "^1.0"')
check "publish textkit (depends on strutil ^1.0)" "(cd $d && $NOVA publish >/dev/null)"
check "other user cannot publish (403)" "(cd $d && sed -i 's/0.1.0/0.1.1/' nova.toml && NOVA_REGISTRY_TOKEN=$BOB $NOVA publish 2>&1 | grep -q 'HTTP 403')"
check "bad token rejected (401)" "(cd $d && NOVA_REGISTRY_TOKEN=nope $NOVA publish 2>&1 | grep -q 'HTTP 401')"
check "search" "$NOVA search --registry $REG str | grep -q 'strutil .*2.0.0'"

echo "== install"
cd $T && $NOVA new app >/dev/null && cd app
cat > src/main.njs <<'NJS'
import "textkit"
println(banner("hello"))
NJS
check "add textkit (resolves transitive strutil)" "$NOVA add textkit >/dev/null"
check "nova.toml got textkit = \"^0.1.0\"" "grep -q 'textkit = \"^0.1.0\"' nova.toml"
check "lock picks strutil 1.1.0 (highest ^1.0, not 2.0.0)" "grep -A1 'name = \"strutil\"' nova.lock | grep -q '1.1.0'"
check "lock has sha256 checksums" "[ \$(grep -c 'checksum = \"sha256:[0-9a-f]\{64\}\"' nova.lock) -eq 2 ]"
check "program uses the package" "[ \"\$($NOVA run 2>&1)\" == '[HELLO!!]' ]"
check "tree" "$NOVA tree | grep -q 'strutil 1.1.0'"
check "install is idempotent" "$NOVA install | grep -q '0 packages (2 up to date)'"

echo "== update / locked"
d=$(mkpkg strutil 1.2.0 'func shout(s: string): string { return s.toUpperCase() + "!!!" }')
(cd $d && $NOVA publish >/dev/null)
check "install keeps locked 1.1.0" "$NOVA install >/dev/null && grep -A1 'name = \"strutil\"' nova.lock | grep -q '1.1.0'"
check "update strutil -> 1.2.0" "$NOVA update strutil | grep -q 'updating strutil 1.1.0 -> 1.2.0'"
check "program sees new version" "[ \"\$($NOVA run 2>&1)\" == '[HELLO!!!]' ]"
cp nova.toml nova.toml.bak; echo 'strutil = "=1.0.0"' >> nova.toml
check "conflict detected (textkit wants ^1.0 ok, =1.0.0 forces 1.0.0)" "$NOVA lock --locked 2>&1 | grep -q 'out of date and --locked'"
cp nova.toml.bak nova.toml
check "add with explicit req" "$NOVA add strutil@'>=1.0, <1.2' >/dev/null && grep -A1 'name = \"strutil\"' nova.lock | grep -q '1.1.0'"
check "unsatisfiable requirement fails, nova.toml unchanged" "! $NOVA add strutil@'^9' >/dev/null 2>&1 && grep -q \"strutil = \\\">=1.0, <1.2\\\"\" nova.toml"
check "remove strutil (still needed by textkit)" "$NOVA remove strutil >/dev/null && [ -d nova_modules/strutil ]"

echo "== integrity"
cache=$NOVA_HOME/cache/strutil-1.2.0.tar.gz
regarc=$T/reg/archives/strutil/1.2.0.tar.gz
$NOVA update >/dev/null 2>&1
rm -rf nova_modules
cp $regarc $T/good.tar.gz; printf 'garbage' >> $regarc; cp $regarc $cache
check "tampered archive refused (checksum mismatch)" "$NOVA install 2>&1 | grep -q 'checksum mismatch'"
check "no partial install left behind" "[ ! -e nova_modules/strutil ]"
cp $T/good.tar.gz $regarc; rm -f $cache
check "recovers once the registry serves the right archive" "$NOVA install | grep -q 'installed 2'"

echo "== malicious archives"
mal=$T/mal; mkdir -p $mal && cd $mal
python3 - <<'PY'
import tarfile, io
def mk(name, entries):
    with tarfile.open(name, "w:gz") as t:
        for n, kind, data in entries:
            i = tarfile.TarInfo(n)
            if kind == "sym": i.type = tarfile.SYMTYPE; i.linkname = "/etc/passwd"
            else: i.size = len(data)
            t.addfile(i, io.BytesIO(data) if kind != "sym" else None)
toml = b'[package]\nname = "evil"\nversion = "1.0.0"\nentry = "src/lib.njs"\n'
mk("trav.tar.gz", [("nova.toml","f",toml),("src/lib.njs","f",b"let a = 1\n"),("../../escape.txt","f",b"x")])
mk("sym.tar.gz", [("nova.toml","f",toml),("src/lib.njs","f",b"let a = 1\n"),("link","sym",b"")])
PY
check "registry rejects path traversal" "curl -s -X PUT -H 'Authorization: Bearer $ALICE' --data-binary @trav.tar.gz $REG/api/v1/packages/new | grep -q 'unsafe path'"
check "registry rejects symlinks" "curl -s -X PUT -H 'Authorization: Bearer $ALICE' --data-binary @sym.tar.gz $REG/api/v1/packages/new | grep -q 'only files and directories'"
check "nothing escaped" "[ ! -e $T/escape.txt ] && [ ! -e /tmp/escape.txt ]"

echo "== scripts are never run"
d=$(mkpkg hooky 1.0.0 'let hooky_loaded = true')
printf '\n[scripts]\npostinstall = "touch %s/PWNED"\n' $T >> $d/nova.toml
(cd $d && $NOVA publish >/dev/null)
cd $T/app
check "install warns about scripts" "$NOVA add hooky 2>&1 | grep -q 'does not run package scripts'"
check "script was not executed" "[ ! -e $T/PWNED ]"

echo "== path and git dependencies"
lp=$(mkpkg localmath 0.3.0 'func twice(x: int): int { return x * 2 }')
check "add --path" "$NOVA add localmath --path $lp >/dev/null && grep -q 'source = \"path+' nova.lock"
gp=$(mkpkg gitlib 1.0.0 'func gitval(): int { return 41 }')
(cd $gp && git init -q && git -c user.email=t@t -c user.name=t add -A && git -c user.email=t@t -c user.name=t commit -qm v1 && git tag v1.0.0 \
  && sed -i 's/41/42/; ' src/lib.njs && sed -i 's/1.0.0/1.1.0/' nova.toml && git -c user.email=t@t -c user.name=t commit -qam v2 && git tag v1.1.0)
check "add --git --tag v1.0.0" "$NOVA add gitlib --git $gp --tag v1.0.0 >/dev/null && grep -q 'source = \"git+.*#[0-9a-f]\{40\}\"' nova.lock"
cat > src/main.njs <<'NJS'
import "textkit"
import "localmath"
import "gitlib"
println(banner("hi"), twice(21), gitval())
NJS
check "program uses registry+path+git packages" "[ \"\$($NOVA run 2>&1)\" == '[HI!!!] 42 41' ]"
echo '// changed' >> nova_modules/gitlib/src/lib.njs
check "a failed add leaves nova.lock unchanged" "cp nova.lock l.bak; ! $NOVA add nosuchpkg >/dev/null 2>&1; cmp -s nova.lock l.bak"
check "audit detects modified git package" "$NOVA audit 2>&1 | grep -q 'MODIFIED: gitlib'"

echo "== audit"
cat > $T/reg/advisories.json <<'JSON'
[{"id": "NOVA-2026-0001", "package": "strutil", "affected": ">=1.0.0, <1.3.0", "patched": "1.3.0", "severity": "high", "summary": "shout() mishandles input (test advisory)"}]
JSON
$NOVA install >/dev/null 2>&1
check "audit reports advisory and exits 1" "out=\$($NOVA audit 2>&1); [ \$? -eq 1 ] && echo \"\$out\" | grep -q 'VULNERABLE: strutil 1.2.0 — NOVA-2026-0001'"

echo "== vendor / offline / package"
check "vendor" "$NOVA vendor | grep -q 'vendored 5 packages'"
check "builds from vendor/ without nova_modules" "mv nova_modules nm.bak && [ \"\$($NOVA run 2>&1)\" == '[HI!!!] 42 41' ]"
mv nm.bak nova_modules
check "offline install from cache" "rm -rf nova_modules && $NOVA install --offline | grep -q 'installed 5'"
check "package --list" "cd $lp && $NOVA package --list | grep -q 'src/lib.njs' && [ -f target/package/localmath-0.3.0.tar.gz ]"
check "publish refuses path deps" "cd $T/app && sed -i 's/^name = \"app\"/name = \"appx\"/' nova.toml && $NOVA publish 2>&1 | grep -q 'path, git'"
echo "NovaPM: $pass passed, $failn failed"
[ $failn -eq 0 ]
