import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { Radio, RotateCcw, SquareTerminal } from "lucide-react";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type { Stackbox } from "../api/client";
import { type ShellTarget, shellTargets } from "./shell-targets";
import { Button } from "./ui";

type Connection = "connecting" | "open" | "closed";
/** Why a closed session closed: the shell exited, the server reported a failure, or the link just dropped. */
export type EndReason = "exit" | "error" | "dropped";
export const endLabel: Record<EndReason, string> = {
  exit: "정상 종료",
  error: "오류 종료",
  dropped: "연결 끊김",
};

/** The tab a key moves to, or null when the key is not a tab-navigation key. Only enabled tabs count. */
export function nextTab(
  keys: string[],
  current: string,
  key: string,
): string | null {
  if (!keys.length) return null;
  const at = Math.max(0, keys.indexOf(current));
  if (key === "Home") return keys[0];
  if (key === "End") return keys.at(-1)!;
  if (key === "ArrowRight") return keys[(at + 1) % keys.length];
  if (key === "ArrowLeft") return keys[(at - 1 + keys.length) % keys.length];
  return null;
}
/** Text frames from stackboxd; terminal bytes arrive as binary frames. */
type Control = { type: "exit" } | { type: "error"; message: string };

export function shellUrl(
  location: Location,
  id: string,
  rows: number,
  cols: number,
  node?: string,
) {
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  const target = node ? `&node=${encodeURIComponent(node)}` : "";
  return `${scheme}//${location.host}/api/v1/stackboxes/${encodeURIComponent(id)}/shell?rows=${rows}&cols=${cols}${target}`;
}

export function parseControl(data: string): Control | null {
  try {
    const message = JSON.parse(data) as Control;
    if (message.type === "exit") return message;
    if (message.type === "error" && typeof message.message === "string")
      return message;
  } catch {
    // Not a control message.
  }
  return null;
}

/**
 * Login shells in the stackbox's VMs. A multi-node stackbox picks its VM from a tab bar; each opened
 * VM keeps its session while another is shown. `active` refits the terminal when its tab is shown again.
 */
export function StackboxTerminal({
  stackbox,
  active,
}: {
  stackbox: Stackbox;
  active: boolean;
}) {
  const targets = shellTargets(stackbox.nodes);
  const [selected, setSelected] = useState(
    () =>
      targets.find(({ node }) => node.status === "running")?.key ??
      targets[0]?.key ??
      "",
  );
  const [opened, setOpened] = useState(() => [selected]);
  const select = (key: string) => {
    setSelected(key);
    setOpened((keys) => (keys.includes(key) ? keys : [...keys, key]));
  };
  const tabs = useRef<Record<string, HTMLButtonElement | null>>({});
  const onTabKey = (event: KeyboardEvent) => {
    const enabled = targets
      .filter(({ node }) => node.status === "running")
      .map(({ key }) => key);
    const next = nextTab(enabled, selected, event.key);
    if (next === null) return;
    event.preventDefault();
    select(next);
    tabs.current[next]?.focus();
  };
  return (
    <section className="log-panel" aria-label="VM 셸">
      {targets.length > 1 && (
        <div
          className="terminal-nodes"
          role="tablist"
          aria-label="VM 선택"
          onKeyDown={onTabKey}
        >
          {targets.map(({ key, node }) => (
            <button
              key={key}
              ref={(el) => {
                tabs.current[key] = el;
              }}
              type="button"
              role="tab"
              tabIndex={key === selected ? 0 : -1}
              aria-selected={key === selected}
              className={`terminal-node ${key === selected ? "selected" : ""}`}
              disabled={node.status !== "running"}
              title={
                node.status === "running"
                  ? node.name
                  : `${node.name} · ${node.status}`
              }
              onClick={() => select(key)}
            >
              <span
                className={`terminal-node-dot ${node.status === "running" ? "live" : ""}`}
              />
              {key}
              {node.status !== "running" && (
                <small className="terminal-node-state">
                  {node.status === "stopped" ? "중지됨" : node.status}
                </small>
              )}
            </button>
          ))}
        </div>
      )}
      {opened.map((key) => {
        const target = targets.find((t) => t.key === key);
        return (
          target && (
            <div key={key} hidden={key !== selected}>
              <NodeShell
                stackbox={stackbox}
                target={target}
                active={active && key === selected}
              />
            </div>
          )
        );
      })}
    </section>
  );
}

