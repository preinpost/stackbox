import { QueryClientProvider } from "@tanstack/react-query";
import { makeQueryClient } from "../test-utils";
import {
  createMemoryHistory,
  createRootRoute,
  createRoute,
  createRouter,
  RouterProvider,
} from "@tanstack/react-router";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import { Shell, safeDecode } from "./shell";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

test("the sidebar brand shows the logo and name without a LOCAL badge", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json([])),
  );
  const client = makeQueryClient();
  const root = createRootRoute({ component: Shell });
  const index = createRoute({
    getParentRoute: () => root,
    path: "/",
    component: () => null,
  });
  const router = createRouter({
    routeTree: root.addChildren([index]),
    history: createMemoryHistory({ initialEntries: ["/"] }),
  });
  const { container } = render(
    <QueryClientProvider client={client}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  const brand = await screen.findByRole("link", { name: /stackbox/ });
  expect(brand.querySelector(".brand-mark")).toBeTruthy();
  expect(brand.querySelector(".brand-name")?.textContent).toBe("stackbox.");
  expect(container.querySelector(".version-tag")).toBeNull();
  expect(container.textContent).not.toContain("LOCAL");
  client.clear();
});

async function mount(path: string, fetchImpl?: () => Promise<Response>) {
  vi.stubGlobal(
    "fetch",
    vi.fn(fetchImpl ?? (async () => Response.json([]))),
  );
  const client = makeQueryClient();
  const root = createRootRoute({ component: Shell });
  const routes = ["/", "/hosts", "/snapshots", "/jobs", "/stackboxes/$id"].map(
    (p) =>
      createRoute({ getParentRoute: () => root, path: p, component: () => null }),
  );
  const router = createRouter({
    routeTree: root.addChildren(routes),
    history: createMemoryHistory({ initialEntries: [path] }),
  });
  const view = render(
    <QueryClientProvider client={client}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  await screen.findByRole("main");
  return { ...view, client, router };
}

test.each([
  ["/", "Stackboxes — stackbox"],
  ["/hosts", "Hosts — stackbox"],
  ["/snapshots", "Snapshots — stackbox"],
  ["/jobs", "Jobs — stackbox"],
  ["/stackboxes/dev-cloud", "dev-cloud — stackbox"],
  ["/stackboxes/a%20b", "a b — stackbox"],
])("document.title follows the route %s", async (path, title) => {
  const { client } = await mount(path);
  await waitFor(() => expect(document.title).toBe(title));
  client.clear();
});

test("document.title follows client-side navigation", async () => {
  const { client, router } = await mount("/");
  await act(() => router.navigate({ to: "/jobs" }));
  await waitFor(() => expect(document.title).toBe("Jobs — stackbox"));
  client.clear();
});

test("safeDecode keeps malformed escapes instead of throwing", async () => {
  expect(safeDecode("a%20b")).toBe("a b");
  expect(safeDecode("%E0%A4%A")).toBe("%E0%A4%A");
  const { client } = await mount("/stackboxes/bad%E0%A4%A");
  expect(
    screen.getByRole("navigation", { name: "현재 위치" }).textContent,
  ).toContain("bad%E0%A4%A");
  client.clear();
});

test("breadcrumb has no duplicate Workspace link and titles the long id", async () => {
  const id = "x".repeat(80);
  const { client } = await mount(`/stackboxes/${id}`);
  const nav = screen.getByRole("navigation", { name: "현재 위치" });
  expect(nav.textContent).not.toContain("Workspace");
  expect(nav.querySelectorAll('a[href="/"]')).toHaveLength(1);
  expect(nav.querySelector("strong")?.getAttribute("title")).toBe(id);
  client.clear();
});

test("main is a programmatic focus target for the skip link", async () => {
  const { client } = await mount("/");
  expect(screen.getByRole("main").getAttribute("tabindex")).toBe("-1");
  client.clear();
});

test("mobile drawer moves focus in, inerts the page, and restores focus", async () => {
  const user = userEvent.setup();
  const { client, container } = await mount("/");
  const toggle = screen.getByRole("button", { name: "메뉴 열기" });
  await user.click(toggle);
  const shade = container.querySelector(".sidebar-shade")!;
  expect(shade.getAttribute("tabindex")).toBe("-1");
  expect(container.querySelector(".main-layout")?.hasAttribute("inert")).toBe(
    true,
  );
  const sidebar = container.querySelector("#workspace-navigation")!;
  expect(sidebar.contains(document.activeElement)).toBe(true);
  await user.keyboard("{Escape}");
  expect(container.querySelector(".main-layout")?.hasAttribute("inert")).toBe(
    false,
  );
  expect(container.querySelector(".sidebar-shade")).toBeNull();
  expect(document.activeElement).toBe(
    screen.getByRole("button", { name: "메뉴 열기" }),
  );
  // Escape while closed must not steal focus.
  (document.activeElement as HTMLElement).blur();
  await user.keyboard("{Escape}");
  expect(document.activeElement).not.toBe(
    screen.getByRole("button", { name: "메뉴 열기" }),
  );
  client.clear();
});

test("clicking the shade closes the drawer and restores focus to the toggle", async () => {
  const user = userEvent.setup();
  const { client, container } = await mount("/");
  await user.click(screen.getByRole("button", { name: "메뉴 열기" }));
  await user.click(container.querySelector(".sidebar-shade")!);
  expect(document.activeElement).toBe(
    screen.getByRole("button", { name: "메뉴 열기" }),
  );
  client.clear();
});

test("the drawer has its own close button that restores focus to the toggle", async () => {
  const user = userEvent.setup();
  const { client, container } = await mount("/");
  await user.click(screen.getByRole("button", { name: "메뉴 열기" }));
  const close = container
    .querySelector("#workspace-navigation")!
    .querySelector<HTMLButtonElement>(".sidebar-close")!;
  expect(close.getAttribute("type")).toBe("button");
  expect(close.getAttribute("aria-label")).toBe("메뉴 닫기");
  await user.click(close);
  expect(container.querySelector(".main-layout")?.hasAttribute("inert")).toBe(
    false,
  );
  expect(container.querySelector(".sidebar-shade")).toBeNull();
  expect(document.activeElement).toBe(
    screen.getByRole("button", { name: "메뉴 열기" }),
  );
  client.clear();
});

test("host mini card offers a retry when hosts fail to load", async () => {
  const user = userEvent.setup();
  const fetchMock = vi.fn(async () => Response.json({ error: "down" }, { status: 400 }));
  const { client } = await mount("/", fetchMock);
  const retry = await screen.findByRole("button", { name: "호스트 다시 불러오기" });
  expect(screen.getByText("연결 확인 필요")).toBeTruthy();
  const before = fetchMock.mock.calls.length;
  await user.click(retry);
  await waitFor(() => expect(fetchMock.mock.calls.length).toBeGreaterThan(before));
  client.clear();
});

test("the theme toggle keeps a stable name and describes the next action", async () => {
  const user = userEvent.setup();
  const { client } = await mount("/");
  const toggle = screen.getByRole("button", { name: "다크 모드" });
  const first = toggle.getAttribute("title");
  await user.click(toggle);
  expect(toggle.getAttribute("aria-pressed")).not.toBeNull();
  expect(toggle.getAttribute("title")).not.toBe(first);
  client.clear();
});
