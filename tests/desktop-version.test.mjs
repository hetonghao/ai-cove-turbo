import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { desktopVersion } from "../scripts/desktop-version.mjs";
import { fingerprint } from "../scripts/rust-cache-key.mjs";

const read = (file) => readFileSync(new URL("../" + file, import.meta.url), "utf8");
const current = JSON.parse(read("package.json")).version;
const changed = (file, edit) => (path) => path === file ? edit(read(path)) : read(path);

test("发版只改 6 个文件的 7 处版本，保留同版本依赖、图标和 Windows 换行", () => {
  const source = (file) => {
    let text = read(file);
    if (file === "package-lock.json") {
      text = text.replace('"node_modules/@tauri-apps/cli": {',
        '"node_modules/example": {"version": "' + current + '"},\n    "node_modules/@tauri-apps/cli": {');
    }
    if (file === "src/index.html") text += '<svg><path d="M2.3.4 2a3b4 ' + current + '"/></svg>\n';
    return text.replace(/\r?\n/g, "\r\n");
  };
  const { files, version } = desktopVersion(source, "99.10.11");
  assert.equal(version, current);
  assert.equal(Object.keys(files).length, 6);
  const next = (file) => files[file] ?? source(file);
  assert.equal(desktopVersion(next).version, "99.10.11");
  assert.equal(fingerprint(next), fingerprint(source));
  for (const [file, text] of Object.entries(files)) {
    assert.equal(text.split("99.10.11").length - 1, file === "package-lock.json" ? 2 : 1, file);
    assert.equal(text.replaceAll("99.10.11", current), source(file), file);
  }
});

test("拦截错误标签、损坏的校验值、缺失或重复的界面版本及不同步的锁文件", () => {
  assert.equal(desktopVersion(read, undefined, "turbo-v" + current).version, current);
  assert.throws(() => desktopVersion(read, undefined, "turbo-v0.0.0"), /标签/);
  assert.throws(() => desktopVersion(read, "2.4.0;foo"), /版本号/);
  for (const [file, edit] of [
    ["src-tauri/Cargo.lock", (text) => text.replace(/checksum = "...../, 'checksum = "2.4.0')],
    ["src-tauri/Cargo.lock", (text) => text.replace('name = "ai-cove-turbo"', 'name = "other"')],
    ["src/index.html", (text) => text.replace('class="c-version"', 'class="other"')],
    ["src/index.html", (text) => text + '<span class="c-version">v' + current + '</span>'],
    ["package-lock.json", (text) => text.replace('      "version": "' + current, '      "version": "1')],
    ["src-tauri/tauri.conf.json", (text) => text.replace(current, "0.0.0")],
  ]) {
    assert.throws(() => desktopVersion(changed(file, edit), "99.10.11"), { message: new RegExp(file) });
  }
});

test("两个平台在恢复缓存和使用签名密钥前检查版本，main 预热先校验锁文件", () => {
  const release = read(".github/workflows/desktop-release.yml");
  const check = release.indexOf("node scripts/desktop-version.mjs");
  assert.ok(check > 0 && check < release.indexOf("Restore Rust dependencies"));
  assert.ok(check < release.indexOf("TAURI_SIGNING_PRIVATE_KEY"));
  assert.match(read(".github/workflows/rust-cache.yml"), /node scripts\/desktop-version\.mjs[\s\S]*node scripts\/rust-cache-key\.mjs/);
});
