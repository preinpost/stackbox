import { type HostCapacity } from "../../api/client";
import { memory, platform } from "../../lib";
import { capacityPercent } from "./host-status";

export function HostResources({
  hostId,
  resources: r,
  capacity,
  stackboxes,
}: {
  hostId: string;
  resources: {
    os: string;
    arch: string;
    memory_available_mib: number;
    memory_total_mib: number;
    disk_available_mib?: number | null;
  };
  capacity?: HostCapacity | null;
  stackboxes: number;
}) {
  const percent = capacity ? capacityPercent(capacity) : 0;
  return (
    <>
      <div className="remote-resources">
        <div className="resource">
          <span>Platform</span>
          <strong>{platform(r.os, r.arch)}</strong>
        </div>
        <div className="resource">
          <span>Memory · 여유 / 전체</span>
          <strong>
            {memory(r.memory_available_mib)} / {memory(r.memory_total_mib)}
          </strong>
        </div>
        <div className="resource">
          <span>Disk · 여유 공간</span>
          <strong>
            {r.disk_available_mib == null ? "—" : memory(r.disk_available_mib)}
          </strong>
        </div>
      </div>
      {capacity ? (
        <div className="remote-capacity">
          <div className="remote-capacity-top">
            <span>Stackbox 예약 메모리</span>
            <strong>
              {memory(capacity.memory_reserved_mib)} /{" "}
              {memory(capacity.memory_budget_mib)} · {percent}%
            </strong>
          </div>
          <div
            className="remote-capacity-bar"
            role="img"
            aria-label={`${hostId} 메모리 예약 ${percent}%`}
          >
            <i style={{ width: `${percent}%` }} />
          </div>
          <div className="remote-capacity-legend">
            <span>
              <i />
              Stackbox 예약 {memory(capacity.memory_reserved_mib)}
            </span>
            <span>
              <i className="ghost" />
              추가 예약 가능{" "}
              {memory(
                Math.max(
                  0,
                  capacity.memory_budget_mib - capacity.memory_reserved_mib,
                ),
              )}
            </span>
            <span className="right">Stackbox {stackboxes}개</span>
          </div>
        </div>
      ) : (
        <p className="field-hint">Stackbox {stackboxes}개</p>
      )}
    </>
  );
}

/** Why a host cannot take a PCI passthrough stackbox yet, from the inspection's own fields. */
