import { createServer } from "node:http";

const text = "LOCAL_TURBO_OK";
const usage = { input_tokens: 1, output_tokens: 1, total_tokens: 2 };
export function fixtureServer(observed, { delayChatEnd = false } = {}) {
  return createServer(async (req, res) => {
    const nativeAuth =
      process.env.TURBO_QA_UPGRADE === "1" &&
      [req.headers["x-api-key"], req.headers["x-goog-api-key"]].includes("fake-upstream-secret");
    if (
      (!nativeAuth && req.headers.authorization !== "Bearer fake-upstream-secret") ||
      !req.url.startsWith("/gateway/")
    ) {
      res.writeHead(403);
      res.end();
      return;
    }
    const path = req.url.split("?")[0].slice(8);
    let raw = "";
    for await (const part of req) raw += part;
    let input;
    try {
      input = JSON.parse(raw);
    } catch {
      res.writeHead(400);
      res.end();
      return;
    }
    const json = (response) => {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify(response));
    };
    const sse = () =>
      res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-store" });
    const event = (value, type = "") =>
      res.write((type ? "event: " + type + "\n" : "") + "data: " + JSON.stringify(value) + "\n\n");
    const finishChat = () => {
      res.write("data: [DONE]\n\n");
      // A client may stop reading here, before the transport reaches EOF.
      if (delayChatEnd) setTimeout(() => res.end(), 500);
      else res.end();
    };
    const model = input.model;
    if (
      (raw.includes("LOCAL_AGENT_PLAN") && model !== "writer") ||
      (raw.includes("LOCAL_AGENT_BUILD") && model !== "reviewer")
    ) {
      res.writeHead(400);
      res.end();
      return;
    }
    if (raw.includes("LOCAL_AGENT_PLAN")) observed.plan++;
    if (raw.includes("LOCAL_AGENT_BUILD")) observed.build++;
    if (path === "/v1/responses") {
      const part = { type: "output_text", text, annotations: [] };
      const message = {
        id: "msg_local",
        type: "message",
        role: "assistant",
        status: "completed",
        content: [part],
      };
      const response = {
        id: "resp_local",
        object: "response",
        created_at: 1,
        model,
        status: "completed",
        output: [message],
        usage,
        error: null,
      };
      if (!input.stream) return json(response);
      sse();
      let sequence = 0;
      const emit = (type, data) => event({ type, sequence_number: sequence++, ...data }, type);
      emit("response.created", { response: { ...response, status: "in_progress", output: [] } });
      emit("response.output_item.added", {
        output_index: 0,
        item: { ...message, status: "in_progress", content: [] },
      });
      const indexes = { output_index: 0, content_index: 0, item_id: message.id };
      emit("response.content_part.added", { ...indexes, part: { ...part, text: "" } });
      emit("response.output_text.delta", { ...indexes, delta: text });
      emit("response.output_text.done", { ...indexes, text });
      emit("response.content_part.done", { ...indexes, part });
      emit("response.output_item.done", { output_index: 0, item: message });
      emit("response.completed", { response });
    } else if (path === "/v1/chat/completions") {
      const base = { id: "chatcmpl-test", object: "chat.completion.chunk", created: 1, model };
      const message = { role: "assistant", content: text };
      if (
        raw.includes("LOCAL_TOOL_PROBE") &&
        input.messages?.some(
          (m) =>
            m.role === "tool" &&
            m.tool_call_id === "call_local" &&
            JSON.stringify(m.content).includes("LOCAL_TOOL_RESULT"),
        )
      )
        observed.toolResult++;
      if (raw.includes("LOCAL_TOOL_PROBE") && !raw.includes("LOCAL_TOOL_RESULT")) {
        observed.toolCall++;
        if (input.messages.some((m) => m.role === "tool")) {
          res.writeHead(422);
          res.end();
          return;
        }
        sse();
        event({
          ...base,
          choices: [
            {
              index: 0,
              delta: {
                role: "assistant",
                tool_calls: [
                  {
                    index: 0,
                    id: "call_local",
                    type: "function",
                    function: { name: "read", arguments: JSON.stringify({ path: "probe.txt" }) },
                  },
                ],
              },
              finish_reason: null,
            },
          ],
        });
        event({ ...base, choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }] });
        return finishChat();
      }
      if (!input.stream)
        return json({
          ...base,
          object: "chat.completion",
          choices: [{ index: 0, message, finish_reason: "stop" }],
        });
      sse();
      event({ ...base, choices: [{ index: 0, delta: message, finish_reason: null }] });
      event({
        ...base,
        choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
        usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 },
      });
      return finishChat();
    } else if (path === "/v1/messages/count_tokens") return json({ input_tokens: 1 });
    else if (path === "/v1/messages") {
      const message = {
        id: "msg_local",
        type: "message",
        role: "assistant",
        model,
        content: [],
        stop_reason: null,
        stop_sequence: null,
        usage: { input_tokens: 1, output_tokens: 0 },
      };
      if (!input.stream)
        return json({ ...message, content: [{ type: "text", text }], stop_reason: "end_turn" });
      sse();
      for (const v of [
        { type: "message_start", message },
        { type: "content_block_start", index: 0, content_block: { type: "text", text: "" } },
        { type: "content_block_delta", index: 0, delta: { type: "text_delta", text } },
        { type: "content_block_stop", index: 0 },
        {
          type: "message_delta",
          delta: { stop_reason: "end_turn", stop_sequence: null },
          usage: { output_tokens: 1 },
        },
        { type: "message_stop" },
      ])
        event(v, v.type);
    } else if (path.endsWith(":countTokens")) return json({ totalTokens: 1 });
    else if (path.startsWith("/v1beta/models/")) {
      const value = {
        candidates: [{ index: 0, content: { role: "model", parts: [{ text }] }, finishReason: "STOP" }],
        usageMetadata: { promptTokenCount: 1, candidatesTokenCount: 1, totalTokenCount: 2 },
      };
      if (path.endsWith(":generateContent")) return json(value);
      sse();
      event(value);
    } else {
      res.writeHead(404);
    }
    res.end();
  });
}
