// switchboard lifecycle reporting for Pi. Symlink into ~/.pi/agent/extensions/.
// Each event runs `switchboard-hook pi <event>` with a whitelisted JSON payload.
// @ts-nocheck

import { spawn } from "node:child_process";
import os from "node:os";
import path from "node:path";

const hook =
  process.env.SWITCHBOARD_HOOK || path.join(os.homedir(), "Projects/switchboard/target/release/switchboard-hook");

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

function name(ctx: any): Record<string, unknown> {
  try {
    const value = ctx?.sessionManager?.getSessionName?.();
    if (typeof value === "string" && value) return { session_name: value };
  } catch {}
  return {};
}

export default function (pi) {
  let interactive = false;
  let promptOpen = false;
  let blocked = 0;
  let failed = false;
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
    send("SessionStart", ctx, name(ctx));
    if (ctx?.isIdle?.() === false) send("RunStart", ctx);
  });

  pi.on("session_shutdown", (_event, ctx) => {
    if (interactive) send("SessionEnd", ctx);
  });

  pi.on("session_info_changed", (event, ctx) => {
    if (!interactive || typeof event?.name !== "string" || !event.name) return;
    send("SessionStart", ctx, { session_name: event.name });
  });

  pi.on("agent_start", (_event, ctx) => {
    if (!interactive) return;
    lastCtx = ctx;
    failed = false;
    send("RunStart", ctx);
  });

  pi.on("message_end", (event) => {
    if (event?.message?.role === "assistant") failed = event.message.stopReason === "error";
  });

  pi.on("agent_settled", (_event, ctx) => {
    if (!interactive || ctx?.isIdle?.() === false) return;
    send(failed ? "RunFailed" : "RunEnd", ctx);
    failed = false;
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
