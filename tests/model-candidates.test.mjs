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

test("discovery_must_not_apply_or_erase_draft", () => {
  const draft = { ...base, apiFormat: null, contextWindow: 88000 };
  const apps = [{ selection: { agent: "pi", models: [base] } }];
  const added = candidates.add([draft], [{ ...base, apiFormat: "openai_chat" }]);
  assert.equal(added[0], draft);
  assert.equal(added[0].contextWindow, 88000);
  assert.deepEqual(candidates.usage(draft, apps), [{ agent: "pi", changed: true }]);
  assert.equal(apps[0].selection.models[0].apiFormat, "openai_responses");
});
