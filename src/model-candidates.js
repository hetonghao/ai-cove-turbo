(() => {
  "use strict";
  const formats = {
    openai_responses: "Responses",
    openai_chat: "Chat Completions",
    anthropic: "Messages",
    gemini_native: "Gemini",
  };
  const same = (left, right) => left.upstreamId === right.upstreamId && left.rawModelId === right.rawModelId;
  function add(rows, incoming) {
    const next = [...rows];
    for (const row of incoming) if (!next.some((saved) => same(row, saved))) next.push(row);
    return next;
  }
  function edit(rows, id, item) {
    if (rows.some((row) => row.candidateId !== id && same(row, item)))
      throw new Error("候选清单中已有相同的模型 ID。");
    return id ? rows.map((row) => (row.candidateId === id ? item : row)) : [...rows, item];
  }
  function remove(rows, id) {
    return rows.filter((row) => row.candidateId !== id);
  }
  function move(rows, id, before) {
    const next = [...rows];
    const start = next.findIndex((r) => r.candidateId === id);
    const end = next.findIndex((r) => r.candidateId === before);
    if (start >= 0 && end >= 0) next.splice(end, 0, ...next.splice(start, 1));
    return next;
  }
  function differs(a, b) {
    return [
      "displayName",
      "description",
      "apiFormat",
      "contextWindow",
      "inputModalities",
      "reasoning",
      "reasoningLevels",
      "tools",
    ].some((key) => JSON.stringify(a[key]) !== JSON.stringify(b[key]));
  }
  function usage(groups) {
    const index = new Map();
    for (const { app, configured } of groups) {
      for (const model of configured) {
        if (!index.has(model.rawModelId)) index.set(model.rawModelId, []);
        index.get(model.rawModelId).push({ app, model });
      }
    }
    return index;
  }
  function filter(rows, usageIndex, { query, endpoint, agent }) {
    const term = query.trim().toLowerCase();
    return rows.filter((row) => {
      if (endpoint && (row.apiFormat || "unset") !== endpoint) return false;
      const apps = usageIndex.get(row.rawModelId) || [];
      if (agent === "unused" ? apps.length > 0 : agent && !apps.some(({ app }) => app.id === agent)) return false;
      return [row.rawModelId, row.displayName].join(" ").toLowerCase().includes(term);
    });
  }
  const api = { formats, add, edit, remove, move, same, differs, usage, filter };
  if (typeof module !== "undefined") module.exports = api;
  else window.TurboCandidates = api;
})();
