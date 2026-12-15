import { QueryClientProvider } from "@tanstack/react-query";
import { makeQueryClient } from "../test-utils";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { Stackbox } from "../api/client";
import { StackboxesPage } from "./stackboxes";

vi.mock("@tanstack/react-router", () => ({
  Link: ({ children }: { children: React.ReactNode }) => <a>{children}</a>,
}));
afterEach(() => {
  cleanup();
  window.history.replaceState(null, "", "/");
  vi.unstubAllGlobals();
});

const plan = (release?: string): Stackbox["plan"] => ({
  components: ["keystone"],
  ...(release ? { release } : {}),
  memory_mib: 3072,
  disk_mib: 20480,
  warnings: [],
  nodes: [],
});
const stackboxes: Stackbox[] = [
  {
    id: "current",
    status: "ready",
    created_at: 0,
    updated_at: 0,
    plan: plan("2024.1"),
    openstack: {
      release: "2024.1",
      series: "2024.1",
      codename: "Caracal",
      eol: false,
      supported: true,
    },
    nodes: [],
  },
  {
    id: "zed-stackbox",
    status: "ready",
    created_at: 0,
    updated_at: 0,
    plan: plan("2022.2"),
    openstack: {
      release: "2022.2",
      series: "zed",
      codename: "Zed",
      eol: true,
      supported: false,
    },
    nodes: [],
  },
  {
    id: "no-images",
    status: "created",
    created_at: 0,
    updated_at: 0,
    plan: plan("2023.1"),
    openstack: {
      release: "2023.1",
      series: "2023.1",
      codename: "Antelope",
      eol: false,
      supported: false,
    },
    nodes: [],
  },
  // A stackbox recorded before plans kept their release.
  {
    id: "unrecorded",
    status: "created",
    created_at: 0,
    updated_at: 0,
    plan: plan(),
    nodes: [],
  },
];

test("shows each stackbox's OpenStack release in its own column, flagged outside support", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string) => {
      if (path.endsWith("/stackboxes")) return Response.json(stackboxes);
      if (path.endsWith("/hosts")) return Response.json([]);
      if (path.endsWith("/jobs")) return Response.json([]);
      throw new Error(`unexpected request ${path}`);
    }),
  );
  const client = makeQueryClient();
  render(
    <QueryClientProvider client={client}>
      <StackboxesPage />
    </QueryClientProvider>,
  );
  await screen.findByRole("table");
  const row = (id: string) => {
    const found = screen
      .getAllByRole("row")
      .find((tr) => tr.textContent?.includes(id));
    if (!found) throw new Error(`no row for ${id}`);
    return found;
  };
  expect(screen.getByRole("columnheader", { name: "OpenStack" })).toBeTruthy();
  // Every release shows the series code name beside its number.
  expect(row("current").textContent).toContain("OpenStack 2024.1 (Caracal)");
  expect(row("current").querySelector(".release-flag")).toBeNull();
  // Zed names the images and the release notes of 2022.2, which is end of life.
  expect(row("zed-stackbox").textContent).toContain("OpenStack 2022.2 (Zed)");
  expect(row("zed-stackbox").querySelector(".release-flag")?.textContent).toBe(
    "EOL",
  );
  // 2023.1 has no images at all, so it is simply outside the supported range.
  expect(row("no-images").querySelector(".release-flag")?.textContent).toBe(
    "지원 범위 밖",
  );
  // A stackbox that kept no release says so rather than guessing one.
  expect(row("unrecorded").textContent).toContain("릴리스 미기록");
  client.clear();
});

function renderList(data: Stackbox[] = stackboxes) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string) => {
      if (path.endsWith("/stackboxes")) return Response.json(data);
      if (path.endsWith("/hosts")) return Response.json([]);
      if (path.endsWith("/jobs")) return Response.json([]);
      throw new Error(`unexpected request ${path}`);
    }),
  );
  const client = makeQueryClient();
  render(
    <QueryClientProvider client={client}>
      <StackboxesPage />
    </QueryClientProvider>,
  );
  return client;
}
const bodyRows = () => screen.getAllByRole("row").slice(1);
const withHost: Stackbox[] = [
  { ...stackboxes[0], id: "alpha", host_id: "edge-host-9", owner: "kim" },
  {
    ...stackboxes[1],
    id: "beta",
    plan: { ...plan("2022.2")!, components: ["keystone", "glance"] },
  },
  { ...stackboxes[2], id: "gamma", status: "failed" },
];

