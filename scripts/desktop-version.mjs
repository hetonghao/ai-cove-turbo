import { readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const root = new URL("../", import.meta.url);
const readFile = (path) => readFileSync(new URL(path, root), "utf8");
const stable = /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$/u;

// 先在内存中核对全部字段。保留原文件的空白、换行和其他相同版本的依赖。
export function desktopVersion(read = readFile, target, tag) {
  const version = JSON.parse(read("package.json")).version;
  const next = target ?? version;
  if (!stable.test(version) || !stable.test(next)) throw new Error("版本号应为 X.Y.Z");
  if (tag !== undefined && tag !== "turbo-v" + version) throw new Error("标签和应用版本不一致");
  const files = {};
  for (const file of ["package.json", "package-lock.json", "src-tauri/tauri.conf.json"]) {
    const text = read(file);
    const json = JSON.parse(text);
    const locked = file === "package-lock.json";
    if (json.version !== version || (locked && json.packages?.[""]?.version !== version)) {
      throw new Error(file + " 应用版本不一致");
    }
    json.version = next;
    if (locked) json.packages[""].version = next;
    const updated = text.replace(/^(  "version": ")[^"]+"/gmu, () => '  "version": "' + next + '"');
    files[file] = locked ? updated.replace(/("packages": \{\s*"": \{[^{}]*?"version": ")[^"]+"/u,
      (_, prefix) => prefix + next + '"') : updated;
    if (JSON.stringify(JSON.parse(files[file])) !== JSON.stringify(json)) {
      throw new Error(file + " 版本字段结构异常");
    }
  }
  for (const [file, pattern] of [
    ["src-tauri/Cargo.toml", /^(\[package\]\r?\nname = "ai-cove-turbo"\r?\nversion = ")([^"\r\n]+)(")$/gmu],
    ["src-tauri/Cargo.lock", /^(\[\[package\]\]\r?\nname = "ai-cove-turbo"\r?\nversion = ")([^"\r\n]+)(")$/gmu],
    ["src/index.html", /(<span class="c-version">v)([^<]+)(<\/span>)/gu],
  ]) {
    const text = read(file);
    const matches = [...text.matchAll(pattern)];
    if (matches.length !== 1 || matches[0][2] !== version) throw new Error(file + " 版本缺失、重复或不一致");
    if (file.endsWith(".lock") && /^checksum = (?!"[a-f0-9]{64}"$)/mu.test(text)) {
      throw new Error(file + " 依赖校验值格式异常");
    }
    files[file] = text.replace(pattern, (_, before, _old, after) => before + next + after);
  }
  return { version, files };
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [, , flag, target] = process.argv;
  if (flag !== undefined && (flag !== "--write" || !target || process.argv.length !== 4)) {
    throw new Error("用法 node scripts/desktop-version.mjs [--write X.Y.Z]");
  }
  const tag = process.env.GITHUB_REF_TYPE === "tag" ? process.env.GITHUB_REF_NAME : undefined;
  const { version, files } = desktopVersion(readFile, target, tag);
  if (target) {
    for (const [file, text] of Object.entries(files)) writeFileSync(new URL(file, root), text);
  }
  console.log(target ?? version);
}
