import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";

const local = new URL("../third_party/cc-switch/", import.meta.url);
const root = new URL("../", import.meta.url);
const sourceIndex = "2a22f5c4678fcbe8b4eb685f934a73450cda1f061c9042991c761b30d3556514";
export const source = JSON.parse(await readFile(new URL("sources.json", local), "utf8"));
async function localFile(path) {
  const url = new URL(path, root);
  if (!url.href.startsWith(root.href)) throw Error("路径超出 Turbo 源码范围");
  return readFile(url, "utf8");
}
export async function validateManifest(manifest) {
  const paths = Object.keys(manifest.files).sort();
  const locked = JSON.stringify(manifest.files, paths);
  if (
    manifest.license !== "MIT" ||
    manifest.commit !== "bca0bb63986be5d99b1de4229e5a1ae3f73fe8ba" ||
    createHash("sha256").update(locked).digest("hex") !== sourceIndex
  )
    throw Error("cc-switch 固定提交或摘要不匹配");
  for (const path of paths) {
    const port = manifest.ports[path];
    if (
      !port?.symbols?.length ||
      !port.changes ||
      !port.anchor ||
      !(await localFile(port.local)).includes(port.anchor)
    )
      throw Error("缺少移植来源或本地实现 " + path);
    if (["移植", "原例"].includes(port.kind) && !Object.keys(port.tests || {}).length)
      throw Error("缺少对应原测 " + path);
    if (port.testFile) {
      const tests = await localFile(port.testFile);
      for (const name of Object.values(port.tests)) {
        if (!tests.includes("fn " + name + "(")) throw Error("找不到对应回归 " + name);
      }
    }
    const additional = manifest.additionalTests?.[path];
    if (
      additional &&
      !(await localFile("src-tauri/src/routing/ported_tests.rs")).includes("fn " + additional + "(")
    )
      throw Error("缺少应用回归 " + path);
  }
}
export function verify(path, data) {
  if (createHash("sha256").update(data).digest("hex") !== source.files[path]) {
    throw new Error("cc-switch 原始文件校验失败 " + path);
  }
  return true;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  await validateManifest(source);
  verify("LICENSE", await readFile(new URL("LICENSE", local)));
  if (process.argv.includes("--verify-upstream")) {
    for (const path of Object.keys(source.files)) {
      const url = `https://raw.githubusercontent.com/farion1231/cc-switch/${source.commit}/${path}`;
      const response = await fetch(url, { redirect: "error" });
      if (!response.ok) throw new Error(`${response.status} ${path}`);
      const content = Buffer.from(await response.arrayBuffer());
      verify(path, content);
      const port = source.ports[path];
      const names = [...port.symbols, ...Object.keys(port.tests || {}), source.additionalTests[path]].filter(
        Boolean,
      );
      if (names.some((name) => !content.includes(name))) throw Error("原始符号或用例不匹配 " + path);
      console.log("通过", path);
    }
  }
}
