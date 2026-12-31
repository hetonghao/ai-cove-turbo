import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { lstatSync, mkdirSync, readFileSync, readdirSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { setTimeout as delay } from "node:timers/promises";

const repo = "hetonghao/ai-cove-turbo";
const releaseQuery = 'query($tag: String!) { repository(owner: "hetonghao", name: "ai-cove-turbo") { release(tagName: $tag) { databaseId } } }';
const mac = ["ai-cove-turbo-macos.dmg", "ai-cove-turbo-macos-aarch64.app.tar.gz"];
const windows = "ai-cove-turbo-windows.exe";
const all = [...mac, mac[1] + ".sig", windows, windows + ".sig", "latest.json"];
const hash = (data) => createHash("sha256").update(data).digest("hex");

function check(ok, message) {
  if (!ok) throw new Error(message);
}

function gh(...args) {
  try {
    return execFileSync("gh", args, { timeout: 120_000, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  } catch {
    // 下载错误可能包含短期授权地址。
    throw new Error("访问 GitHub " + args[0] + " 失败，请核对权限或网络后续接原任务");
  }
}

function files(dir, names) {
  check(readdirSync(dir).length === names.length, "发布目录文件数异常");
  return Object.fromEntries(names.map((name) => {
    const file = join(dir, name);
    const stat = lstatSync(file);
    check(stat.isFile() && stat.size > 0, "发布文件异常 " + name);
    return [name, "sha256:" + hash(readFileSync(file))];
  }));
}

// 草稿标题绑定源码、客户端内嵌的更新公钥及两份 Mac 文件。发布时恢复正常标题。
export function draftTitle(sha, key, digests) {
  return "Turbo macOS " + sha + " " + hash([key.trim(), ...mac.map((n) => digests[n])].join("\n"));
}

export async function handoff(mode, dir, { tag, sha, key, actor }, run = gh, sleep = delay) {
  check(["stage", "fetch", "publish"].includes(mode) && dir, "未知的草稿操作");
  check(/^turbo-v\d+\.\d+\.\d+$/.test(tag) && /^[a-f0-9]{40}$/.test(sha) && key?.trim(), "缺少正式版本、提交或公钥");
  const api = (path) => JSON.parse(run("api", "repos/" + repo + "/" + path));
  const release = (...args) => run("release", ...args, "--repo", repo);
  const local = mode === "stage";
  const owner = local ? JSON.parse(run("api", "user")).login : actor;
  const expected = mode === "publish" ? all : mac;
  function lookup() {
    // 与 gh release 相同，按待发布的标签定位草稿，再读该 Release 的文件摘要。
    const result = JSON.parse(run("api", "graphql", "-f", "query=" + releaseQuery, "-f", "tag=" + tag));
    const pending = result.data.repository.release;
    if (pending === null) return;
    check(Number.isSafeInteger(pending.databaseId), "无法确认草稿编号");
    const draft = api("releases/" + pending.databaseId);
    check(draft.tag_name === tag, "Release 标签不符");
    check(owner && draft.author?.login === owner, "草稿创建者必须与标签推送者一致");
    check(!draft.prerelease && (draft.draft || mode !== "fetch"), "拒绝为已发布或预发布的版本签名");
    if (draft.draft) check(draft.name?.startsWith("Turbo macOS " + sha + " "), "草稿与发布提交不一致");
    const digests = {};
    for (const asset of draft.assets) {
      check(all.includes(asset.name) && !(asset.name in digests), "草稿含额外或重复文件");
      if (mode === "fetch" && asset.state === "starter") continue;
      check(asset.state === "uploaded" && /^sha256:[a-f0-9]{64}$/.test(asset.digest), "草稿文件未完整上传");
      if (mac.includes(asset.name)) check(asset.uploader?.login === owner, "Mac 文件上传者不符");
      digests[asset.name] = asset.digest;
    }
    return { title: draft.name, digests, published: !draft.draft };
  }
  function verifyTag() {
    const ref = api("git/ref/tags/" + tag).object;
    check(ref.type === "commit" && ref.sha === sha, "远端标签未指向本次发布提交");
  }
  verifyTag();
  if (mode === "fetch") {
    // Windows 完成时，本机可能还在测试、打包或上传。超时后仅重试失败的任务。
    for (let n = 0; n < 90; n++) {
      const current = lookup();
      if (current && mac.every((name) => current.digests[name])) {
        check(current.title === draftTitle(sha, key, current.digests), "Mac 草稿摘要或公钥不符");
        mkdirSync(dir, { recursive: true });
        release("download", tag, "--dir", dir, "--pattern", mac[0], "--pattern", mac[1]);
        const downloaded = files(dir, mac);
        check(mac.every((name) => downloaded[name] === current.digests[name]), "下载的 Mac 文件摘要不符");
        return;
      }
      await sleep(10_000);
    }
    throw new Error("等待 Mac 草稿超时，未签名");
  }

  const digests = files(dir, expected);
  const title = draftTitle(sha, key, digests);
  let current = lookup();
  if (local && !current) {
    release("create", tag, "--verify-tag", "--target", sha, "--draft", "--title", title, "--generate-notes");
    current = lookup();
  }
  if (current?.published) {
    // 写入成功但回执丢失时只读核对，绝不再修改公开版本。
    check(current.title === tag && all.every((name) => current.digests[name]) &&
      expected.every((name) => current.digests[name] === digests[name]), "已发布文件与本次产物不一致");
    return;
  }
  check(current?.title === title, "草稿来源或内容变化，拒绝覆盖");
  for (const name of expected) {
    if (current.digests[name]) check(current.digests[name] === digests[name], "同名文件摘要不一致 " + name);
  }
  if (!local) check(mac.every((name) => current.digests[name]), "缺少已核验的 Mac 原件");
  const missing = expected.filter((name) => !current.digests[name]);
  if (missing.length) release("upload", tag, ...missing.map((name) => join(dir, name)));
  const ready = lookup();
  check(ready?.title === title && expected.every((name) => ready.digests[name] === digests[name]), "草稿回读校验失败");
  if (!local) {
    verifyTag();
    release("edit", tag, "--verify-tag", "--title", tag, "--draft=false");
  }
}

if (import.meta.main ?? (process.argv[1] && import.meta.url === pathToFileURL(realpathSync(process.argv[1])).href)) {
  const { GITHUB_REF_NAME: tag, GITHUB_SHA: sha, TURBO_UPDATER_PUBLIC_KEY: key, GITHUB_ACTOR: actor } = process.env;
  await handoff(process.argv[2], process.argv[3], { tag, sha, key, actor });
  if (process.argv[2] === "stage") console.log("macos-draft " + sha);
}
