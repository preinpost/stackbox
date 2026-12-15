import {
  createRootRoute,
  createRoute,
  createRouter,
  lazyRouteComponent,
  Link,
} from "@tanstack/react-router";
import { Shell } from "./components/shell";
import { Compass } from "lucide-react";
import { EmptyState, ErrorNotice } from "./components/ui";

const root = createRootRoute({
  component: Shell,
  notFoundComponent: () => (
    <EmptyState
      icon={<Compass size={22} />}
      title="페이지를 찾을 수 없습니다"
      description="주소가 바뀌었거나 존재하지 않는 페이지입니다."
      action={
        <Link to="/" className="btn btn-primary">
          Stackboxes로 돌아가기
        </Link>
      }
    />
  ),
  errorComponent: ({ error, reset }) => (
    <ErrorNotice error={error} retry={reset} />
  ),
});
const stackboxes = createRoute({
  getParentRoute: () => root,
  path: "/",
  component: lazyRouteComponent(() => import("./pages/stackboxes"), "StackboxesPage"),
});
const detail = createRoute({
  getParentRoute: () => root,
  path: "/stackboxes/$stackboxId",
  component: lazyRouteComponent(
    () => import("./pages/stackbox-detail"),
    "StackboxDetailRoute",
  ),
});
const snapshots = createRoute({
  getParentRoute: () => root,
  path: "/snapshots",
  component: lazyRouteComponent(
    () => import("./pages/snapshots"),
    "SnapshotsPage",
  ),
});
const jobs = createRoute({
  getParentRoute: () => root,
  path: "/jobs",
  component: lazyRouteComponent(() => import("./pages/jobs"), "JobsPage"),
});
const remoteHosts = createRoute({
  getParentRoute: () => root,
  path: "/hosts",
  component: lazyRouteComponent(
    () => import("./pages/remote-hosts"),
    "RemoteHostsPage",
  ),
});
export const router = createRouter({
  routeTree: root.addChildren([stackboxes, detail, snapshots, jobs, remoteHosts]),
  defaultPreload: "intent",
  defaultPendingComponent: () => (
    <div className="route-pending" role="status" aria-live="polite">
      불러오는 중…
    </div>
  ),
  scrollRestoration: true,
});
declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}
