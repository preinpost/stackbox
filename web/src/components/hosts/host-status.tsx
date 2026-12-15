import { CircleAlert } from "lucide-react";
import { type HostCapacity, type RemoteHost } from "../../api/client";
import { StatusBadge } from "../ui";
import { dateTime, hostLink } from "../../lib";

export function HostStateBadge({ host }: { host: RemoteHost }) {
  const link = hostLink(host);
  if (link === "disconnected")
    return (
      <span className="status-badge status-unreachable">
        <span className="status-dot" />
        연결 끊김
      </span>
    );
  if (link === "stale")
    return (
      <span className="status-badge status-stale">
        <span className="status-dot" />
        확인 지연
      </span>
    );
  return <StatusBadge status={host.status} />;
}

/** Why a host is disconnected, or that its last check is too old to say. */
export function HostLinkNotice({ host }: { host: RemoteHost }) {
  const link = hostLink(host);
  const reach = host.reachability;
  if (!reach || link === "reachable") return null;
  if (link === "stale")
    return (
      <p className="field-hint mt-3" role="status">
        마지막 확인 {dateTime(reach.checked_at ?? 0)}이 90초보다 오래되어 연결
        상태를 확인할 수 없습니다.
      </p>
    );
  return (
    <div role="alert" className="remote-error">
      <CircleAlert size={16} />
      <p>
        {reach.error ?? "응답이 없습니다."}
        {" · "}
        {reach.last_ok_at
          ? `마지막 연결 ${dateTime(reach.last_ok_at)}`
          : "연결된 기록이 없습니다"}
      </p>
    </div>
  );
}

/** How much of a host's memory budget its stackboxes have reserved, as a percentage. */
export function capacityPercent(capacity: HostCapacity) {
  return capacity.memory_budget_mib
    ? Math.min(
        100,
        Math.round(
          (capacity.memory_reserved_mib / capacity.memory_budget_mib) * 100,
        ),
      )
    : 0;
}

/** Whether the coordinator has (or can download) an agent for the host's OS and CPU. */
export function hasAgent(
  artifacts: { os?: string; arch: string }[] | undefined,
  host: RemoteHost,
) {
  return !!artifacts?.some(
    (artifact) =>
      (artifact.os ?? "linux") === host.inspection?.os &&
      artifact.arch === host.inspection?.arch,
  );
}

/** Shared by local and remote hosts so both show the same resource facts. */
