import { type HostJob } from "../../api/client";
import { jobLeftovers } from "../host-leftovers";
import { StatusBadge } from "../ui";
import { dateTime } from "../../lib";

const HOST_JOB_KIND_LABELS: Partial<Record<HostJob["kind"], string>> = {
  check: "점검",
  install_agent: "Stackbox 실행기 업데이트",
  prepare: "환경 준비",
  pci_bind: "PCI 바인딩",
  pci_unbind: "PCI 바인딩 해제",
  purge: "등록 해제",
};
function hostJobKindLabel(kind: HostJob["kind"]) {
  return HOST_JOB_KIND_LABELS[kind] ?? "환경 준비";
}

export function HostJobHistory({ job }: { job: HostJob }) {
  const kindLabel = hostJobKindLabel(job.kind);
  // What a purge left on the host stays visible without opening the history.
  const leftovers = jobLeftovers(job);
  return (
    <details
      className="host-job-history"
      open={job.status === "running" || job.status === "queued" || !!leftovers}
    >
      <summary>
        <strong>{job.host_id}</strong>
        <span className="job-kind job-kind-label" title={kindLabel}>
          {kindLabel}
        </span>
        {job.pci_bdf && <code className="hostjob-bdf">{job.pci_bdf}</code>}
        <span className="hostjob-msg">
          {job.events.at(-1)?.message ??
            (job.error ? "작업이 실패했습니다" : "기록된 이벤트가 없습니다")}
        </span>
        <StatusBadge status={job.status} />
        <time className="hostjob-time">{dateTime(job.created_at)}</time>
      </summary>
      {job.events.length > 0 && (
        <ol>
          {job.events.map((event, index) => (
            <li key={index}>
              <time>{dateTime(event.at)}</time>
              <span>{event.message}</span>
            </li>
          ))}
        </ol>
      )}
      {leftovers && (
        <div className="warning-notice host-job-leftovers" role="status">
          <p>
            호스트에 남은 항목이 있습니다. 등록 해제는 끝났지만 아래 항목은
            지워지지 않았거나 지웠는지 확인할 수 없습니다.
          </p>
          <ul>
            {leftovers.items.map((item) => (
              <li key={item}>{item}</li>
            ))}
          </ul>
          {leftovers.byHand && (
            <p>
              직접 지우려면 호스트에서 실행하세요:{" "}
              <code>{leftovers.byHand}</code>
            </p>
          )}
        </div>
      )}
      {job.error && <p className="job-error">{job.error}</p>}
      {!job.events.length && (
        <p className="field-hint px-5 pb-4">실행 대기 중입니다.</p>
      )}
    </details>
  );
}

/** The script that removes the PCI helper. Shown for the operator to run as root; never run here. */
