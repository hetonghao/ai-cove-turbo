(() => {
  "use strict";
  const names = {
    display_name: "显示名称",
    description: "模型描述",
    visibility: "在 Codex 中显示",
    context_window: "上下文窗口",
    supported_reasoning_levels: "可选推理强度",
  };
  const fieldOrder = new Map(Object.keys(names).map((key, index) => [key, index]));
  const node = (tag, text, cls) => {
    const el = document.createElement(tag);
    if (text != null) el.textContent = text;
    if (cls) el.className = cls;
    return el;
  };
  function efforts(levels) {
    return levels.map((level) => typeof level === "string" ? level : level?.effort).filter(Boolean);
  }
  function valueText(value, field) {
    if (value === undefined) return "未声明";
    if (value === null) return "空值（null）";
    if (field === "supported_reasoning_levels" && Array.isArray(value))
      return efforts(value).join("、") || "无";
    if (field === "visibility" && typeof value === "string")
      return { list: "显示", hide: "隐藏", none: "隐藏" }[value] || value;
    if (field === "context_window" && typeof value === "object") {
      const current = valueText(value.context_window);
      const maximum = value.max_context_window;
      return maximum == null || maximum === value.context_window ? current : current + "（上限 " + valueText(maximum) + "）";
    }
    if (typeof value === "string") return value || "空字符串";
    if (typeof value === "boolean") return value ? "是（true）" : "否（false）";
    if (typeof value === "number")
      return Number.isSafeInteger(value) ? value.toLocaleString("zh-CN") : String(value);
    return JSON.stringify(value, null, 2);
  }
  function previewValue(text, at) {
    if (text.length <= 96 && !text.includes("\n")) return node("span", text, "b-diff-value");
    const start = Math.max(0, Math.min(text.length - 76, at - 24));
    const excerpt =
      (start ? "…" : "") + text.slice(start, start + 100) + (text.length > start + 100 ? "…" : "");
    const box = node("div", null, "b-diff-value");
    box.append(node("span", excerpt));
    const full = node("details");
    const toggle = node("summary", "查看完整值");
    full.append(toggle);
    full.addEventListener("toggle", () => {
      toggle.textContent = full.open ? "收起完整值" : "查看完整值";
      if (full.open && !full.querySelector("pre")) full.append(node("pre", text));
    });
    box.append(full);
    return box;
  }
  function bind({ dialog, bindFilterReset, invoke, getModels, getDraft, onSaved }) {
    if (!dialog) return;
    const part = (name) => dialog.querySelector("[data-review-" + name + "]");
    const list = part("list"),
      filters = part("filters"),
      filter = part("filter"),
      summary = part("summary"),
      keptControl = part("kept-control"),
      showKept = part("show-kept"),
      selection = part("selection"),
      notice = part("notice"),
      resume = part("draft"),
      save = part("save"),
      actions = save.closest("footer"),
      close = part("close"),
      reload = part("reload");
    let generation = 0,
      snapshot,
      draft,
      saving = false,
      opener,
      order = [],
      radioId = 0;
    const picks = new Map();
    const syncReset = bindFilterReset(filter, "模型", "");
    const errorDetails = part("error");
    function report(error, fallback) {
      // Tauri returns a typed user message. Platform errors stay behind an explicit disclosure.
      notice.textContent = typeof error?.detail === "string" ? error.message : fallback;
      const detail = error?.detail || String(error?.message || error);
      errorDetails.hidden = detail === notice.textContent;
      errorDetails.querySelector("pre").textContent = detail;
    }
    function footer() {
      selection.textContent = draft ? "只读预览" : picks.size ? "已选择 " + picks.size + " 项" : "逐项选择，未选的可稍后处理";
      save.textContent = saving ? "正在保存…" : "保存选择";
      save.disabled = saving || Boolean(draft) || !picks.size;
    }
    function fieldRow(slug, d) {
      const item = node("fieldset", null, "b-diff-field");
      const legend = node(
        "legend",
        Object.hasOwn(names, d.field) ? names[d.field] : d.field,
      );
      if (d.kept) legend.append(node("small", "已保留本地"));
      item.append(legend);
      const sides = node("div", null, "b-diff-sides");
      const capped = d.localAfterLimit;
      let local = valueText(capped ?? d.local, d.field),
        codex = valueText(d.codex, d.field);
      if (capped && capped.context_window === capped.max_context_window) local = "设为上限 " + local;
      if (capped && !d.kept && !draft && !picks.has(d)) {
        picks.set(d, { slug, field: d.field, choice: "local", suggested: true });
        footer();
      }
      if (local === codex && typeof d.local !== typeof d.codex) {
        if (typeof d.local === "string") local = JSON.stringify(d.local);
        if (typeof d.codex === "string") codex = JSON.stringify(d.codex);
      }
      let at = 0;
      while (at < Math.min(local.length, codex.length) && local[at] === codex[at]) at++;
      const name = "catalog-difference-" + ++radioId;
      for (const side of ["local", "codex"]) {
        const cell = node("div", null, "b-diff-side"),
          label = node("label"),
          input = node("input");
        input.type = "radio";
        input.name = name;
        input.value = side;
        input.checked = picks.get(d)?.choice === side;
        input.disabled = Boolean(draft) || (side === "codex" && !snapshot.rootAvailable);
        label.append(input, document.createTextNode(side === "local" ? "保留本地" : "采用 Codex 默认"));
        const value = previewValue(side === "local" ? local : codex, at);
        if (d.field === "supported_reasoning_levels" && Array.isArray(d.local) && Array.isArray(d.codex)) {
          const levels = efforts(d[side]);
          const other = efforts(side === "local" ? d.codex : d.local);
          if (levels.length) {
            value.classList.add("b-diff-efforts");
            value.replaceChildren(...levels.map((level) => node(other.includes(level) ? "span" : "mark", level)));
          }
        }
        value.id = name + "-" + side;
        input.setAttribute("aria-describedby", value.id);
        cell.append(label, value);
        if (side === "local" && capped) {
          const note = node("small", "本地原为 " + valueText(d.local, d.field) + "，超过 Codex 上限。", "b-diff-limit-note");
          note.id = name + "-limit";
          input.setAttribute("aria-describedby", value.id + " " + note.id);
          cell.append(note);
        }
        const choose = () => {
          if (picks.get(d)?.choice === side && !picks.get(d).suggested) return;
          picks.set(d, { slug, field: d.field, choice: side });
          footer();
        };
        input.addEventListener("change", choose);
        // Clicking an already checked suggestion is still an explicit choice across filters.
        if (capped && side === "local") input.addEventListener("click", choose);
        sides.append(cell);
      }
      item.append(sides);
      return item;
    }
    function visibleFields(slug) {
      return snapshot.models[slug].filter((d) => d.field && (showKept.checked || !d.kept));
    }
    function updateFilter(wanted = filter.value) {
      const slugs = order.filter((slug) => visibleFields(slug).length);
      const opt = (value, text) => {
        const el = node("option", text);
        el.value = value;
        return el;
      };
      filter.replaceChildren(opt("", "全部差异模型"), ...slugs.map((slug) => opt(slug, slug)));
      filter.value = slugs.includes(wanted) ? wanted : "";
      filter.disabled = !slugs.length;
      part("selector").hidden = slugs.length < 2;
      syncReset();
      filters.hidden = slugs.length < 2 && keptControl.hidden;
      renderGroups();
    }
    function renderGroups() {
      // Only preselect a correction the user has seen in this view. Explicit picks survive filtering.
      for (const [d, pick] of picks) if (pick.suggested) picks.delete(d);
      footer();
      const slugs = filter.value ? order.filter((s) => s === filter.value) : order;
      const groups = slugs.map((slug) => ({ slug, fields: visibleFields(slug) }))
        .filter(({ fields }) => fields.length);
      const shown = groups.flatMap(({ fields }) => fields);
      const kept = shown.filter((d) => d.kept).length;
      actions.hidden = !draft && !picks.size && !shown.length;
      summary.textContent = groups.length + " 个模型 · " + (shown.length - kept) + " 项待处理" + (kept ? " · " + kept + " 项已保留" : "");
      list.replaceChildren();
      list.scrollTop = 0;
      if (!groups.length) {
        list.append(node("p", "没有需要你选择的差异。", "b-diff-empty"));
        return;
      }
      for (const [i, { slug, fields }] of groups.entries()) {
        const group = node("details", null, "b-diff-model"), title = node("summary");
        fields.sort((a, b) => (fieldOrder.get(a.field) ?? Infinity) - (fieldOrder.get(b.field) ?? Infinity));
        title.append(node("strong", slug), node("span", fields.length + " 项差异"));
        group.append(title);
        const populate = () => {
          if (!group.isConnected || !group.open || group.children.length !== 1) return;
          group.append(...fields.map((d) => fieldRow(slug, d)));
        };
        list.append(group);
        group.open = i === 0;
        populate();
        group.addEventListener("toggle", populate);
      }
    }
    async function load(wanted) {
      const id = ++generation;
      snapshot = null;
      draft = getDraft();
      filters.hidden = false;
      actions.hidden = !draft;
      resume.hidden = !draft;
      resume.textContent = draft?.action || "";
      save.hidden = Boolean(draft);
      picks.clear();
      footer();
      filter.replaceChildren();
      filter.disabled = true;
      part("selector").hidden = true;
      keptControl.hidden = true;
      showKept.checked = false;
      reload.hidden = true;
      list.replaceChildren();
      notice.textContent = "";
      errorDetails.hidden = true;
      errorDetails.open = false;
      summary.textContent = "正在读取差异…";
      try {
        if (!invoke) throw new Error("请在 Turbo 桌面客户端中查看本地模型目录。");
        const next = await invoke("get_catalog_differences");
        if (id !== generation || !dialog.open) return;
        snapshot = next;
        keptControl.hidden = !Object.values(next.models).some((fields) => fields.some((d) => d.field && d.kept));
        const sorted = new Set([...getModels().map((m) => m.slug), ...Object.keys(next.models)]);
        order = [...sorted].filter((s) => Object.hasOwn(next.models, s));
        if (draft)
          notice.textContent = draft.message;
        else if (!next.rootAvailable)
          notice.textContent = "Codex 内置目录暂时不可用。这里展示上次读取的值，目前只能保留本地。";
        updateFilter(wanted);
      } catch (error) {
        if (id !== generation || !dialog.open) return;
        summary.textContent = "未能读取差异";
        actions.hidden = false;
        save.hidden = true;
        selection.textContent = "";
        report(
          error,
          invoke ? "无法读取本地目录，请检查 Codex 后重新读取。" : "请在 Turbo 桌面客户端查看本地模型目录。",
        );
        reload.textContent = "重新读取";
        reload.hidden = false;
      }
    }
    document.addEventListener("click", (event) => {
      const trigger = event.target.closest?.("[data-model-differences]");
      if (!trigger || dialog.open) return;
      opener = trigger;
      dialog.showModal();
      void load(trigger.dataset.modelDifferences);
    });
    filter.addEventListener("change", renderGroups);
    showKept.addEventListener("change", () => updateFilter());
    close.addEventListener("click", () => dialog.close());
    resume.addEventListener("click", () => {
      opener = null;
      dialog.close();
      draft.resume();
    });
    reload.addEventListener("click", () => load(filter.value));
    dialog.addEventListener("cancel", (e) => {
      if (saving) e.preventDefault();
    });
    dialog.addEventListener("close", () => {
      generation++;
      snapshot = null;
      picks.clear();
      list.replaceChildren();
      if (opener) (opener.isConnected ? opener : document.querySelector(".b-catalog-review-open"))?.focus();
    });
    save.addEventListener("click", async () => {
      if (save.disabled || !snapshot || getDraft()) return;
      const decisions = [...picks.values()].map(({ slug, field, choice }) => ({ slug, field, choice }));
      saving = true;
      close.disabled = true;
      filter.disabled = true;
      showKept.disabled = true;
      list.inert = true;
      reload.hidden = true;
      footer();
      try {
        const catalog = await invoke("resolve_catalog_differences", {
          revision: snapshot.revision,
          decisions,
        });
        onSaved(catalog, decisions.length);
        dialog.close();
      } catch (error) {
        report(error, "未能确认保存结果。请重新读取，再查看所选字段。");
        reload.textContent = "重新读取并清除选择";
        reload.hidden = false;
      } finally {
        saving = false;
        close.disabled = false;
        filter.disabled = false;
        showKept.disabled = false;
        list.inert = false;
        footer();
      }
    });
  }
  window.TurboCatalogDifferences = { bind };
})();
