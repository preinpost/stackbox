import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { keys } from "../api/client";
import { LogViewer } from "./log-viewer";
import { toast } from "./toast";

/** Minimal EventSource stand-in: the test drives error events by hand. */
class FakeEventSource {
  static CONNECTING = 0;
  static OPEN = 1;
  static CLOSED = 2;
  static instances: FakeEventSource[] = [];
  readyState = FakeEventSource.CONNECTING;
  onopen: (() => void) | null = null;
  onerror: (() => void) | null = null;
  constructor(readonly url: string) {
    FakeEventSource.instances.push(this);
  }
  addEventListener() {}
  close() {
    this.readyState = FakeEventSource.CLOSED;
  }
}

describe("LogViewer closed stream", () => {
  beforeEach(() => {
    FakeEventSource.instances = [];
    vi.stubGlobal("EventSource", FakeEventSource);
  });
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it("shows 연결 끊김 with a reconnect button, and reopens the stream on click", async () => {
    const client = new QueryClient();
    client.setQueryData(keys.logs("stackbox-render"), []);
    render(
      <QueryClientProvider client={client}>
        <LogViewer id="stackbox-render" />
      </QueryClientProvider>,
    );
    expect(FakeEventSource.instances).toHaveLength(1);
    const first = FakeEventSource.instances[0];

    act(() => {
      first.readyState = FakeEventSource.CLOSED;
      first.onerror?.();
    });

    expect(screen.getByText("연결 끊김")).toBeTruthy();
    expect(screen.queryByText("재연결 중")).toBeNull();
    const button = screen.getByRole("button", { name: /다시 연결/ });

    await userEvent.click(button);

    expect(FakeEventSource.instances).toHaveLength(2);
    expect(FakeEventSource.instances[1].url).toBe(first.url);
    expect(screen.getByText("연결 중")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /다시 연결/ })).toBeNull();
  });

  const entries = [
    { id: 1, message: "starting", timestamp: 1, job_id: "j", phase: "init" },
    { id: 2, message: "ERROR: boom", timestamp: 2, job_id: "j", phase: null },
    { id: 3, message: "WARNING: slow", timestamp: 3, job_id: "j", phase: null },
  ];
  function renderWith(data = entries) {
    const client = new QueryClient();
    client.setQueryData(keys.logs("sb"), data);
    render(
      <QueryClientProvider client={client}>
        <LogViewer id="sb" />
      </QueryClientProvider>,
    );
  }

  it("filters by level and search, and resets from the empty state", async () => {
    renderWith();
    expect(screen.getByRole("log")).toBeTruthy();
    expect(document.querySelectorAll(".sev-error")).toHaveLength(1);
    expect(document.querySelectorAll(".sev-warn")).toHaveLength(1);
    await userEvent.click(screen.getByRole("button", { name: /^오류/ }));
    expect(screen.queryByText("starting")).toBeNull();
    expect(screen.getByText(/boom/)).toBeTruthy();
    await userEvent.type(screen.getByRole("searchbox"), "zzz");
    expect(screen.getByText("조건에 맞는 로그가 없습니다.")).toBeTruthy();
    await userEvent.click(screen.getByRole("button", { name: "필터 초기화" }));
    expect(screen.getByText("starting")).toBeTruthy();
  });

  it("shows 맨 아래로 only after follow is switched off", async () => {
    renderWith();
    expect(screen.queryByRole("button", { name: /맨 아래로/ })).toBeNull();
    const toggle = screen.getByRole("button", { name: "자동 스크롤" });
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    await userEvent.click(toggle);
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    await userEvent.click(screen.getByRole("button", { name: /맨 아래로/ }));
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    expect(screen.queryByRole("button", { name: /맨 아래로/ })).toBeNull();
  });

  it("copies lines with date and phase and reports through a toast", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    const success = vi.spyOn(toast, "success");
    renderWith();
    await userEvent.click(screen.getByRole("button", { name: "로그 복사" }));
    const text = writeText.mock.calls[0][0] as string;
    expect(text.split("\n")[0]).toMatch(
      /^\[\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\] \[init\] starting$/,
    );
    expect(success).toHaveBeenCalled();
  });
});
