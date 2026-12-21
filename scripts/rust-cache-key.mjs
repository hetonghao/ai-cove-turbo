import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const inputs = [
  'src-tauri/Cargo.toml',
  'src-tauri/Cargo.lock',
  'src-tauri/tauri.conf.json',
  'package-lock.json',
  'rust-toolchain.toml',
  '.github/actions/rust-dependencies/action.yml',
  'scripts/rust-cache-key.mjs',
];

export function fingerprint(read) {
  const hash = createHash('sha256');
  for (const path of inputs) {
    let text = read(path).replaceAll('\r\n', '\n');
    // 只忽略当前应用的版本，第三方依赖的版本和功能开关仍参与计算。
    if (path.startsWith('src-tauri/Cargo.')) {
      text = text.replace(/^name = "ai-cove-turbo"\nversion = "[^"\n]+"$/m, 'name = "ai-cove-turbo"');
    }
    if (path === 'src-tauri/tauri.conf.json') {
      text = JSON.stringify(JSON.parse(text).bundle?.macOS?.minimumSystemVersion);
    }
    if (path === 'package-lock.json') {
      text = JSON.parse(text).packages['node_modules/@tauri-apps/cli'].version;
    }
    hash.update(path).update('\0').update(text ?? 'default').update('\0');
  }
  return hash.digest('hex');
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const current = fingerprint((path) => readFileSync(path, 'utf8'));
  const before = process.argv[2];
  if (!before) {
    console.log(current);
  } else {
    let previous;
    try {
      previous = fingerprint((path) => execFileSync('git', ['show', before + ':' + path], {
        encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'],
      }));
    } catch {
      // 首次引入预热配置，或强推后旧提交不可见时，按新配置处理。
    }
    console.log(current !== previous);
  }
}
