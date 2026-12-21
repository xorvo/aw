// Pi extension that forwards agent lifecycle events to `aw hook` so they
// surface in `aw dash`. Auto-loaded from `~/.pi/agent/extensions/aw-dash/`.
//
// Pi's loader expects a default-exported factory function and runs `.ts`
// directly via jiti — no compile step.

import { execFile, spawn } from "node:child_process";

type AwEvent = "session_start" | "agent_start" | "agent_end" | "input";

type Context = { sessionManager?: { getSessionFile?: () => string | undefined } };

function fire(event: AwEvent, ctx?: Context, args: string[] = []): void {
  // Detached + unref so pi never waits on us. Failures are silent —
  // a missed event is far better than a broken pi session.
  const child = spawn(
    "aw",
    ["hook", "--agent", "pi", "--event", event, ...args],
    { stdio: ["pipe", "ignore", "ignore"], detached: true, env: process.env },
  );
  child.on("error", () => {});
  child.stdin.on("error", () => {});
  // Use the full file path accepted by pi --session, including for sessions
  // outside the default directory. Ephemeral sessions have no resume target.
  child.stdin.end(JSON.stringify({ session_id: ctx?.sessionManager?.getSessionFile?.() }));
  child.unref();
}

// `pi` is the runtime API object handed to extensions. Typed as `any` so the
// extension compiles without the pi types installed.
type PiApi = {
  on: (event: string, handler: (event?: any, ctx?: any) => void) => void;
};

export default function (pi: PiApi): void {
  pi.on("before_agent_start", async (event, ctx) => {
    // Append to Pi's prompt for this turn only. Bound the wait even if
    // the terminal server is unavailable.
    const session_id = ctx?.sessionManager?.getSessionFile?.() ?? ctx?.sessionManager?.getSessionId?.();
    if (!session_id || !event?.systemPrompt) return;
    const text = await new Promise<string>((resolve) => {
      const child = execFile("aw", ["hook", "--agent", "pi", "--event", "before_agent_start"],
        { timeout: 2000 }, (err, out) => resolve(err ? "" : out.trim()));
      child.stdin?.on("error", () => {});
      child.stdin?.end(JSON.stringify({ session_id, cwd: ctx.cwd ?? process.cwd() }));
    });
    if (text) return { systemPrompt: event.systemPrompt + "\n\n" + text };
  });
  pi.on("session_start", (_, ctx) => fire("session_start", ctx));
  pi.on("agent_start", (_, ctx) => fire("agent_start", ctx));
  pi.on("agent_end", (_, ctx) => fire("agent_end", ctx));
  pi.on("input", (event?: { text?: string }, ctx?: Context) => {
    fire("input", ctx, event?.text ? ["--prompt", event.text] : []);
  });
}
