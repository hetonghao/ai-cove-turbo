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

// Independently computed over the macOS arm64 entry points used for this release check.
const sha256 = {
  "Codex CLI": "dff4bebb18d09865a49a8175b4872cbeebeef752e60cdce0d061fa94ad5ab7bf",
  Pi: "db7a4181052ad7e1e9bfa4525039119ef1379870cb5c05d1cf5346b95a2dbbf1",
  "OpenCode V1": "caf965f08f58574a79a9b5b579856d1cf443e8ed55d310e3529ddd5ae8cf5698",
  "OpenCode V2": "c9590fb67689521185e5f7d640c34ac40a7bde4a4cd5bc11aefb5c73d78e2edc",
  "Claude Code": "82c0947e258f28cc8531d6d37fb367f06f2731c9bc06368a54038250c34b8d89",
  "Gemini CLI": "2e1e776ff2f706a0a4f06b53c82cdd1d073e7d72db8c48ee3c01ef42287cf830",
};
function expectedClients(dialect) {
  const expected = [];
  for (const [client, version, agent, routes] of matrix) {
    if (agent === "opencode" && !client.toLowerCase().endsWith(dialect)) continue;
    const cases = routes.map((kind) =>
      ["opencode", "pi"].includes(agent) ? agent + "-" + endpoints[kind][0] : agent,
    );
    if (agent === "opencode") cases.push("opencode-plan", "opencode-build");
    if (agent === "pi") cases.push("pi-tool");
    for (const name of cases) expected.push({ name, version, sha256: sha256[client] });
  }
  return expected;
}
function checkClients(clients, dialect) {
  const expected = expectedClients(dialect);
  assert.equal(clients.length, expected.length);
  for (const { name, version, sha256 } of expected) {
    const row = clients.find((entry) => entry.name === name);
    assert.equal(row?.verified, true, name);
    assert.equal(row.code, 0, name);
    assert.equal(row.version.match(/\d+\.\d+\.\d+/)?.[0], version, name);
    assert.equal(row.sha256, sha256, name);
  }
}

test("client attestation rejects omitted roles, failures and changed file digests", () => {
  for (const dialect of ["v1", "v2"]) {
    const clients = expectedClients(dialect).map((row) => ({ ...row, verified: true, code: 0 }));
    checkClients(clients, dialect);
    for (const id of ["opencode-plan", "opencode-build", "pi-tool", "codex"]) {
      assert.throws(() =>
        checkClients(
          clients.filter((row) => row.name !== id),
          dialect,
        ),
      );
      for (const change of [
        { verified: false },
        { version: "8.8.8" },
        { code: 1 },
        { sha256: "1".repeat(64) },
      ]) {
        assert.throws(() =>
          checkClients(
            clients.map((row) => (row.name === id ? { ...row, ...change } : row)),
            dialect,
          ),
        );
      }
    }
  }
});

async function verifyEvidence(dir) {
  const read = async (file) => JSON.parse(await readFile(join(dir, "22-native", file), "utf8"));
  const [clients, requests, run] = await Promise.all(["matrix.json", "requests.json", "run.json"].map(read));
  assert.equal(run.platform, "darwin");
  assert.equal(run.arch, "arm64");
  assert.equal(run.revision, execFileSync("git", ["rev-parse", "HEAD"], { encoding: "utf8" }).trim());
  assert.equal(run.dirty, false);
  assert.equal(run.dialect, dir.endsWith("opencode-v2") ? "v2" : "v1");
  checkClients(clients, run.dialect);
  assert.equal(run.observed.toolCall, 1);
  assert.equal(run.observed.toolResult, 1);
  assert.ok(run.observed.plan > 0 && run.observed.build > 0);
  for (const [client, , agent, routes] of matrix) {
    if (agent === "opencode" && !client.toLowerCase().endsWith(run.dialect)) continue;
    for (const kind of routes) {
      const [model, apiFormat, path] = endpoints[kind];
      const name = ["opencode", "pi"].includes(agent) ? agent + "-" + model : agent;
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
