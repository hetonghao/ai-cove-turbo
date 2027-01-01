import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const inputs = [
  'src-tauri/Cargo.toml',
  'src-tauri/Cargo.lock',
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
    if (path === 'package-lock.json') {
      text = JSON.parse(text).packages['node_modules/@tauri-apps/cli'].version;
    }
    hash.update(path).update('\0').update(text).update('\0');
  }
  return hash.digest('hex');
}

const profiles = new Map([['check', 'debug'], ['bundle', 'release']]);

// 保留已发布版本的键格式。只有最后一段依赖指纹可以回退。
export function windowsKeys(task, compiler, digest) {
  const profile = profiles.get(task);
  if (!profile || !/^[0-9a-f]{40}$/.test(compiler) || !/^[0-9a-f]{64}$/.test(digest)) {
    throw new Error('Windows 缓存模式、编译器或依赖指纹异常');
  }
  const prefix = `turbo-Windows-X64-${profile}-${compiler}-`;
  return { profile, prefix, key: prefix + digest };
}

function listCaches(key) {
  const path = `repos/${process.env.GITHUB_REPOSITORY}/actions/caches?ref=refs%2Fheads%2Fmain&key=${key}`;
  return JSON.parse(execFileSync('gh', ['api', path], {
    encoding: 'utf8', timeout: 15_000, stdio: ['ignore', 'pipe', 'pipe'],
  })).actions_caches;
}

export function missingTasks(compiler, digest, lookup = listCaches) {
  return [...profiles.keys()].filter((task) => {
    const { key } = windowsKeys(task, compiler, digest);
    try {
      // API 也返回前缀匹配项，只有 main 上完整的精确键可以跳过补热。
      return !lookup(key).some((item) =>
        item.ref === 'refs/heads/main' && item.key === key && item.size_in_bytes > 0);
    } catch {
      console.warn(`未能查询 ${task} 缓存，将由 Windows 直接检查`);
      return true;
    }
  });
}

if (import.meta.main ?? (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)) {
  const digest = fingerprint((path) => readFileSync(path, 'utf8'));
  const task = process.argv[2];
  if (!task) {
    console.log(digest);
  } else {
    const rustc = execFileSync('rustc', ['-Vv'], { encoding: 'utf8' });
    const compiler = rustc.match(/^commit-hash: (\w+)$/m)?.[1];
    if (task === 'plan') {
      console.log(JSON.stringify(missingTasks(compiler, digest)));
    } else {
      if (process.env.RUNNER_OS !== 'Windows' || process.env.RUNNER_ARCH !== 'X64') {
        throw new Error('仅支持 Windows X64 依赖缓存');
      }
      for (const [field, value] of Object.entries(windowsKeys(task, compiler, digest))) {
        console.log(field + '=' + value);
      }
    }
  }
}
