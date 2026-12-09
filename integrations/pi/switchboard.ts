// switchboard lifecycle reporting for Pi. Symlink into ~/.pi/agent/extensions/.
// Each event runs `switchboard-hook pi <event>` with a whitelisted JSON payload.
// @ts-nocheck

import { spawn } from "node:child_process";
import os from "node:os";
import path from "node:path";

const hook =
  process.env.SWITCHBOARD_HOOK || path.join(os.homedir(), ".local/bin/switchboard-hook");

function send(event: string, ctx: any, extra: Record<string, unknown> = {}): void {
  try {
    const payload: Record<string, unknown> = { cwd: process.cwd(), ...extra };
    const id = ctx?.sessionManager?.getSessionId?.();
    if (typeof id !== "string" || !id) return;
    payload.session_id = id;
    const child = spawn(hook, ["pi", event], { stdio: ["pipe", "ignore", "ignore"] });
    child.on("error", () => {});
    const timer = setTimeout(() => child.kill(), 2000);
    timer.unref?.();
    child.on("exit", () => clearTimeout(timer));
    child.stdin.on("error", () => {});
    child.stdin.end(JSON.stringify(payload));
  } catch {}
}

function count(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value > 0 ? Math.floor(value) : 0;
}

// A ':' in a usage id marks a subagent's usage, so a provider's own ':' is escaped.
function usage(message: any): Record<string, unknown> | undefined {
  const raw = message?.responseId || (message?.timestamp ? `pi-${message.timestamp}` : "");
  if (typeof raw !== "string" || !raw) return undefined;
  const id = raw.replaceAll(":", "%3A");
  const used = message.usage ?? {};
  const payload: Record<string, unknown> = {
    message_id: id,
    model: typeof message.model === "string" ? message.model : "",
    provider: typeof message.provider === "string" ? message.provider : "",
    input_tokens: count(used.input),
    output_tokens: count(used.output),
    cache_read_tokens: count(used.cacheRead),
    cache_write_tokens: count(used.cacheWrite),
  };
  const cost = used.cost?.total;
  if (typeof cost === "number" && Number.isFinite(cost) && cost >= 0) payload.cost_total = cost;
  return payload;
}

function identity(model: any): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (typeof model?.id === "string" && model.id) out.model = model.id;
  if (typeof model?.provider === "string" && model.provider) out.provider = model.provider;
  return out;
}

function name(ctx: any): Record<string, unknown> {
  try {
    const value = ctx?.sessionManager?.getSessionName?.();
    if (typeof value === "string" && value) return { session_name: value };
  } catch {}
  return {};
}

type Line = {
  id: string;
  label: string;
  begun?: number;
  start?: number;
  end?: number;
  hidden?: boolean;
  seen: number;
  reported: number;
  timer?: ReturnType<typeof setTimeout>;
};

const ACTIVITY_MS = 3_000;

function lines(id: string, args: any): Line[] {
  const steps = args?.tasks?.length ? args.tasks : args?.chain?.length ? args.chain : args?.agent ? [args] : [];
  const labels = steps.map((step: any) => label(step, steps.length > 1));
  return steps.map((_: unknown, i: number) => ({
    id: `${id}#${i}`,
    seen: 0,
    reported: 0,
    label: labels.indexOf(labels[i]) === labels.lastIndexOf(labels[i]) ? labels[i] : `${labels[i].slice(0, 120)} #${i + 1}`,
  }));
}

// One of several children adds a short task summary, so children of one agent type differ.
function label(step: any, several: boolean): string {
  const agent = typeof step?.agent === "string" && step.agent ? step.agent.slice(0, 64) : "subagent";
  const task = typeof step?.task === "string" ? step.task.replace(/\s+/g, " ").trim() : "";
  if (!several || !task) return agent;
  const summary = task.length > 48 ? `${task.slice(0, 47)}…` : task;
  return `${agent}: ${summary}`.slice(0, 128);
}

function finished(result: any): boolean {
  if (typeof result?.status === "string")
    return result.status === "completed" || result.status === "failed" || result.status === "aborted";
  return typeof result?.exitCode === "number" && result.exitCode !== -1;
}

