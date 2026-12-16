const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const crypto = require('node:crypto');
const hashes = {
  'novajs-sdk-0.2.0.tgz': 'df31494d224ec635390042c6c459344166afd5ba3eaf60c6c7b94888d6c0bb76',
  'NovaJS-0.2.0-linux-x64.tar.gz': '4d0e63cae6905d08d93fe2e58f3d41ff59523f81d8c933887330ce9b78f4f4bb',
  'NovaJS-0.2.0-macos-universal.pkg': '01382e2dba6964e61b96cc2b599df1e6ef40ed876413073316a715b215a25a99'
};
if (process.platform !== 'darwin') throw Error('Use the npm SDK workflow on macOS to extract the universal PKG');
const cwd = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'nova-pack-'));
const run = (cmd, ...args) => execFileSync(cmd, args, { cwd, stdio: 'inherit' });
try {
  for (const [name, hash] of Object.entries(hashes)) {
    run('curl', '-fsSL', '--retry', '3', '-o', name, 'https://github.com/charanbalaji2005/Nova.njs/releases/download/v0.2.0/' + name);
    if (crypto.createHash('sha256').update(fs.readFileSync(path.join(cwd, name))).digest('hex') !== hash) throw Error(name);
  }
  run('tar', '-xzf', 'novajs-sdk-0.2.0.tgz');
  run('tar', '-xzf', 'NovaJS-0.2.0-linux-x64.tar.gz');
  run('pkgutil', '--expand-full', 'NovaJS-0.2.0-macos-universal.pkg', 'mac');
  for (const [src, dest] of Object.entries({
    'package/bin/nova.exe': 'win32/nova.exe',
    'mac/Payload/bin/nova': 'darwin/nova',
    'bin/nova': 'linux/nova',
    'lib/nova/libnova_runtime.a': 'linux/libnova_runtime.a'
  })) {
    const out = path.join('bin', dest);
    fs.mkdirSync(path.dirname(out), { recursive: true });
    fs.copyFileSync(path.join(cwd, src), out);
    fs.chmodSync(out, dest.endsWith('.a') ? 0o644 : 0o755);
  }
  fs.copyFileSync('../LICENSE', 'LICENSE');
} finally { fs.rmSync(cwd, { recursive: true, force: true }); }
