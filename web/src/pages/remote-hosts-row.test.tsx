import { QueryClientProvider } from "@tanstack/react-query";
import { makeQueryClient } from "../test-utils";
import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { RemoteHostsPage } from "./remote-hosts";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

/** A row states either the host's status or that its runner is too old, never both. */
test("a host that needs a new runner shows that note instead of its status badge", async () => {
  const client = makeQueryClient();
  const artifact = {
    sha256: "a".repeat(64),
    os: "linux",
    arch: "x86_64",
    protocol: 1,
    build_id: "build-current",
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string) => {
      if (path.endsWith("/hosts"))
        return Response.json([
          {
            id: "stale-01",
            kind: "ssh",
            address: "10.0.0.5",
            port: 22,
            status: "ready",
            // No single-VM support: the runner predates it.
            agent: { artifact: { ...artifact, supports_single_vm: false } },
          },
          {
            id: "current-01",
            kind: "ssh",
            address: "10.0.0.6",
            port: 22,
            status: "ready",
            agent: { artifact: { ...artifact, supports_single_vm: true } },
          },
        ]);
      if (path.endsWith("/host")) return Response.json({ build_id: "x" });
      return Response.json([]);
    }),
  );
  render(
    <QueryClientProvider client={client}>
      <RemoteHostsPage />
    </QueryClientProvider>,
  );
  // The detail panel repeats the selected host's id, so read the rows from the list.
  const list = (await screen.findByLabelText("호스트 목록")) as HTMLElement;
  const row = async (id: string) =>
    (await within(list).findByText(id)).closest(
      "button.remote-host-row",
    ) as HTMLElement;
  const stale = await row("stale-01");
  const current = await row("current-01");

  expect(stale.textContent).toContain("실행기 업데이트 필요");
  expect(stale.querySelector(".status-badge")).toBeNull();

  expect(current.textContent).not.toContain("실행기 업데이트 필요");
  expect(current.querySelector(".status-badge")?.textContent).toContain(
    "Ready",
  );
  client.clear();
});

const hostFetch = (hosts: unknown[], fail = false) =>
  vi.fn(async (path: string) => {
    if (path.endsWith("/hosts"))
      return fail
        ? Response.json({ error: "boom" }, { status: 500 })
        : Response.json(hosts);
    if (path.endsWith("/host")) return Response.json({ build_id: "x" });
    return Response.json([]);
  });

test("each row's meter reflects its reserved/budget ratio", async () => {
  const cap = (reserved: number) => ({
    memory_reserved_mib: reserved,
    memory_budget_mib: 1000,
  });
  vi.stubGlobal(
    "fetch",
    hostFetch([
      {
        id: "a-01",
        kind: "ssh",
        address: "10.0.0.1",
        port: 22,
        status: "ready",
        capacity: cap(250),
      },
      {
        id: "b-01",
        kind: "ssh",
        address: "10.0.0.2",
        port: 22,
        status: "ready",
        capacity: cap(900),
      },
    ]),
  );
  const client = makeQueryClient();
  render(
    <QueryClientProvider client={client}>
      <RemoteHostsPage />
    </QueryClientProvider>,
  );
  const list = (await screen.findByLabelText("호스트 목록")) as HTMLElement;
  const a = await within(list).findByRole("meter", {
    name: "a-01 메모리 예약",
  });
  const b = await within(list).findByRole("meter", {
    name: "b-01 메모리 예약",
  });
  expect(a.getAttribute("aria-valuenow")).toBe("25");
  expect(b.getAttribute("aria-valuenow")).toBe("90");
  client.clear();
});

test("?host= selects that host, and a busy host explains its disabled actions", async () => {
  window.history.replaceState(null, "", "/?host=b-01");
  vi.stubGlobal(
    "fetch",
    hostFetch([
      {
        id: "a-01",
        kind: "ssh",
        address: "10.0.0.1",
        port: 22,
        status: "ready",
      },
      {
        id: "b-01",
        kind: "ssh",
        address: "10.0.0.2",
        port: 22,
        status: "preparing",
        active_job: "job-1",
      },
    ]),
  );
  const client = makeQueryClient();
  render(
    <QueryClientProvider client={client}>
      <RemoteHostsPage />
    </QueryClientProvider>,
  );
  expect(await screen.findByLabelText("b-01 호스트 상세")).toBeTruthy();
  expect(screen.getByText(/진행 중인 작업이 끝나면/)).toBeTruthy();
  expect(
    (screen.getByRole("button", { name: "SSH 점검" }) as HTMLButtonElement)
      .disabled,
  ).toBe(true);
  window.history.replaceState(null, "", "/");
  client.clear();
});

test("a failed host list names what failed and offers a retry", async () => {
  vi.stubGlobal("fetch", hostFetch([], true));
  const client = makeQueryClient({ retry: false });
  render(
    <QueryClientProvider client={client}>
      <RemoteHostsPage />
    </QueryClientProvider>,
  );
  expect(
    await screen.findByText("호스트 목록을 불러오지 못했습니다"),
  ).toBeTruthy();
  expect(screen.getByRole("button", { name: /다시 시도/ })).toBeTruthy();
  client.clear();
});
