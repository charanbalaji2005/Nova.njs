const path = require('node:path');
const fs = require('node:fs');
const os = require('node:os');
const { execFile } = require('node:child_process');
const { promisify } = require('node:util');
const execute = promisify(execFile);
if (process.arch !== 'x64' && !(process.platform === 'darwin' && process.arch === 'arm64')) {
  throw Error('NovaJS requires Windows x64, Linux x64 or macOS x64/arm64');
}
const compilerPath = path.join(__dirname, 'bin', process.platform, process.platform === 'win32' ? 'nova.exe' : 'nova');
exports.compilerPath = compilerPath;

function invoke(args, cwd, env = process.env) {
  return execute(compilerPath, args, { cwd, env, windowsHide: true, maxBuffer: 16 * 1024 * 1024 });
}

exports.check = (file, { cwd = process.cwd() } = {}) =>
  invoke(['check', path.resolve(cwd, file)], cwd);

exports.run = async (file, { cwd = process.cwd(), args = [] } = {}) => {
  // Concurrent programs with the same filename must not share generated glue.
  const cache = await fs.promises.mkdtemp(path.join(os.tmpdir(), 'nova-run-'));
  try {
    return await invoke(['run', path.resolve(cwd, file), '--', ...args], cwd,
      { ...process.env, NOVA_BUILD_CACHE: cache });
  } finally {
    await fs.promises.rm(cache, { recursive: true, force: true });
  }
};

exports.compile = async (file, { cwd = process.cwd(), outDir = 'dist/nova', target = 'wasm32' } = {}) => {
  if (!['wasm32', 'web'].includes(target)) throw new TypeError('Expected wasm32 or web');
  const dir = path.resolve(cwd, outDir);
  const source = path.resolve(cwd, file);
  if (dir === path.resolve(cwd) || dir === path.dirname(source)) {
    throw Error('Choose a dedicated output directory for the generated package.json');
  }
  const manifest = path.join(dir, 'package.json');
  if (fs.existsSync(manifest) && fs.readFileSync(manifest, 'utf8') !== '{ "type": "module" }\n') {
    throw Error('Refusing to overwrite ' + manifest);
  }
  const result = await invoke(['build', source, '--target=' + target, '-o', dir], cwd);
  const base = path.join(dir, path.parse(source).name);
  const files = { wasm: base + '.wasm', js: base + '.js', types: base + '.d.ts' };
  if (target === 'web') files.html = path.join(dir, 'index.html');
  await Promise.all([...Object.values(files), manifest].map(f => fs.promises.access(f)));
  return { ...result, ...files };
};
