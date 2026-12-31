import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { fingerprint } from '../scripts/rust-cache-key.mjs';

const read = (path) => readFileSync(new URL('../' + path, import.meta.url), 'utf8');
const current = fingerprint(read);

test('只改 Turbo 版本号或 Windows 换行符时复用缓存', () => {
  let changed = 0;
  const version = fingerprint((path) => {
    const text = read(path);
    if (!path.startsWith('src-tauri/Cargo.')) return text;
    return text.replace(/name = "ai-cove-turbo"\r?\nversion = ".+"/, () => {
      changed++;
      return 'name = "ai-cove-turbo"\nversion = "99.99.99"';
    });
  });
  assert.equal(changed, 2);
  assert.equal(version, current);
  assert.equal(fingerprint((path) => read(path).replace(/\r?\n/g, '\r\n')), current);
});

test('依赖版本、功能、工具链及构建配置的变化均触发预热', () => {
  for (const [path, change] of [
    ['src-tauri/Cargo.lock', (text) => text.replace(/version = "[^"]+"/, 'version = "9.9.9"')],
    ['src-tauri/Cargo.toml', (text) => text.replace('"rt-multi-thread"', '"rt"')],
    ['package-lock.json', (text) => {
      const lock = JSON.parse(text);
      lock.packages['node_modules/@tauri-apps/cli'].version = '99.0.0';
      return JSON.stringify(lock);
    }],
    ['rust-toolchain.toml', (text) => text.replace('stable', 'beta')],
    ['.github/actions/rust-dependencies/action.yml', (text) => text + '\n# new build'],
  ]) {
    assert.notEqual(fingerprint((file) => file === path ? change(read(file)) : read(file)), current, path);
  }
});

test('仅 main 预热任务可写入缓存，签名任务复用相同的读取逻辑', () => {
  const release = read('.github/workflows/desktop-release.yml');
  const warm = read('.github/workflows/rust-cache.yml');
  const action = read('.github/actions/rust-dependencies/action.yml');
  for (const workflow of [release, warm]) {
    assert.match(workflow, /uses: \.\/\.github\/actions\/rust-dependencies/);
  }
  assert.doesNotMatch(release, /warm: 'true'/);
  assert.match(warm, /branches: \[main\]/);
  assert.match(warm, /workflow_dispatch:/);
  assert.match(warm, /needs.changes.outputs.warm == 'true'/);
  assert.doesNotMatch(warm + action, /macos-\d+|RUNNER_OS" = macOS/);
  assert.match(warm, /runs-on: windows-latest/);
  assert.match(action, /cargo build --locked --release/);
  assert.match(action, /cargo clean --locked --release -p ai-cove-turbo/);
  assert.equal(fingerprint((path) => {
    assert.notEqual(path, 'src-tauri/tauri.conf.json', 'Mac 最低系统版本与 Windows 依赖无关');
    return read(path);
  }), current);
  assert.match(warm, /package-lock\.json/);
  assert.doesNotMatch(warm, /tauri\.conf\.json/);
  assert.doesNotMatch(warm + action, /secrets\.|TAURI_SIGNING|contents: write/);
  assert.match(action, /if: inputs.warm == 'true' && github.ref == 'refs\/heads\/main'.*\r?\n +uses: actions\/cache\/save/);
});