// A child that failed before its first reply never started, so it gets no line.
function stillborn(result: any): boolean {
  if (!finished(result)) return false;
  const ok = result.status === "completed" || (result.status === undefined && result.exitCode === 0);
  const spoke = Array.isArray(result.messages) && result.messages.some((m: any) => m?.role === "assistant");
  return !ok && !spoke;
}

function sessionOf(result: any): string {
  const id = result?.sessionId;
  return typeof id === "string" && /^[A-Za-z0-9_-]{1,128}$/.test(id) ? id : "";
}

export default function (pi) {
  let interactive = false;
  let promptOpen = false;
  let blocked = 0;
  let failed = false;
  let failure = "";
  let lastCtx: any;

  function dialogs(ctx: any): void {
    const open = (promptOpen ? 1 : 0) + blocked;
    send(open > 0 ? "AttentionRaise" : "PermissionResolved", ctx, { tool_use_id: "pi-dialog" });
  }

  pi.on("session_start", (_event, ctx) => {
    interactive = ctx?.mode === "tui";
    promptOpen = false;
    blocked = 0;
    failed = false;
    lastCtx = ctx;
    if (!interactive) return;
    send("SessionStart", ctx, { ...name(ctx), ...identity(ctx?.model) });
    if (ctx?.isIdle?.() === false) send("RunStart", ctx);
  });

  pi.on("session_shutdown", (_event, ctx) => {
    if (interactive) send("SessionEnd", ctx);
  });

  pi.on("session_info_changed", (event, ctx) => {
    if (!interactive || typeof event?.name !== "string" || !event.name) return;
    send("SessionStart", ctx, { session_name: event.name });
  });

  pi.on("model_select", (event, ctx) => {
    if (!interactive) return;
    send("SessionStart", ctx, identity(event?.model));
  });

  pi.on("agent_start", (_event, ctx) => {
    if (!interactive) return;
    lastCtx = ctx;
    failed = false;
    send("RunStart", ctx);
  });

  pi.on("message_end", (event, ctx) => {
    if (event?.message?.role !== "assistant") return;
    failed = event.message.stopReason === "error";
    failure = failed ? String(event.message.errorMessage ?? "").slice(0, 512) : "";
    if (!interactive) return;
    const payload = usage(event.message);
    if (payload) send("Usage", ctx, payload);
  });

  pi.on("agent_settled", (_event, ctx) => {
    if (!interactive || ctx?.isIdle?.() === false) return;
    send(failed ? "RunFailed" : "RunEnd", ctx, failed && failure ? { error_message: failure } : {});
    failed = false;
    failure = "";
  });

  type Call = { chain: boolean; lines: Line[]; ctx: any; start: number };
  const calls = new Map<string, Call>();
  let heartbeat: ReturnType<typeof setInterval> | undefined;

  function report(line: Line, ctx: any, now: number): void {
    line.reported = now;
    send("ChildObserved", ctx, {
      agent_id: line.id,
      label: line.label,
      start: line.start,
      last_activity: line.end ?? now,
      ...(line.end !== undefined ? { end: line.end } : {}),
      blocking: true,
    });
  }

  function open(line: Line, ctx: any, now: number): boolean {
    if (line.start !== undefined) return false;
    line.start = line.begun ?? now;
    report(line, ctx, now);
    return true;
  }

  function close(line: Line, ctx: any, now: number): void {
    if (line.start === undefined || line.end !== undefined) return;
    line.end = now;
    if (line.timer) clearTimeout(line.timer);
    line.timer = undefined;
    report(line, ctx, now);
  }

  function touch(line: Line, ctx: any, now: number): void {
    if (line.end !== undefined || line.timer) return;
    const wait = line.reported + ACTIVITY_MS - now;
    if (wait <= 0) return report(line, ctx, now);
    line.timer = setTimeout(() => {
      line.timer = undefined;
      if (line.end === undefined) report(line, ctx, Date.now());
    }, wait);
    line.timer.unref?.();
  }

  // Usage ids are "{agent_id}:{id}", so the board keeps the child's model off the parent.
  function take(line: Line, result: any, ctx: any): boolean {
    const messages = Array.isArray(result?.messages) ? result.messages : [];
    if (line.start === undefined || messages.length <= line.seen) return false;
    for (const message of messages.slice(line.seen)) {
      if (message?.role !== "assistant") continue;
      const payload = usage(message);
      if (payload) send("Usage", ctx, { ...payload, message_id: `${line.id}:${payload.message_id}` });
    }
    line.seen = messages.length;
    return true;
  }

  function beat(): void {
    const now = Date.now();
    for (const call of calls.values())
      for (const line of call.lines) if (line.start !== undefined && line.end === undefined) report(line, call.ctx, now);
  }

  pi.on("tool_execution_start", (event, ctx) => {
    if (!interactive || event?.toolName !== "subagent") return;
    const call = {
      chain: Boolean(event.args?.chain?.length),
      lines: lines(event.toolCallId, event.args),
      ctx,
      start: Date.now(),
    };
    if (!call.lines.length) return;
    calls.set(event.toolCallId, call);
    if (!heartbeat) {
      heartbeat = setInterval(beat, 60_000);
      heartbeat.unref?.();
    }
  });

  // A child closes on a final status, or on a numeric exitCode other than -1 from older extensions.
  function update(call: Call, results: unknown, ctx: any, now: number): void {
    if (!Array.isArray(results)) return;
    if (call.chain)
      for (let i = 0; i < results.length - 1 && i < call.lines.length; i++) close(call.lines[i], ctx, now);
    results.forEach((result: any, i: number) => {
      const line = call.lines[i];
      if (!line || line.hidden || !result || result.status === "pending") return;
      const done = finished(result);
      if (done && line.start === undefined && stillborn(result)) {
        line.hidden = true;
        return;
      }
      const session = sessionOf(result);
      // A child seen only once it finished started no later than its call or the previous step.
      line.begun ??= done ? (call.chain && i > 0 ? (call.lines[i - 1].end ?? now) : call.start) : now;
      // The child's session id names its saved session, so wait for it or for a first message.
      if (line.start === undefined && session) line.id = session;
      const known = Boolean(session) || (Array.isArray(result.messages) && result.messages.length > 0);
      const opened = (known || done) && open(line, ctx, now);
      if (take(line, result, ctx) && !done && !opened) touch(line, ctx, now);
      if (done) close(line, ctx, now);
    });
  }

  pi.on("tool_execution_update", (event, ctx) => {
    const call = calls.get(event?.toolCallId);
    if (!call) return;
    update(call, event?.partialResult?.details?.results, ctx, Date.now());
  });

  pi.on("tool_execution_end", (event, ctx) => {
    const call = calls.get(event?.toolCallId);
    if (!call) return;
    calls.delete(event.toolCallId);
    const now = Date.now();
    const results = event?.result?.details?.results;
    update(call, results, ctx, now);
    // With no results at all, a call shows what it ran: every parallel child, or a chain's first step.
    call.lines.forEach((line, i) => {
      if (line.hidden) return;
      if (!Array.isArray(results) && (!call.chain || i === 0)) line.begun ??= call.start;
      if (line.begun !== undefined) open(line, ctx, now);
      close(line, ctx, now);
    });
    if (!calls.size && heartbeat) {
      clearInterval(heartbeat);
      heartbeat = undefined;
    }
  });

  pi.on("ui_prompt_start", (_event, ctx) => {
    if (!interactive) return;
    promptOpen = true;
    dialogs(ctx);
  });

  pi.on("ui_prompt_end", (_event, ctx) => {
    if (!interactive) return;
    promptOpen = false;
    dialogs(ctx);
  });

  pi.events?.on?.("herdr:blocked", (data) => {
    if (!interactive) return;
    blocked = data?.active ? blocked + 1 : Math.max(0, blocked - 1);
    dialogs(lastCtx);
  });
}
