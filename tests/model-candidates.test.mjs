import test from "node:test";
import assert from "node:assert/strict";
import { createRequire } from "node:module";
const candidates = createRequire(import.meta.url)("../src/model-candidates.js");

const base = { candidateId: "1", upstreamId: "a", rawModelId: "same", apiFormat: "openai_responses" };

test("模型候选本身就是清单，按来源追加，编辑单个端点不更改其他候选", () => {
  const rows = candidates.add(
    [base],
    [
      { ...base, apiFormat: "openai_chat" },
      { ...base, upstreamId: "b", candidateId: "2" },
    ],
  );
  assert.equal(rows.length, 2);
  assert.equal(rows[0].apiFormat, "openai_responses");
  const updated = candidates.edit(rows, "2", { ...rows[1], apiFormat: "openai_chat" });
  assert.deepEqual(
    updated.map((row) => row.apiFormat),
    ["openai_responses", "openai_chat"],
  );
  assert.ok(updated.every((row) => !Object.hasOwn(row, "followed")));
  assert.equal(rows[1].apiFormat, "openai_responses");
});

test("候选删除、重新排序和重复 ID 不会改写已应用版本", () => {
  const other = { ...base, candidateId: "2", rawModelId: "other" };
  const rows = [base, other];
  assert.throws(() => candidates.edit(rows, "2", { ...other, rawModelId: "same" }), /已有/);
  assert.deepEqual(candidates.move(rows, "2", "1"), [other, base]);
  assert.deepEqual(candidates.remove(rows, "1"), [other]);
  assert.deepEqual(rows, [base, other]);
});

test("发现模型按 GPT、DeepSeek、其他模型分组，各组自然排序且不改变原清单", () => {
  const names = ["zeta", "gpt-10", "deepseek-v4", "alpha-12", "GPT-5.2", "DeepSeek-V3", "alpha-2", "gpt-image-2", "vendor/gpt-6"];
  const models = names.map((rawModelId) => ({ rawModelId }));
  assert.deepEqual(candidates.sortDiscovered(models).map((m) => m.rawModelId), [
    "GPT-5.2", "vendor/gpt-6", "gpt-10", "gpt-image-2", "DeepSeek-V3", "deepseek-v4", "alpha-2", "alpha-12", "zeta",
  ]);
  assert.deepEqual(models.map((m) => m.rawModelId), names);
});

test("discovery_must_not_apply_or_erase_draft", () => {
  const draft = { ...base, apiFormat: null, contextWindow: 88000 };
  const apps = [{ app: { id: "pi" }, configured: [base] }];
  const added = candidates.add([draft], [{ ...base, apiFormat: "openai_chat" }]);
  assert.equal(added[0], draft);
  assert.equal(added[0].contextWindow, 88000);
  const applied = candidates.usage(apps).get(draft.rawModelId)[0];
  assert.equal(applied.app.id, "pi");
  assert.equal(candidates.differs(draft, applied.model), true);
  assert.equal(applied.model.apiFormat, "openai_responses");
});

test("候选按模型 ID 关联已配置的智能体，端点、智能体与搜索条件取交集", () => {
  const chat = { ...base, rawModelId: "chat-a", displayName: "New Name", apiFormat: "openai_chat" };
  const pending = { ...base, rawModelId: "pending", apiFormat: null };
  const rows = [pending, base, chat];
  const index = candidates.usage([
    { app: { id: "pi" }, configured: [{ rawModelId: "chat-a" }, base] },
    { app: { id: "codex" }, configured: [base] },
  ]);
  const filter = (agent, endpoint, query = "") => candidates.filter(rows, index, { query, agent, endpoint });
  assert.deepEqual(filter("pi", ""), [base, chat]);
  assert.deepEqual(filter("pi", "openai_chat", "  NAME "), [chat]);
  assert.deepEqual(filter("codex", "openai_chat"), []);
  assert.deepEqual(filter("unused", "unset"), [pending]);
  assert.deepEqual(filter("", ""), rows);
});

test("仅还原同来源、同端点的旧客户端候选，保留用户编辑和已有强度", () => {
  const old = { ...base, source: "client", reasoningLevels: [], reasoning: null, contextWindow: 128000 };
  const source = { ...base, reasoningLevels: ["low", "high"], reasoning: "high" };
  const recover = (row, ...models) => candidates.recoverEfforts(row, candidates.usage([{ app: {}, configured: models }]));
  assert.deepEqual(recover(old, source), { ...old, reasoningLevels: ["low", "high"], reasoning: "high" });
  assert.deepEqual(old.reasoningLevels, []);
  for (const row of [{ ...old, source: "manual" }, { ...old, reasoningLevels: ["low"] },
    { ...old, upstreamId: "other" }, { ...old, apiFormat: "openai_chat" }]) {
    assert.equal(recover(row, source), row);
  }
  assert.equal(recover(old, source, { ...source, reasoningLevels: ["medium"] }), old);
  assert.deepEqual(recover(old, source, { ...source, reasoning: "low" }), { ...old, reasoningLevels: ["low", "high"] });
});
