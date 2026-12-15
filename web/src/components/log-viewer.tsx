import {
  useQuery,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import {
  ArrowDownToLine,
  Check,
  Copy,
  Radio,
  RefreshCw,
  Search,
  Terminal,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { keys, logsQuery, type LogEntry } from "../api/client";
import { toast } from "./toast";
import { Button, ErrorNotice, Loading } from "./ui";

export type LogSeverity = "error" | "warn" | null;
const errorPattern = /\b(ERROR|FATAL|CRITICAL|FAILED)\b|Traceback/;
const warnPattern = /\b(WARN|WARNING)\b/;
/** Classifies a log line by the level words it carries; errors win over warnings. */
export function logSeverity(message: string): LogSeverity {
  if (errorPattern.test(message)) return "error";
  if (warnPattern.test(message)) return "warn";
  return null;
}

const pad = (n: number) => String(n).padStart(2, "0");
/** `2026-12-15 09:03:07` in local time, for copied logs that outlive the day. */
export function formatLogStamp(timestamp: number) {
  const d = new Date(timestamp * 1000);
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
}
/** One line of copied text: date, time, [phase], message. */
export function formatLogLine(entry: LogEntry) {
  const phase = entry.phase ? ` [${entry.phase}]` : "";
  return `[${formatLogStamp(entry.timestamp)}]${phase} ${entry.message.trimEnd()}`;
}

/** One log line: the time in a fixed column, then the phase and the message. */
export function LogLines({ entries }: { entries: LogEntry[] }) {
  return (
    <div className="log-lines">
      {entries.map((entry) => (
        <div
          className={`log-entry ${logSeverity(entry.message) ? `sev-${logSeverity(entry.message)}` : ""}`}
          key={entry.id}
        >
          <span className="log-time">
            {new Date(entry.timestamp * 1000).toLocaleTimeString("en-GB", {
              hour12: false,
            })}
          </span>
          <span className="log-message">
            {entry.phase && <span className="log-phase">[{entry.phase}] </span>}
            {entry.message}
          </span>
        </div>
      ))}
    </div>
  );
}
export function mergeLogs(
  existing: LogEntry[],
  incoming: LogEntry[],
): LogEntry[] {
  const merged = new Map(existing.map((entry) => [entry.id, entry]));
  for (const entry of incoming) merged.set(entry.id, entry);
  return [...merged.values()].sort((a, b) => a.id - b.id).slice(-1000);
}

/** "closed": the browser gave up retrying, so only an explicit reconnect reopens the stream. */
type StreamConnection = "connecting" | "live" | "reconnecting" | "closed";
type LogStreamState = { connection: StreamConnection; gap: boolean };

/** The panels showing one stackbox's logs share its one EventSource, so a tab switch never doubles it. */
interface LogStream {
  source: EventSource;
  state: LogStreamState;
  listeners: Set<(state: LogStreamState) => void>;
}
const logStreams = new Map<string, LogStream>();

function setStreamState(stream: LogStream, patch: Partial<LogStreamState>) {
  stream.state = { ...stream.state, ...patch };
  for (const listener of stream.listeners) listener(stream.state);
}

function openLogStream(id: string, client: QueryClient): LogStream {
  const stream: LogStream = {
    source: null as unknown as EventSource,
    state: { connection: "connecting", gap: false },
    listeners: new Set(),
  };
  logStreams.set(id, stream);
  attachSource(id, client, stream);
  return stream;
}

/** Opens a new EventSource for the stream, resuming after the last cached event. */
function attachSource(id: string, client: QueryClient, stream: LogStream) {
  const tail = client.getQueryData<LogEntry[]>(keys.logs(id)) ?? [];
  const lastId = tail.at(-1)?.id ?? 0;
  const source = new EventSource(
    `/api/v1/stackboxes/${encodeURIComponent(id)}/logs/stream?after=${lastId}`,
  );
  stream.source = source;
  source.onopen = () => setStreamState(stream, { connection: "live" });
  source.onerror = () =>
    setStreamState(stream, {
      connection:
        source.readyState === EventSource.CLOSED ? "closed" : "reconnecting",
    });
  source.addEventListener("gap", () => setStreamState(stream, { gap: true }));
  source.addEventListener("log", (event) => {
    try {
      const entry = JSON.parse(
        (event as MessageEvent<string>).data,
      ) as LogEntry;
      if (typeof entry.id !== "number" || typeof entry.message !== "string")
        return;
      client.setQueryData<LogEntry[]>(keys.logs(id), (previous = []) =>
        mergeLogs(previous, [entry]),
      );
    } catch {
      setStreamState(stream, { connection: "reconnecting" });
    }
  });
}

/** Replaces a stream the browser gave up on with a fresh connection. */
export function reconnectLogStream(id: string, client: QueryClient) {
  const stream = logStreams.get(id);
  if (!stream) return;
  stream.source.close();
  attachSource(id, client, stream);
  setStreamState(stream, { connection: "connecting", gap: false });
}

export function subscribeLogStream(
  id: string,
  client: QueryClient,
  listener: (state: LogStreamState) => void,
): () => void {
  const stream = logStreams.get(id) ?? openLogStream(id, client);
  stream.listeners.add(listener);
  listener(stream.state);
  return () => {
    stream.listeners.delete(listener);
    if (stream.listeners.size === 0) {
      stream.source.close();
      logStreams.delete(id);
    }
  };
}

/** Follows a stackbox's log stream, opening the one shared connection when `enabled`.
 * The overview tail enables it only while a job runs; the logs tab always does. */
export function useLogStream(
  id: string,
  enabled = true,
): LogStreamState & { reconnect: () => void } {
  const client = useQueryClient();
  const [state, setState] = useState<LogStreamState>({
    connection: "connecting",
    gap: false,
  });
  useEffect(() => {
    if (!enabled) return;
    return subscribeLogStream(id, client, setState);
  }, [id, enabled, client]);
  return { ...state, reconnect: () => reconnectLogStream(id, client) };
}

type LevelFilter = "all" | "error" | "warn";
const connectionLabel: Record<StreamConnection, string> = {
  live: "실시간",
  connecting: "연결 중",
  reconnecting: "재연결 중",
  closed: "연결 끊김",
};

export function LogViewer({ id }: { id: string }) {
  const logs = useQuery(logsQuery(id));
  const { connection, gap, reconnect } = useLogStream(id, logs.isSuccess);
  const [follow, setFollow] = useState(true);
  const [wrap, setWrap] = useState(true);
  const [search, setSearch] = useState("");
  const [level, setLevel] = useState<LevelFilter>("all");
  const [copied, setCopied] = useState(false);
  const end = useRef<HTMLDivElement>(null);
  const viewer = useRef<HTMLDivElement>(null);
  const copyTimeout = useRef<ReturnType<typeof setTimeout> | undefined>(
    undefined,
  );
  useEffect(() => () => clearTimeout(copyTimeout.current), []);
  const all = logs.data ?? [];
  const counts = {
    error: all.filter((l) => logSeverity(l.message) === "error").length,
    warn: all.filter((l) => logSeverity(l.message) === "warn").length,
  };
  const needle = search.trim().toLowerCase();
  const visible = all.filter(
    (l) =>
      (level === "all" || logSeverity(l.message) === level) &&
      (!needle ||
        `${l.phase ?? ""} ${l.message}`.toLowerCase().includes(needle)),
  );
  const filtering = level !== "all" || needle !== "";
  useEffect(() => {
    if (follow && viewer.current)
      viewer.current.scrollTop = viewer.current.scrollHeight;
  }, [logs.data, follow, level, needle]);
  async function copy() {
    try {
      await navigator.clipboard.writeText(visible.map(formatLogLine).join("\n"));
      setCopied(true);
      toast.success(`로그 ${visible.length}줄을 복사했습니다.`);
      clearTimeout(copyTimeout.current);
      copyTimeout.current = setTimeout(() => setCopied(false), 2000);
    } catch {
      toast.error("복사 권한이 없습니다. 로그를 선택해 복사하세요.");
    }
  }
  const levels: { key: LevelFilter; label: string; count: number }[] = [
    { key: "all", label: "전체", count: all.length },
    { key: "error", label: "오류", count: counts.error },
    { key: "warn", label: "경고", count: counts.warn },
  ];
  return (
    <section className="log-panel" aria-label="실시간 배포 로그">
      <div className="log-toolbar">
        <div className="flex items-center gap-2">
          <Terminal size={16} />
          <strong>작업 로그</strong>
          <span
            className={`stream-status ${connection}`}
            role="status"
            aria-live="polite"
          >
            <Radio size={14} />
            {connectionLabel[connection]}
          </span>
        </div>
        <div className="flex items-center gap-1">
          {connection === "closed" && (
            <Button variant="ghost" className="log-button" onClick={reconnect}>
              <RefreshCw size={15} />
              다시 연결
            </Button>
          )}
          <Button
            variant="ghost"
            className="log-button"
            onClick={() => setFollow(!follow)}
            aria-pressed={follow}
            aria-label="자동 스크롤"
          >
            자동 스크롤
            <span className="log-toggle-state" aria-hidden="true">
              {follow ? "켜짐" : "꺼짐"}
            </span>
          </Button>
          <Button
            variant="ghost"
            className="log-button"
            aria-pressed={wrap}
            aria-label="줄 바꿈"
            onClick={() => setWrap(!wrap)}
          >
            줄 바꿈
            <span className="log-toggle-state" aria-hidden="true">
              {wrap ? "켜짐" : "꺼짐"}
            </span>
          </Button>
          <Button
            variant="ghost"
            className="log-button"
            aria-label={copied ? "로그 복사 완료" : "로그 복사"}
            onClick={() => {
              void copy();
            }}
          >
            {copied ? <Check size={16} /> : <Copy size={16} />}
          </Button>
        </div>
      </div>
      <div className="log-filterbar">
        <label className="log-search">
          <Search size={14} aria-hidden="true" />
          <input
            type="search"
            value={search}
            placeholder="로그 검색"
            aria-label="로그 검색"
            onChange={(event) => setSearch(event.target.value)}
          />
        </label>
        <div className="filter-chips" role="group" aria-label="로그 수준 필터">
          {levels.map(({ key, label, count }) => (
            <button
              key={key}
              type="button"
              className="filter-chip"
              aria-pressed={level === key}
              onClick={() => setLevel(key)}
            >
              {label}
              <span className="chip-count">{count}</span>
            </button>
          ))}
        </div>
      </div>
      {gap && (
        <div className="log-note">
          이전 로그의 보관 범위가 지나 최근 1,000개 이벤트부터 표시합니다.
        </div>
      )}
      <div
        className={`log-body ${wrap ? "" : "nowrap"}`}
        ref={viewer}
        tabIndex={0}
        role="log"
        aria-label="로그 출력"
        onScroll={() => {
          const el = viewer.current;
          if (el && el.scrollHeight - el.scrollTop - el.clientHeight > 80)
            setFollow(false);
        }}
      >
        {logs.isPending ? (
          <Loading label="로그 연결 중" />
        ) : logs.error ? (
          <ErrorNotice
            error={logs.error}
            retry={() => {
              void logs.refetch();
            }}
          />
        ) : !all.length ? (
          <div className="log-empty">
            <Terminal size={24} />
            <p>아직 기록된 로그가 없습니다.</p>
            <span>작업을 시작하면 출력이 여기에 표시됩니다.</span>
          </div>
        ) : !visible.length ? (
          <div className="log-empty">
            <Search size={24} />
            <p>조건에 맞는 로그가 없습니다.</p>
            <Button
              variant="ghost"
              className="log-button"
              onClick={() => {
                setSearch("");
                setLevel("all");
              }}
            >
              필터 초기화
            </Button>
          </div>
        ) : (
          <LogLines entries={visible} />
        )}
        <div ref={end} />
      </div>
      <div className="log-footer">
        <span>
          {filtering
            ? `${visible.length} / ${all.length} events`
            : `${all.length} events`}{" "}
          · 최근 1,000개 보관
        </span>
        {!follow && (
          <button type="button" onClick={() => setFollow(true)}>
            <ArrowDownToLine size={14} />맨 아래로
          </button>
        )}
      </div>
    </section>
  );
}