function NodeShell({
  stackbox,
  target,
  active,
}: {
  stackbox: Stackbox;
  target: ShellTarget;
  active: boolean;
}) {
  const container = useRef<HTMLDivElement>(null);
  const fit = useRef<FitAddon | null>(null);
  const [connection, setConnection] = useState<Connection>("connecting");
  const [notice, setNotice] = useState("");
  const [reason, setReason] = useState<EndReason>("dropped");
  const [attempt, setAttempt] = useState(0);
  const vm = target.node;
  const node = target.key || undefined;
  useEffect(() => {
    const element = container.current;
    if (!element) return;
    // xterm paints on a canvas, so it needs the theme's colors as values, not variables.
    // The values are read again whenever the page theme swaps them.
    const token = (name: string, fallback: string) =>
      getComputedStyle(element).getPropertyValue(name).trim() || fallback;
    const terminalTheme = () => ({
      background: token("--code-bg", "#f3f5f0"),
      foreground: token("--ink-2", "#454e49"),
      cursor: token("--accent", "#0f7a53"),
      cursorAccent: token("--code-bg", "#f3f5f0"),
      selectionBackground: token("--selection", "#d6ebdf"),
    });
    const terminal = new Terminal({
      cursorBlink: true,
      fontFamily: getComputedStyle(element).fontFamily,
      fontSize: 13,
      lineHeight: 1.2,
      scrollback: 5000,
      theme: terminalTheme(),
    });
    const fitAddon = new FitAddon();
    terminal.loadAddon(fitAddon);
    terminal.open(element);
    fit.current = fitAddon;
    const refit = () => {
      // A hidden tab has no size to fit.
      if (element.offsetWidth) fitAddon.fit();
    };
    refit();
    setConnection("connecting");
    setNotice("");
    setReason("dropped");
    const socket = new WebSocket(
      shellUrl(window.location, stackbox.id, terminal.rows, terminal.cols, node),
    );
    socket.binaryType = "arraybuffer";
    let ended = false;
    // A remount (StrictMode, retry) must ignore the handlers of its own stale socket,
    // or the closed socket reports a disconnect after the new one is already open.
    let disposed = false;
    const send = (data: string | Uint8Array) => {
      if (socket.readyState === WebSocket.OPEN) socket.send(data);
    };
    socket.onopen = () => {
      if (disposed) return;
      setConnection("open");
      terminal.focus();
    };
    socket.onmessage = (event: MessageEvent<string | ArrayBuffer>) => {
      if (disposed) return;
      if (typeof event.data !== "string") {
        terminal.write(new Uint8Array(event.data));
        return;
      }
      const control = parseControl(event.data);
      if (!control) return;
      ended = true;
      setReason(control.type === "error" ? "error" : "exit");
      setNotice(
        control.type === "error" ? control.message : "셸이 종료되었습니다.",
      );
    };
    socket.onclose = () => {
      if (disposed) return;
      setConnection("closed");
      if (!ended)
        setNotice(
          "셸 연결이 끊어졌습니다. VM 상태를 확인한 뒤 다시 연결하세요.",
        );
    };
    const encoder = new TextEncoder();
    const subscriptions = [
      terminal.onData((data) => send(encoder.encode(data))),
      terminal.onBinary((data) =>
        send(Uint8Array.from(data, (c) => c.charCodeAt(0))),
      ),
      terminal.onResize(({ rows, cols }) =>
        send(JSON.stringify({ type: "resize", rows, cols })),
      ),
    ];
    const observer = new ResizeObserver(refit);
    observer.observe(element);
    // A theme switch only rewrites <html data-theme>; repaint the colors without a new session.
    const themeObserver = new MutationObserver(() => {
      terminal.options.theme = terminalTheme();
    });
    themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });
    return () => {
      disposed = true;
      observer.disconnect();
      themeObserver.disconnect();
      subscriptions.forEach((subscription) => subscription.dispose());
      socket.close();
      terminal.dispose();
      fit.current = null;
    };
  }, [stackbox.id, node, attempt]);
  useEffect(() => {
    if (active && container.current?.offsetWidth) fit.current?.fit();
  }, [active]);
  return (
    <>
      <div className="log-toolbar">
        <div className="flex items-center gap-2">
          <SquareTerminal size={16} />
          <strong>Shell</strong>
          <span className="terminal-vm">{vm.name}</span>
          <span
            className={`stream-status ${connection === "open" ? "live" : connection === "connecting" ? "" : connection === "closed" && reason === "exit" ? "ended" : reason === "error" ? "closed" : "reconnecting"}`}
            aria-live="polite"
          >
            <Radio size={14} />
            {connection === "open"
              ? "연결됨"
              : connection === "connecting"
                ? "연결 중"
                : endLabel[reason]}
          </span>
        </div>
        {connection === "closed" && (
          <Button
            variant="ghost"
            className="log-button"
            onClick={() => setAttempt((n) => n + 1)}
          >
            <RotateCcw size={15} />
            다시 연결
          </Button>
        )}
      </div>
      {notice && (
        <p role="status" className="log-note">
          {notice}
        </p>
      )}
      <div className="terminal-body" ref={container} />
      <div className="log-footer">
        <span>root 로그인 셸 · 페이지를 떠나면 셸도 종료됩니다</span>
      </div>
    </>
  );
}
