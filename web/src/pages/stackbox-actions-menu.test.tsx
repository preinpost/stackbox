import { QueryClientProvider } from "@tanstack/react-query";
import { makeQueryClient } from "../test-utils";
import {
  createMemoryHistory,
  createRootRoute,
  createRoute,
  createRouter,
  RouterProvider,
} from "@tanstack/react-router";
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import type { Stackbox } from "../api/client";
import { StackboxDetailPage } from "./stackbox-detail";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const stackbox: Stackbox = {
  id: "workspace",
  status: "created",
  created_at: 0,
  updated_at: 0,
  plan: {
    components: ["keystone", "glance", "horizon"],
    memory_mib: 3584,
    disk_mib: 86016,
    warnings: [],
    nodes: [{ role: "all-in-one", cpus: 2, disk_mib: 20480, memory_mib: 3584 }],
  },
  nodes: [
    {
      name: "workspace-all-in-one",
      role: "all-in-one",
      memory_mib: 3584,
      status: "running",
    },
  ],
};

/** The page renders router links, so it needs a router with the routes it points at. */
function renderPage() {
  const client = makeQueryClient();
  vi.stubGlobal(
    "fetch",
    vi.fn(async (path: string) => {
      if (path === "/api/v1/stackboxes/workspace") return Response.json(stackbox);
      if (path === "/api/v1/jobs")
        return Response.json([
          // A finished deploy, so the menu's actions are available.
          {
            id: "deploy-1",
            stackbox_id: "workspace",
            kind: "deploy",
            status: "succeeded",
            created_at: 0,
            updated_at: 0,
            events: [],
          },
        ]);
      return Response.json([]);
    }),
  );
  const root = createRootRoute();
  const index = createRoute({
    getParentRoute: () => root,
    path: "/",
    component: () => null,
  });
  const detail = createRoute({
    getParentRoute: () => root,
    path: "/stackboxes/$stackboxId",
    component: () => <StackboxDetailPage id="workspace" />,
  });
  const router = createRouter({
    routeTree: root.addChildren([index, detail]),
    history: createMemoryHistory({ initialEntries: ["/stackboxes/workspace"] }),
  });
  render(
    <QueryClientProvider client={client}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
  return client;
}

test("the overflow menu is linked to its trigger and Escape returns focus to it", async () => {
  const client = renderPage();
  const user = userEvent.setup();
  const trigger = await screen.findByRole("button", { name: "더 많은 작업" });
  expect(trigger.getAttribute("aria-controls")).toBe("stackbox-actions-menu");
  expect(trigger.getAttribute("aria-expanded")).toBe("false");

  await user.click(trigger);
  const menu = document.getElementById("stackbox-actions-menu") as HTMLElement;
  expect(menu.hidden).toBe(false);
  expect(trigger.getAttribute("aria-expanded")).toBe("true");

  // Focus lands on a menu item, which the closing menu would otherwise drop on <body>.
  const items = within(menu).getAllByRole("button") as HTMLButtonElement[];
  const item = items.find((button) => !button.disabled);
  expect(item).toBeTruthy();
  item!.focus();
  expect(document.activeElement).toBe(item);

  await user.keyboard("{Escape}");
  expect(menu.hidden).toBe(true);
  expect(trigger.getAttribute("aria-expanded")).toBe("false");
  expect(document.activeElement).toBe(trigger);
  client.clear();
});

test("opening the menu focuses its first action and arrow keys, Home and End move between actions", async () => {
  const client = renderPage();
  const user = userEvent.setup();
  const trigger = await screen.findByRole("button", { name: "더 많은 작업" });
  expect(trigger.getAttribute("aria-haspopup")).toBe("menu");
  await user.click(trigger);
  const menu = document.getElementById("stackbox-actions-menu") as HTMLElement;
  const enabled = (within(menu).getAllByRole("button") as HTMLButtonElement[]).filter(
    (button) => !button.disabled,
  );
  expect(enabled.length).toBeGreaterThanOrEqual(2);
  expect(document.activeElement).toBe(enabled[0]);

  await user.keyboard("{ArrowDown}");
  expect(document.activeElement).toBe(enabled[1]);
  await user.keyboard("{ArrowUp}");
  expect(document.activeElement).toBe(enabled[0]);
  // Wraps around at the ends.
  await user.keyboard("{ArrowUp}");
  expect(document.activeElement).toBe(enabled.at(-1));
  await user.keyboard("{Home}");
  expect(document.activeElement).toBe(enabled[0]);
  await user.keyboard("{End}");
  expect(document.activeElement).toBe(enabled.at(-1));

  // The destructive action sits last, after a divider.
  expect(menu.querySelector(".menu-divider")).not.toBeNull();
  expect(enabled.at(-1)!.className).toContain("delete-trigger");

  await user.keyboard("{Escape}");
  expect(menu.hidden).toBe(true);
  expect(document.activeElement).toBe(trigger);
  client.clear();
});