test("searches host, release and service names as well as id and owner", async () => {
  const client = renderList(withHost);
  await screen.findByRole("table");
  const search = screen.getByRole("textbox", { name: "Stackbox 검색" });
  fireEvent.change(search, { target: { value: "edge-host" } });
  expect(bodyRows().map((r) => r.textContent).join()).toContain("alpha");
  expect(bodyRows()).toHaveLength(1);
  fireEvent.change(search, { target: { value: "2022.2" } });
  expect(bodyRows()).toHaveLength(1);
  expect(bodyRows()[0].textContent).toContain("beta");
  fireEvent.change(search, { target: { value: "glance" } });
  expect(bodyRows()).toHaveLength(1);
  expect(bodyRows()[0].textContent).toContain("beta");
  fireEvent.change(search, { target: { value: "kim" } });
  expect(bodyRows()[0].textContent).toContain("alpha");
  client.clear();
});

test("sortable headers expose aria-sort and flip on click", async () => {
  const client = renderList(withHost);
  await screen.findByRole("table");
  expect(
    screen.getByRole("columnheader", { name: /생성/ }).getAttribute("aria-sort"),
  ).toBe("descending");
  const id = screen.getByRole("columnheader", { name: /Stackbox/ });
  expect(id.getAttribute("aria-sort")).toBe("none");
  fireEvent.click(within(id).getByRole("button"));
  expect(id.getAttribute("aria-sort")).toBe("ascending");
  fireEvent.click(within(id).getByRole("button"));
  expect(id.getAttribute("aria-sort")).toBe("descending");
  expect(
    screen.getByRole("columnheader", { name: /생성/ }).getAttribute("aria-sort"),
  ).toBe("none");
  expect(window.location.search).toContain("sort=id");
  expect(window.location.search).toContain("dir=desc");
  client.clear();
});

test("status chips show counts and the summary cards filter by status", async () => {
  const client = renderList(withHost);
  await screen.findByRole("table");
  const group = screen.getByRole("group", { name: "Stackbox 상태 필터" });
  expect(within(group).getByRole("button", { name: "전체 3" })).toBeTruthy();
  expect(within(group).getByRole("button", { name: "Ready 2" })).toBeTruthy();
  expect(within(group).getByRole("button", { name: "실패 1" })).toBeTruthy();
  fireEvent.click(within(group).getByRole("button", { name: "실패 1" }));
  expect(bodyRows()).toHaveLength(1);
  expect(window.location.search).toBe("?status=failed");
  // The summary shortcut toggles the same filter.
  const readyCards = screen.getAllByRole("button", { name: /Ready 2/ });
  fireEvent.click(readyCards.find((b) => b.className.includes("metric-filter"))!);
  expect(bodyRows()).toHaveLength(2);
  fireEvent.click(screen.getByRole("button", { name: /실패·점검 1/ }));
  expect(bodyRows()).toHaveLength(1);
  expect(window.location.search).toBe("?status=attention");
  fireEvent.click(screen.getByRole("button", { name: /전체 stackbox/ }));
  expect(bodyRows()).toHaveLength(3);
  expect(window.location.search).toBe("");
  client.clear();
});

test("restores search, status and sort from the URL", async () => {
  window.history.replaceState(null, "", "/?q=beta&status=ready&sort=id&dir=asc");
  const client = renderList(withHost);
  await screen.findByRole("table");
  expect(
    (screen.getByRole("textbox", { name: "Stackbox 검색" }) as HTMLInputElement)
      .value,
  ).toBe("beta");
  expect(bodyRows()).toHaveLength(1);
  expect(
    screen.getByRole("columnheader", { name: /Stackbox/ }).getAttribute("aria-sort"),
  ).toBe("ascending");
  expect(window.location.search).toBe("?q=beta&status=ready&sort=id&dir=asc");
  client.clear();
});
