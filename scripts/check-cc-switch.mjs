import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';

const local = new URL('../third_party/cc-switch/', import.meta.url);
export const source = JSON.parse(await readFile(new URL('sources.json', local), 'utf8'));
export function verify(path, data) {
  if (createHash('sha256').update(data).digest('hex') !== source.files[path]) {
    throw new Error('cc-switch 原始文件校验失败 ' + path);
  }
  return true;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (!/^[a-f0-9]{40}$/.test(source.commit)) throw new Error('缺少固定提交');
  verify('LICENSE', await readFile(new URL('LICENSE', local)));
  if (process.argv.includes('--verify-upstream')) {
    for (const path of Object.keys(source.files)) {
      const url = `https://raw.githubusercontent.com/farion1231/cc-switch/${source.commit}/${path}`;
      const response = await fetch(url, { redirect: 'error' });
      if (!response.ok) throw new Error(`${response.status} ${path}`);
      verify(path, Buffer.from(await response.arrayBuffer()));
      console.log('通过', path);
    }
  }
}
