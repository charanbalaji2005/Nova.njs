const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const assert = require('node:assert/strict');
const { execFileSync } = require('node:child_process');
const cwd = fs.mkdtempSync(path.join(os.tmpdir(), 'nova sdk '));
const npm = (...args) => execFileSync(process.execPath, [process.env.npm_execpath, ...args],
  { cwd: args[0] === 'pack' ? __dirname : cwd, encoding: 'utf8' });

async function test() {
  const archive = process.argv[2] || npm('pack', '--silent').trim().split(/\r?\n/).pop();
  const prefix = path.join(cwd, 'global');
  npm('install', '-g', '--prefix', prefix, '--offline', '--no-audit', '--no-fund', path.resolve(archive));
  const launch = (global, ...args) => {
    const bin = global ? 'global' : 'node_modules/.bin';
    return process.platform === 'win32'
      ? execFileSync('cmd.exe', ['/d', '/c', path.join(bin, 'nova.cmd'), ...args], { cwd, encoding: 'utf8' })
      : execFileSync(path.join(cwd, bin, global ? 'bin' : '', 'nova'), args, { cwd, encoding: 'utf8' });
  };
  const version = launch(true, '--version');
  assert.ok(version.startsWith('nova ' + '0.2.0' + ' '));
  fs.writeFileSync(path.join(cwd, 'package.json'), '{}');
  npm('install', '--offline', '--no-audit', '--no-fund', path.resolve(archive));
  const cli = (...args) => launch(false, ...args);
  cli('new', 'demo');
  const file = 'demo/src/main.njs';
  assert.match(cli('run', file), /Hello from NovaJS!/);
  const sdk = require(path.join(cwd, 'node_modules/@novanjs/sdk'));
  assert.match(launch(true, 'run', file), /Hello from NovaJS!/);
  await sdk.check(file, { cwd });
  assert.match((await sdk.run(file, { cwd })).stdout, /Hello from NovaJS!/);
  const build = await sdk.compile(file, { cwd });
  assert.match(execFileSync(process.execPath, [build.js], { encoding: 'utf8' }), /Hello from NovaJS!/);
  assert.ok((await sdk.compile(file, { cwd, target: 'web' })).html);
  await assert.rejects(sdk.compile(file, { cwd, outDir: '.' }), /dedicated/);
  fs.writeFileSync(path.join(cwd, 'bad.njs'), 'let =');
  await assert.rejects(sdk.check('bad.njs', { cwd }), e => Boolean(e.stderr));
  console.log('Global and local installation, CLI and SDK checks passed');
}
test().finally(() => fs.rmSync(cwd, { recursive: true, force: true }));
