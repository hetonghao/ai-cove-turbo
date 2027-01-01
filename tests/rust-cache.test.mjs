import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { fingerprint, windowsKeys, missingTasks } from '../scripts/rust-cache-key.mjs';

const read = (path) => readFileSync(new URL('../' + path, import.meta.url), 'utf8');
const current = fingerprint(read);
const rustc = '4fe83d837d4fb63f0c49e9bf5c74ea07cb8ced25';
const main = 'refs/heads/main';
const cached = (key, ref = main) => ({ key, ref, size_in_bytes: 100 });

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

test('Windows 兼容缓存只放宽依赖指纹，保留系统、架构、模式和编译器边界', () => {
  const release = windowsKeys('bundle', rustc, current);
  const previous = windowsKeys('bundle', rustc, 'a'.repeat(64));
  assert.equal(release.prefix, 'turbo-Windows-X64-release-' + rustc + '-');
  assert.equal(release.key, release.prefix + current);
  assert.notEqual(previous.key, release.key);
  assert.ok(previous.key.startsWith(release.prefix));
  for (const key of [
    windowsKeys('check', rustc, current).key,
    windowsKeys('bundle', 'f'.repeat(40), current).key,
    release.key.replace('Windows', 'macOS'),
    release.key.replace('X64', 'ARM64'),
  ]) assert.ok(!key.startsWith(release.prefix));
  assert.throws(() => windowsKeys('unknown', rustc, current));
  assert.throws(() => windowsKeys('bundle', '', current));
  assert.throws(() => windowsKeys('bundle', 'unknown', current));
  assert.throws(() => windowsKeys('check', rustc, ''));
});

test('main 按现存精确缓存补缺，指纹未变也能修复淘汰、预热失败和编译器更新', () => {
  const check = cached(windowsKeys('check', rustc, current).key);
  const bundle = cached(windowsKeys('bundle', rustc, current).key);
  const plan = (...rows) => missingTasks(rustc, current, () => rows);
  assert.deepEqual(plan(check, bundle), []);
  assert.deepEqual(plan(check), ['bundle']);
  assert.deepEqual(plan(bundle), ['check']);
  assert.deepEqual(plan(), ['check', 'bundle']);
  for (const wrong of [
    cached(bundle.key, 'refs/tags/turbo-v3.0.2'),
    cached(bundle.key + '-other'),
    cached(windowsKeys('bundle', rustc, '0'.repeat(64)).key),
    cached(windowsKeys('bundle', '0'.repeat(40), current).key),
    { ...bundle, size_in_bytes: 0 },
  ]) assert.deepEqual(plan(check, wrong), ['bundle']);
});

test('缓存目录查询异常时仅对未知项交给 Windows 实际查找', () => {
  const tasks = missingTasks(rustc, current, (key) => {
    if (key.includes('-debug-')) throw new Error('offline');
    return [cached(key)];
  });
  assert.deepEqual(tasks, ['check']);
});

test('只有 main 补热写入新精确键，正式任务只读兼容缓存、不等待预热', () => {
  const release = read('.github/workflows/desktop-release.yml');
  const warm = read('.github/workflows/rust-cache.yml');
  const action = read('.github/actions/rust-dependencies/action.yml');
  for (const workflow of [release, warm]) {
    assert.match(workflow, /uses: \.\/\.github\/actions\/rust-dependencies/);
  }
  assert.doesNotMatch(release, /warm: 'true'/);
  assert.match(warm, /branches: \[main\]/);
  assert.match(warm, /workflow_dispatch:/);
  assert.match(warm, /fromJSON\(needs\.plan\.outputs\.tasks\)/);
  assert.match(warm, /needs\.plan\.outputs\.tasks != '\[\]'/);
  assert.match(warm, /actions: read/);
  assert.doesNotMatch(warm, /fetch-depth: 0|github\.event\.before|cancel-in-progress: true/);
  assert.doesNotMatch(warm + action, /macos-\d+|RUNNER_OS" = macOS/);
  assert.match(warm, /runs-on: windows-latest/);
  assert.match(action, /cargo build --locked --release/);
  assert.match(action, /cargo clean --locked --release -p ai-cove-turbo/);
  assert.equal(fingerprint((path) => {
    assert.notEqual(path, 'src-tauri/tauri.conf.json', 'Mac 最低系统版本与 Windows 依赖无关');
    return read(path);
  }), current);
  assert.doesNotMatch(warm, /paths:/);
  assert.doesNotMatch(warm, /tauri\.conf\.json/);
  assert.doesNotMatch(warm + action, /secrets\.|TAURI_SIGNING|contents: write/);
  assert.match(action, /lookup-only: true/);
  assert.match(action, /restore-keys: \$\{\{ steps\.cache\.outputs\.prefix \}\}/);
  assert.equal(action.match(/restore-keys:/g).length, 1);
  assert.match(action, /steps\.restore\.outputs\.cache-matched-key/);
  assert.match(action, /if: inputs.warm == 'true' && github.ref == 'refs\/heads\/main'.*\r?\n +uses: actions\/cache\/save[^]*key: \$\{\{ steps\.cache\.outputs\.key \}\}/);
  assert.match(release, /npm run check -- --locked\s+npm test -- --locked/);
  assert.doesNotMatch(release, /actions\/cache\/save|rust-cache\.yml/);
  for (const result of ['exact', 'compatible', 'miss']) {
    assert.ok(release.includes('name: Rust cache ' + result));
    assert.ok(release.includes("if: steps.rust.outputs.match == '" + result + "'"));
  }
});
