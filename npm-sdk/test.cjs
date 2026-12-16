const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const cwd = fs.mkdtempSync(path.join(os.tmpdir(), 'nova sdk '));
const npm = (...args) => execFileSync(process.execPath, [process.env.npm_execpath, ...args],
  { cwd: args[0] === 'pack' ? __dirname : cwd, encoding: 'utf8' });

async function test() {
  const archive = npm('pack', '--silent').trim().split(/\r?\n/).pop();
  fs.writeFileSync(path.join(cwd, 'package.json'), '{}');
  npm('install', '--offline', '--no-audit', '--no-fund', path.resolve(archive));
  const cli = (...args) => execFileSync('cmd.exe', ['/d', '/c', 'node_modules\\.bin\\nova.cmd', ...args], { cwd, encoding: 'utf8' });
  cli('new', 'demo');
  const file = 'demo/src/main.njs';
  assert.match(cli('run', file), /Hello from NovaJS!/);
  const sdk = require(path.join(cwd, 'node_modules/@novajs/sdk'));
  await sdk.check(file, { cwd });
  assert.match((await sdk.run(file, { cwd })).stdout, /Hello from NovaJS!/);
  const build = await sdk.compile(file, { cwd });
  assert.match(execFileSync(process.execPath, [build.js], { encoding: 'utf8' }), /Hello from NovaJS!/);
  assert.ok((await sdk.compile(file, { cwd, target: 'web' })).html);
  await assert.rejects(sdk.compile(file, { cwd, outDir: '.' }), /dedicated/);
  fs.writeFileSync(path.join(cwd, 'bad.njs'), 'let =');
  await assert.rejects(sdk.check('bad.njs', { cwd }), e => Boolean(e.stderr));
  console.log('Offline installation, CLI and SDK checks passed');
}
test().finally(() => fs.rmSync(cwd, { recursive: true, force: true }));
