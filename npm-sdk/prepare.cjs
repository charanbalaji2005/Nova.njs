const fs = require('node:fs');
const { execFileSync } = require('node:child_process');
if (process.platform !== 'win32' || process.arch !== 'x64') throw Error('Build on Windows x64');
execFileSync('cargo', ['build', '--locked', '-p', 'nova-cli', '--target-dir', 'target'], { cwd: '..', stdio: 'inherit' });
fs.mkdirSync('bin', { recursive: true });
fs.copyFileSync('../target/debug/nova.exe', 'bin/nova.exe');
fs.copyFileSync('../LICENSE', 'LICENSE');
