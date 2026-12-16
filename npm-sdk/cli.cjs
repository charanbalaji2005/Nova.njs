#!/usr/bin/env node
const { spawnSync } = require('node:child_process');
const { compilerPath } = require('./index.cjs');
const result = spawnSync(compilerPath, process.argv.slice(2), { stdio: 'inherit' });
if (result.error) console.error(result.error.message);
process.exitCode = result.status ?? 1;
