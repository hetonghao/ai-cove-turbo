import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import test from "node:test";

const spec = new URL("../docs/specs/turbo-agent-routing.md", import.meta.url);
const endpoints = {
  Responses: ["writer", "openai_responses", "/v1/responses"],
  Chat: ["reviewer", "openai_chat", "/v1/chat/completions"],
  Messages: ["claude-sonnet-4-5", "anthropic", "/v1/messages"],
  Gemini: ["gemini-2.5-flash", "gemini_native", "/v1beta/models/gemini-2.5-flash:streamGenerateContent"],
};
const matrix = [
  ["Codex CLI", "0.179.0", "codex", ["Responses"]],
  ["Pi", "1.10.0", "pi", Object.keys(endpoints)],
  ["OpenCode V1", "1.19.6", "opencode", Object.keys(endpoints)],
  ["OpenCode V2", "2.6.7", "opencode", Object.keys(endpoints)],
  ["Claude Code", "2.1.358", "claude", ["Messages"]],
  ["Gemini CLI", "0.74.1", "gemini", ["Gemini"]],
];
const lines = matrix.map(
  ([client, version, , routes]) => `| ${client} | ${version} | ${routes.join("、")} |`,
);

function validate(text) {
  const table = text.split("## 实测范围")[1]?.split("\n## ")[0];
  assert.ok(table, "缺少实测范围");
  assert.deepEqual(
    table
      .split("\n")
      .filter((line) => line.startsWith("| "))
      .slice(2),
    lines,
  );
  for (const [, , path] of Object.values(endpoints)) assert.ok(text.includes(path), path);
  for (const label of ["Windows x64", "Codex Desktop", "系统凭据库", "生产上游"]) {
    assert.ok(
      text.split("\n").some((line) => line.includes(label) && line.includes("未验证")),
      label,
    );
  }
  for (const term of ["模型候选", "预览变更", "仅导出", "解除接入", "回滚", "44175", "待验证", "cc-switch"])
    assert.ok(text.includes(term), term);
}

async function verifyEvidence(dir) {
  const read = async (file) => JSON.parse(await readFile(join(dir, "22-native", file), "utf8"));
  const [clients, requests, run] = await Promise.all(["matrix.json", "requests.json", "run.json"].map(read));
  assert.equal(run.platform, "darwin");
  assert.equal(run.arch, "arm64");
  assert.equal(run.revision, execFileSync("git", ["rev-parse", "HEAD"], { encoding: "utf8" }).trim());
  assert.equal(run.dirty, false);
  assert.equal(run.dialect, dir.endsWith("opencode-v2") ? "v2" : "v1");
  assert.equal(run.observed.toolCall, 1);
  assert.equal(run.observed.toolResult, 1);
  assert.ok(run.observed.plan > 0 && run.observed.build > 0);
  for (const [client, version, agent, routes] of matrix) {
    if (agent === "opencode" && !client.toLowerCase().endsWith(run.dialect)) continue;
    for (const kind of routes) {
      const [model, apiFormat, path] = endpoints[kind];
      const name = ["opencode", "pi"].includes(agent) ? agent + "-" + model : agent;
      const binary = clients.find((b) => b.name === name);
      assert.ok(
        binary?.verified &&
          binary.version.match(/\d+\.\d+\.\d+/)?.[0] === version &&
          /^[0-9a-f]{64}$/.test(binary.sha256),
        name,
      );
      assert.ok(
        requests.some(
          (r) =>
            r.agent === agent &&
            r.model === model &&
            r.apiFormat === apiFormat &&
            r.path === path &&
            r.status === 200 &&
            r.result === "success",
        ),
        name + " " + path,
      );
    }
  }
}

test("supported_routes_match_evidence", async () => {
  validate(await readFile(spec, "utf8"));
  const dir = process.env.TURBO_QA_EVIDENCE;
  if (dir) {
    await verifyEvidence(dir);
    await verifyEvidence(join(dir, "opencode-v2"));
  }
});

test("unsupported_route_cannot_be_documented_as_verified", async () => {
  const text = await readFile(spec, "utf8");
  for (const [from, to] of [
    ["0.179.0", "0.100.0"],
    ["| Responses |", "| Responses、Chat |"],
    ["/v1/messages", "/v1/unknown"],
    ["Windows x64", "过期平台"],
  ]) {
    assert.throws(() => validate(text.replace(from, to)));
  }
});
