const fs = require('node:fs');
const { execFileSync } = require('node:child_process');
if (process.platform !== 'win32' || process.arch !== 'x64') throw Error('Build on Windows x64');
const flags = [
  '--remap-path-prefix=' + require('node:os').homedir() + '=/user',
  '--remap-path-prefix=' + require('node:path').resolve('..') + '=/novajs',
];
execFileSync('cargo', ['build', '--release', '--locked', '-p', 'nova-cli', '--target-dir', 'target'], {
  cwd: '..', stdio: 'inherit',
  env: { ...process.env, CARGO_ENCODED_RUSTFLAGS: flags.join('\x1f'), CARGO_PROFILE_RELEASE_STRIP: 'symbols' }
});
fs.mkdirSync('bin', { recursive: true });
fs.copyFileSync('../target/release/nova.exe', 'bin/nova.exe');
fs.copyFileSync('../LICENSE', 'LICENSE');
