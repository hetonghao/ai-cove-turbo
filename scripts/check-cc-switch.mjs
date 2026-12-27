import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";

const local = new URL("../third_party/cc-switch/", import.meta.url);
const root = new URL("../", import.meta.url);
const sourceIndex = "58cf8597f88387efb545bdbb975f8ee5443868f685497917335ceccc393eb776";
export const source = JSON.parse(await readFile(new URL("sources.json", local), "utf8"));
async function localFile(path) {
  const url = new URL(path, root);
  if (!url.href.startsWith(root.href)) throw Error("路径超出 Turbo 源码范围");
  return readFile(url, "utf8");
}
export async function validateManifest(manifest) {
  const paths = Object.keys(manifest.files).sort();
  const locked = JSON.stringify(manifest.files, paths) + JSON.stringify(manifest.assets);
  if (
    manifest.license !== "MIT" ||
    manifest.version !== "4.0.63" ||
    manifest.commit !== "8bd49eb5993e3e291353d111dc171e35b515ff4c" ||
    createHash("sha256").update(locked).digest("hex") !== sourceIndex
  )
    throw Error("cc-switch 固定提交或摘要不匹配");
  for (const [path, asset] of Object.entries(manifest.assets)) {
    if (!manifest.files[asset.source] || !path.startsWith("src/assets/agents/"))
      throw Error("图标来源缺失 " + path);
    const bytes = await readFile(new URL(path, root));
    if (createHash("sha256").update(bytes).digest("hex") !== asset.sha256)
      throw Error("图标与上游不符 " + path);
  }
  verify("tests/config/appSpecs.json", await readFile(new URL("appSpecs.json", local)));
  for (const path of paths) {
    const port = manifest.ports[path];
    if (port?.kind === "图标") {
      if (!Object.values(manifest.assets).some((asset) => asset.source === path))
        throw Error("缺少本地图标 " + path);
      continue;
    }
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
  if (process.argv.includes("--latest-stable")) {
    const url = "https://api.github.com/repos/farion1231/cc-switch/releases/latest";
    const response = await fetch(url);
    if (!response.ok) throw Error(`读取 CC Switch 发布记录失败 (${response.status})`);
    const release = await response.json();
    if (release.draft || release.prerelease || release.tag_name !== "v" + source.version) {
      throw Error(`最新稳定版为 ${release.tag_name}，请核对来源清单和移植差异`);
    }
    console.log("最新稳定版", release.tag_name, release.html_url);
  }
  if (process.argv.includes("--verify-upstream")) {
    for (const path of Object.keys(source.files)) {
      const url = `https://raw.githubusercontent.com/farion1231/cc-switch/${source.commit}/${path}`;
      const response = await fetch(url, { redirect: "error" });
      if (!response.ok) throw new Error(`${response.status} ${path}`);
      const content = Buffer.from(await response.arrayBuffer());
      verify(path, content);
      const port = source.ports[path];
      for (const asset of Object.values(source.assets).filter((entry) => entry.source === path)) {
        const data = asset.symbol
          ? content
              .toString()
              .split("  " + asset.symbol + ": `")[1]
              ?.split("`")[0]
          : content;
        if (!data || createHash("sha256").update(data).digest("hex") !== asset.sha256)
          throw Error("原始图标不匹配 " + path);
      }
      const names = [
        ...(port.symbols || []),
        ...Object.keys(port.tests || {}),
        source.additionalTests[path],
      ].filter(Boolean);
      if (names.some((name) => !content.includes(name))) throw Error("原始符号或用例不匹配 " + path);
      console.log("通过", path);
    }
  }
}
