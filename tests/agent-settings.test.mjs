import test from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const { requestsFor, verification, nativeModels, isManaged } = require("../src/agent-settings.js");
const rows = [
  { candidateId: "writer", upstreamId: "ai-cove" },
  { candidateId: "reviewer", upstreamId: "ai-cove" },
];

test("agent_diff_has_per_target_controls", () => {
  const result = requestsFor(rows, 5, [
    { agent: "opencode", roles: { plan: "writer", build: "reviewer" } },
    { agent: "pi", overrides: { writer: "openai_chat" } },
  ]);
  assert.equal(result.length, 2);
  assert.deepEqual(result[0].roles, { plan: "writer", build: "reviewer" });
  assert.deepEqual(result[1].modelIds, ["writer", "reviewer"]);
  assert.equal(result[1].overrides.writer, "openai_chat");
  assert.equal(result[0].overrides, undefined);
  assert.equal(result[1].revision, 5);
  assert.throws(
    () => requestsFor([...rows, { upstreamId: "two" }], 5, [{ agent: "pi" }]),
    /只能应用 AI Cove/,
  );
});

test("agent_conflict_prevents_hidden_write and false verification", () => {
  const target = {
    id: "pi-a",
    version: "now",
    active: true,
    selection: { agent: "pi", models: [{ rawModelId: "a", apiFormat: "openai_chat" }] },
  };
  const hit = {
    origin: { targetId: "pi-a", version: "now", agent: "pi", apiFormat: "openai_chat" },
    model: "a",
    result: "success",
    status: 200,
    path: "/v1/chat/completions",
  };
  assert.deepEqual(verification(target, [hit]), { matched: 1, total: 1 });
  for (const event of [
    { ...hit, origin: { ...hit.origin, version: "old" } },
    { ...hit, result: "error" },
    { ...hit, model: "b" },
    { ...hit, origin: null },
    { ...hit, origin: { ...hit.origin, targetId: "codex-b" } },
  ]) {
    assert.equal(verification(target, [event]).matched, 0);
  }
});

test("a completed WebSocket turn verifies only its assigned protocol and version", () => {
  const target = {
    id: "c",
    version: "new",
    active: true,
    selection: { agent: "codex", models: [{ rawModelId: "m", apiFormat: "openai_responses" }] },
  };
  const event = {
    model: "m",
    status: 101,
    origin: { agent: "codex", version: "new", targetId: "c", apiFormat: "openai_responses" },
    transport: "WS",
    route: "hybridWs",
    result: "success",
    path: "/v1/responses",
  };
  assert.equal(verification(target, [event]).matched, 1);
  for (const changed of [
    { result: "error" },
    { route: null },
    { transport: "HTTP" },
    { path: "/v1/responses/compact" },
    { path: "/v1/chat/completions" },
  ]) {
    assert.equal(verification(target, [{ ...event, ...changed }]).matched, 0);
  }
});

test("已配置的模型按 ID 去重，协议不一致时保留待确认", () => {
  const app = {
    id: "pi",
    native: {
      providers: [
        { route: "direct", models: ["a", "b"], formats: { a: "openai_responses", b: "anthropic" } },
        { route: "turbo", models: ["a", "c"], formats: { a: "openai_chat" } },
      ],
    },
  };
  assert.deepEqual(
    nativeModels(app).map(({ rawModelId, apiFormat }) => [rawModelId, apiFormat]),
    [
      ["a", null],
      ["b", "anthropic"],
      ["c", null],
    ],
  );
  assert.equal(isManaged(app, []), true);
  assert.equal(isManaged({ id: "agy", native: { officialLogin: true, providers: [] } }, []), false);
  assert.equal(
    isManaged({ id: "pi", detected: true }, [{ active: false, selection: { agent: "pi" } }]),
    false,
  );
  assert.equal(isManaged({ id: "pi" }, [{ active: true, selection: { agent: "pi" } }]), true);
});

test("密钥暂停后仍可切回原生直连，恢复文件后才显示直连", () => {
  const route = { selection: { agent: "pi" }, active: false, attached: true };
  assert.equal(isManaged({ id: "pi" }, [route]), true);
  assert.equal(isManaged({ id: "pi" }, [{ ...route, attached: false }]), false);
});
