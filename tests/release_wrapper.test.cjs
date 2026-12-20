const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const vm = require('node:vm');

const wrapper = path.resolve(__dirname, '../npm/bin/stst.js');
const source = fs.readFileSync(wrapper, 'utf8');

function run(platform, arch, result) {
  let call;
  let message = '';
  const exit = {};
  const process = {
    platform, arch, argv: ['node', wrapper, 'lint', 'file.ts'], pid: 1,
    exit(code) { exit.code = code; throw exit; },
    kill(pid, signal) { exit.signal = signal; },
  };
  const context = {
    process,
    console: { error(text) { message += text; } },
    __dirname: path.dirname(wrapper),
    require(name) {
      if (name === 'node:child_process') {
        return { spawnSync(...args) { call = args; return result; } };
      }
      return require(name);
    },
  };
  try { vm.runInNewContext(source, context); } catch (error) { if (error !== exit) throw error; }
  return { call, exit, message };
}

test('selects the executable and forwards arguments and exit status', () => {
  for (const [platform, arch, target, executable] of [
    ['win32', 'x64', 'x86_64-pc-windows-msvc', 'stst.exe'],
    ['darwin', 'x64', 'x86_64-apple-darwin', 'stst'],
    ['darwin', 'arm64', 'aarch64-apple-darwin', 'stst'],
    ['linux', 'x64', 'x86_64-unknown-linux-gnu', 'stst'],
    ['linux', 'arm64', 'aarch64-unknown-linux-gnu', 'stst'],
  ]) {
    const actual = run(platform, arch, { status: 7 });
    assert.equal(actual.call[0], path.join(path.dirname(wrapper), '..', 'platforms', target, executable));
    assert.deepEqual(Array.from(actual.call[1]), ['lint', 'file.ts']);
    assert.equal(actual.call[2].stdio, 'inherit');
    assert.equal(actual.exit.code, 7);
  }
});

test('reports unsupported platforms and missing binaries', () => {
  const unsupported = run('linux', 's390x');
  assert.equal(unsupported.exit.code, 1);
  assert.match(unsupported.message, /does not support linux-s390x/);
  assert.equal(unsupported.call, undefined);
  const missing = run('linux', 'x64', { error: new Error('missing binary') });
  assert.equal(missing.exit.code, 1);
  assert.match(missing.message, /missing binary/);
});
