(() => {
  "use strict";
  const formats = {
    openai_responses: "Responses",
    openai_chat: "Chat Completions",
    anthropic: "Messages",
    gemini_native: "Gemini",
  };
  const same = (left, right) => left.upstreamId === right.upstreamId && left.rawModelId === right.rawModelId;
  function sortDiscovered(models) {
    const collator = new Intl.Collator("zh-CN", { numeric: true, sensitivity: "base" });
    const rank = (name) => /^gpt/i.test(name) ? 0 : /^deepsee?k/i.test(name) ? 1 : 2;
    return models.map((model) => {
      const name = model.rawModelId.split("/").pop();
      return { model, name, group: rank(name) };
    }).sort((a, b) => a.group - b.group || collator.compare(a.name, b.name)
      || collator.compare(a.model.rawModelId, b.model.rawModelId)).map(({ model }) => model);
  }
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
  function recoverEfforts(row, usageIndex) {
    if (row.source !== "client" || row.reasoning || row.reasoningLevels?.length) return row;
    const sources = (usageIndex.get(row.rawModelId) || []).map(({ model }) => model)
      .filter((model) => same(model, row) && model.apiFormat === row.apiFormat && model.reasoningLevels?.length);
    if (!sources.length) return row;
    const levels = sources[0].reasoningLevels.filter((level) => sources.every((m) => m.reasoningLevels.includes(level)));
    if (!levels.length) return row;
    const preferred = sources[0].reasoning;
    const reasoning = levels.includes(preferred) && sources.every((m) => m.reasoning === preferred) ? preferred : null;
    return { ...row, reasoningLevels: levels, reasoning };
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
  const api = { formats, add, edit, remove, move, same, differs, recoverEfforts, usage, filter, sortDiscovered };
  if (typeof module !== "undefined") module.exports = api;
  else window.TurboCandidates = api;
})();
