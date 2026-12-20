#!/usr/bin/env node
'use strict';

const { spawnSync } = require('node:child_process');
const path = require('node:path');

const targets = {
  'win32-x64': 'x86_64-pc-windows-msvc',
  'darwin-x64': 'x86_64-apple-darwin',
  'darwin-arm64': 'aarch64-apple-darwin',
  'linux-x64': 'x86_64-unknown-linux-gnu',
  'linux-arm64': 'aarch64-unknown-linux-gnu',
};
const target = targets[`${process.platform}-${process.arch}`];
if (!target) {
  console.error(`STST does not support ${process.platform}-${process.arch}. See https://github.com/kattapik/Stop-This-Slop-Tho#installation`);
  process.exit(1);
}
const executable = process.platform === 'win32' ? 'stst.exe' : 'stst';
const result = spawnSync(path.join(__dirname, '..', 'platforms', target, executable), process.argv.slice(2), { stdio: 'inherit' });
if (result.error) {
  console.error(`Could not start STST: ${result.error.message}`);
  process.exit(1);
}
if (result.signal) {
  process.kill(process.pid, result.signal);
} else {
  process.exit(result.status ?? 1);
}
