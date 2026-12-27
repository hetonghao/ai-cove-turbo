import test from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const {
  requestsFor,
  verification,
  nativeModels,
  isManaged,
  modelGroups,
  detectionOnly,
} = require("../src/agent-settings.js");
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

test("Pi 管理表单按模型 ID 合并原配置和手动分配，已配置与可选互斥", () => {
  const app = {
    id: "pi",
    native: {
      providers: [
        { models: ["external", "shared"], formats: { external: "openai_chat", shared: "openai_chat" } },
        { models: ["shared"], formats: { shared: "openai_chat" } },
      ],
      defaultModel: "external",
    },
  };
  const model = (rawModelId) => ({
    upstreamId: "ai-cove",
    rawModelId,
    candidateId: "id-" + rawModelId,
    apiFormat: "openai_responses",
  });
  const binding = (agent, ...models) => ({
    active: true,
    selection: { agent, upstreamId: "ai-cove", models: models.map(model), defaultId: "id-" + models[0] },
  });
  const targets = [
    binding("pi", "added", "shared"),
    binding("codex", "optional"),
    { ...binding("pi", "paused"), active: false, attached: false },
  ];
  const catalog = ["shared", "optional", "paused", "added"].map(model);
  const { configured, available, additions, defaultModel, assignments } = modelGroups(app, targets, catalog);
  const ids = (items) => items.map((m) => m.rawModelId);
  assert.deepEqual(ids(configured), ["shared", "added", "external"]);
  assert.equal(defaultModel, "added");
  assert.equal(configured.find((m) => m.rawModelId === "shared").apiFormat, null);
  assert.deepEqual(ids(available), ["optional", "paused"]);
  assert.deepEqual(ids(additions), ["external"]);
  assert.equal(additions[0].apiFormat, "openai_chat");
  assert.equal(assignments.length, 2);
  assert.equal(targets[0].selection.models[1].apiFormat, "openai_responses");
});

test("已配置和待选按候选顺序排列，未列出的默认模型仍归入已配置", () => {
  const app = {
    id: "pi",
    native: { providers: [{ models: ["native", "third", "first", "other"] }], defaultModel: "second" },
  };
  const catalog = ["first", "a", "second", "third", "b"].map((rawModelId) => ({ rawModelId }));
  const groups = modelGroups(app, [], catalog);
  assert.deepEqual(
    groups.configured.map((m) => m.rawModelId),
    ["first", "second", "third", "native", "other"],
  );
  assert.deepEqual(
    groups.available.map((m) => m.rawModelId),
    ["a", "b"],
  );
  assert.equal(groups.defaultModel, "second");
  assert.equal(modelGroups({ id: "codex" }, [], catalog).available.length, catalog.length);
});

test("Codex 已确认的单独排序优先于候选顺序", () => {
  const catalog = ["first", "second", "third"].map((rawModelId) => ({ rawModelId, candidateId: rawModelId }));
  const selection = {
    agent: "codex",
    upstreamId: "ai-cove",
    defaultId: "first",
    customOrder: true,
    models: [catalog[2], catalog[0]],
  };
  const groups = modelGroups({ id: "codex" }, [{ selection, active: true }], catalog);
  assert.deepEqual(
    groups.configured.map((m) => m.rawModelId),
    ["third", "first"],
  );
  assert.deepEqual(
    groups.available.map((m) => m.rawModelId),
    ["second"],
  );
});

test("没有候选时仍展示识别出的模型，可恢复已从候选移除的已应用版本", () => {
  const app = { id: "pi", native: { providers: [{ models: ["native"] }] } };
  const saved = {
    rawModelId: "saved",
    upstreamId: "ai-cove",
    contextWindow: 256000,
    apiFormat: "openai_chat",
  };
  const target = {
    active: false,
    attached: true,
    selection: { agent: "pi", upstreamId: "ai-cove", models: [saved] },
  };
  const groups = modelGroups(app, [target], []);
  assert.deepEqual(groups.available, []);
  assert.equal(groups.configured.length, 2);
  assert.equal(groups.additions[1].contextWindow, 256000);
});

test("原生模式的 Antigravity 只显示检测结果，检测到应用、网关或密钥均不代表已登录", () => {
  const app = { id: "agy", detected: true, keySource: "agent" };
  for (const native of [
    undefined,
    { officialLogin: true, providers: [] },
    { providers: [{ route: "direct", models: ["a"] }] },
  ]) {
    assert.equal(detectionOnly({ ...app, native }, []), true);
  }
  assert.equal(
    detectionOnly({ ...app, native: { providers: [{ route: "turbo", models: ["a"] }] } }, []),
    false,
  );
  assert.equal(detectionOnly(app, [{ active: true, selection: { agent: "agy" } }]), false);
  assert.equal(detectionOnly({ id: "mcode", detected: true }, []), false);
});
