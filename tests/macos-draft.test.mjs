import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { basename, join } from "node:path";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { tmpdir } from "node:os";
import test from "node:test";
import { handoff } from "../scripts/macos-draft.mjs";

const config = { tag: "turbo-v3.1.0", sha: "1".repeat(40), actor: "maintainer", key: "official-key" };
const dmg = "ai-cove-turbo-macos.dmg";
const update = "ai-cove-turbo-macos-aarch64.app.tar.gz";
const exe = "ai-cove-turbo-windows.exe";

test("符号链接目录中的脚本必须实际运行入口", (t) => {
  const root = mkdtempSync(join(tmpdir(), "turbo-entry-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const link = join(root, "linked");
  symlinkSync(fileURLToPath(new URL("../scripts", import.meta.url)), link, "junction");
  for (const [name, args, error] of [
    ["macos-draft.mjs", ["invalid"], /未知的草稿操作/],
    ["desktop-release.mjs", ["validate", root], /invalid desktop updater manifest/],
  ]) {
    const result = spawnSync(process.execPath, [join(link, name), ...args], { encoding: "utf8" });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, error);
  }
});

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "turbo-draft-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const mac = join(root, "local");
  const output = join(root, "ci");
  mkdirSync(mac);
  for (const name of [dmg, update]) writeFileSync(join(mac, name), "local-" + name);
  const state = { uploads: [], downloads: 0, sha: config.sha, published: 0 };
  const author = { login: config.actor };
  function gh(command, action, ...args) {
    if (command === "api") {
      if (action === "user") return JSON.stringify(author);
      if (action.endsWith("/git/ref/tags/" + config.tag)) {
        return JSON.stringify({ object: { sha: state.sha, type: "commit" } });
      }
      if (action === "graphql") {
        assert.ok(args.includes("tag=" + config.tag));
        return JSON.stringify({ data: { repository: { release: state.draft ? { databaseId: 42 } : null } } });
      }
      assert.ok(action.endsWith("/releases/42"), action);
      return JSON.stringify(state.draft);
    }
    assert.equal(command, "release");
    assert.equal(args[0], config.tag);
    assert.deepEqual(args.slice(-2), ["--repo", "hetonghao/ai-cove-turbo"]);
    assert.ok(!args.includes("--clobber"));
    if (action === "create") {
      assert.ok(!state.draft && args.includes("--verify-tag") && args.includes("--draft"));
      state.draft = { author, name: args[args.indexOf("--title") + 1], draft: true, tag_name: config.tag, assets: [] };
    } else if (action === "upload") {
      for (const path of args.slice(1, -2)) {
        const name = basename(path);
        const data = readFileSync(path);
        const digest = "sha256:" + createHash("sha256").update(data).digest("hex");
        state.draft.assets.push({ name, digest, uploader: author, state: "uploaded", data });
        state.uploads.push(name);
        if (state.interrupt) throw new Error("upload interrupted");
      }
    } else if (action === "download") {
      state.downloads++;
      for (const file of state.draft.assets) {
        assert.ok(args.includes(file.name));
        writeFileSync(join(args[args.indexOf("--dir") + 1], file.name), state.corrupt ? "changed" : file.data);
      }
    } else {
      assert.equal(action, "edit");
      assert.ok(args.includes("--draft=false") && args.includes("--verify-tag"));
      assert.equal(state.draft.assets.length, 6);
      state.draft.draft = false;
      state.draft.name = args[args.indexOf("--title") + 1];
      state.published++;
    }
  }
  const call = (mode, options = {}, sleep = async () => {}) =>
    handoff(mode, mode === "stage" ? mac : output, { ...config, ...options }, gh, sleep);
  return { state, call, mac, output };
}

test("中断后只补缺失文件，汇总的两个 Mac 原件与草稿逐字节一致", async (t) => {
  const { state, call, output } = fixture(t);
  state.interrupt = true;
  await assert.rejects(call("stage"), /interrupted/);
  state.interrupt = false;
  await call("stage");
  await call("stage");
  assert.deepEqual(state.uploads, [dmg, update]);
  await call("fetch");
  for (const file of ["latest.json", exe, exe + ".sig", update + ".sig"]) writeFileSync(join(output, file), file);
  state.interrupt = true;
  await assert.rejects(call("publish"), /interrupted/);
  assert.equal(state.published, 0);
  state.interrupt = false;
  await call("publish");
  assert.equal(state.published, 1);
  assert.equal(new Set(state.uploads).size, 6);
  assert.equal(state.uploads.length, 6);
  await call("publish");
  await call("stage");
  assert.equal(state.published, 1);
  await assert.rejects(call("fetch"), /已发布/);
  writeFileSync(join(output, "latest.json"), "changed");
  await assert.rejects(call("publish"), /已发布文件/);
});

test("提交、创建人、上传人、公钥或摘要不匹配时不交给签名步骤", async (t) => {
  const { state, call, mac } = fixture(t);
  await call("stage");
  await assert.rejects(call("fetch", { sha: "2".repeat(40) }), /远端标签/);
  await assert.rejects(call("fetch", { actor: "someone" }), /创建者/);
  await assert.rejects(call("fetch", { key: "another-key" }), /公钥/);
  const asset = state.draft.assets[0];
  asset.uploader = { login: "someone" };
  await assert.rejects(call("fetch"), /上传者/);
  asset.uploader = state.draft.author;
  asset.digest = "sha256:" + "0".repeat(64);
  await assert.rejects(call("fetch"), /摘要/);
  await assert.rejects(call("stage"), /摘要/);
  writeFileSync(join(mac, dmg), "wrong");
  await assert.rejects(call("stage"), /来源或内容变化/);
  assert.equal(state.downloads, 0);
  assert.equal(state.published, 0);
});

test("等待草稿时检查超时和下载数据，绝不发布损坏的文件", async (t) => {
  const { state, call } = fixture(t);
  await assert.rejects(call("fetch"), /超时/);
  state.corrupt = true;
  await assert.rejects(call("fetch", {}, () => call("stage")), /下载的 Mac 文件摘要不符/);
  assert.equal(state.published, 0);
});
