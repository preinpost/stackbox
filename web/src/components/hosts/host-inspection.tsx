import { Check, CircleAlert, CircleDashed, ChevronDown } from "lucide-react";
import { useState } from "react";
import {
  type HostInspection as Inspection,
  type HostPciDevice,
  type RemoteHost,
} from "../../api/client";
import { PciCandidates } from "../host-pci";
import {
  agentBuildMismatch,
  customKernelId,
  dateTime,
  MSB_REQUIRED_VERSION,
  remoteAgentNeedsUpdate,
} from "../../lib";
import { HostResources } from "./host-resources";

function pciPassthroughNote(i: Inspection): string | undefined {
  if (i.pci_passthrough_available) return undefined;
  if (!i.msb_pci_capable) return "msb --pci/--iommu 미지원";
  if (!i.custom_kernel) return "커스텀 커널 필요";
  if (!i.pci_devices?.length) return "vfio-pci 바인딩 장치 없음";
  if (!i.pci_devices.some((d) => d.vfio_ready)) return "vfio 준비된 장치 없음";
  if (i.gpu_kernel && !i.gpu_kernel.vfio) return "/dev/vfio/vfio 없음";
  return "환경 준비 후 다시 점검";
}

/** A device's passthrough state, most urgent first: ready, then the group, then the binding. */
function pciDeviceState(device: HostPciDevice) {
  if (device.vfio_ready) return { label: "vfio-pci 준비됨", tone: "ok" };
  if (device.group_exclusive === false)
    return { label: "그룹 미분리", tone: "warn" };
  return { label: "권한/바인딩 필요", tone: "bad" };
}

function PciDevices({ devices }: { devices: HostPciDevice[] }) {
  const [expanded, setExpanded] = useState(false);
  return (
    <section className="remote-pci" aria-label="PCI 패스스루 장치">
      <div className="remote-pci-head">
        <h4 className="remote-pci-title">
          <button
            type="button"
            className="remote-pci-section-toggle"
            aria-expanded={expanded}
            onClick={() => setExpanded((v) => !v)}
          >
            <ChevronDown
              size={15}
              className={
                expanded ? "remote-pci-chevron open" : "remote-pci-chevron"
              }
            />
            <span>PCI 패스스루 장치</span>
            <span className="remote-pci-summary">
              {devices.length ? `vfio-pci ${devices.length}개` : "0개"}
            </span>
          </button>
        </h4>
      </div>
      {expanded &&
        (devices.length ? (
          <ul className="remote-pci-list">
            {devices.map((device) => {
              const state = pciDeviceState(device);
              return (
                <li key={device.bdf} className="remote-pci-row">
                  <code className="remote-pci-bdf">{device.bdf}</code>
                  <code className="remote-pci-id">
                    {device.vendor_id}:{device.product_id}
                  </code>
                  <span className="remote-pci-group">
                    {device.iommu_group != null
                      ? `IOMMU 그룹 ${device.iommu_group}`
                      : "IOMMU 그룹 없음"}
                  </span>
                  <span className={`remote-pci-state tone-${state.tone}`}>
                    {state.label}
                  </span>
                </li>
              );
            })}
          </ul>
        ) : (
          <p className="field-hint">
            호스트에 <code>vfio-pci</code>로 바인딩된 PCI 장치가 없습니다.
          </p>
        ))}
    </section>
  );
}

export function HostInspection({
  host,
  stackboxes,
  coordinatorBuildId,
  onCheck,
  checkDisabled,
  onPrepare,
}: {
  host: RemoteHost;
  stackboxes: number;
  coordinatorBuildId?: string;
  onCheck?: () => void;
  checkDisabled?: boolean;
  /** Opens the host's environment preparation; the checks that it fixes offer it inline. */
  onPrepare?: () => void;
}) {
  const i = host.inspection!;
  // This machine and dial-in hosts run their own agent and prepare their image by hand.
  const local = host.kind !== "ssh";
  const boot = [
    {
      label: local
        ? "macOS · Linux, x86_64 · aarch64"
        : "Linux x86_64 · aarch64",
      ready: i.compatible,
    },
    {
      label: i.os === "macos" ? "HVF 가상화" : "KVM 접근",
      ready: i.kvm_available,
    },
    { label: `msb ${MSB_REQUIRED_VERSION}`, ready: i.msb_compatible },
    // PCI passthrough needs msb's --pci/--iommu, the stackbox kernel, and a vfio-pci device.
    {
      label: "PCI passthrough",
      ready: Boolean(i.pci_passthrough_available),
      note: pciPassthroughNote(i),
      fixable: pciPassthroughNote(i) === "환경 준비 후 다시 점검",
    },
    // msb builds the golden image with the host's first stackbox, so a missing one is not a gap.
    {
      label: "Golden image",
      ready: i.golden_image_available,
      pending: i.golden_image_available
        ? undefined
        : "첫 Stackbox 생성 때 빌드",
    },
    { label: "VM 부팅·실행 검증", ready: i.vm_boot_verified },
  ];
  // What that verification VM read from the kernel it booted. State written before stackbox
  // probed it has no `gpu_kernel`, so the checks ask for another preparation.
  const gpu = i.gpu_kernel;
  const kernelId = customKernelId(i.custom_kernel);
  const mttyType = gpu?.mdev_types?.find((type) => type.name === "mtty-1");
  const kernel = [
    {
      label: "Stackbox 게스트 커널",
      ready: Boolean(i.custom_kernel),
      note: i.custom_kernel ? `${kernelId ?? "설치됨"} 확인됨` : "기본 커널",
    },
    {
      label: "GPU 커널 기능 (VFIO · mdev)",
      ready: Boolean(gpu?.vfio && gpu?.vfio_mdev),
      pending: gpu ? undefined : "환경 준비 후 확인",
      fixable: !gpu,
      note: gpu
        ? [gpu.vfio && "VFIO", gpu.vfio_mdev && "mdev"]
            .filter(Boolean)
            .join(" · ") || "미탑재"
        : undefined,
    },
    {
      label: "mtty 가상 GPU",
      // An older preparation verified the type but stored no count, so keep its result and
      // say the details arrive with the next preparation.
      ready: i.mtty_available === true,
      pending: !gpu && !i.mtty_available ? "환경 준비 후 확인" : undefined,
      note: mttyType
        ? `${mttyType.name} · ${mttyType.available_instances}개 가능`
        : i.mtty_available
          ? gpu
            ? "mtty 확인됨"
            : "확인됨 · 상세는 환경 준비 후"
          : gpu
            ? "mtty 없음"
            : undefined,
    },
  ];
  // Only SSH hosts get an agent installed by the coordinator.
  const agent = [
    {
      label: remoteAgentNeedsUpdate(host)
        ? "Stackbox 실행기 · 업데이트 필요"
        : "단일 VM Stackbox 실행기",
      ready: host.agent?.artifact?.supports_single_vm === true,
    },
    {
      label: agentBuildMismatch(host.agent?.artifact, coordinatorBuildId)
        ? "Stackbox 실행기 버전 · 재설치 필요"
        : "Stackbox 실행기 버전",
      ready:
        Boolean(host.agent) &&
        !agentBuildMismatch(host.agent?.artifact, coordinatorBuildId),
    },
  ];
  const checks: {
    label: string;
    ready: boolean;
    pending?: string;
    note?: string;
    fixable?: boolean;
  }[] = local ? [...boot, ...kernel] : [...boot, ...kernel, ...agent];
  return (
    <>
      <HostResources
        hostId={host.id}
        resources={i}
        capacity={host.capacity}
        stackboxes={stackboxes}
      />
      <ul className="remote-checks">
        {checks.map((check) => (
          <li
            key={check.label}
            className={
              check.ready
                ? "check-ok"
                : check.pending
                  ? "check-pending"
                  : "check-missing"
            }
          >
            {check.ready ? (
              <Check size={16} />
            ) : check.pending ? (
              <CircleDashed size={16} />
            ) : (
              <CircleAlert size={16} />
            )}
            <span>{check.label}</span>
            <span>
              {check.note ??
                (check.ready ? "확인됨" : (check.pending ?? "확인 필요"))}
              {!check.ready && check.fixable && onPrepare && (
                <button
                  type="button"
                  className="remote-check-fix"
                  disabled={checkDisabled}
                  aria-label={`${check.label} 해결: 준비 대화상자 열기`}
                  onClick={onPrepare}
                >
                  환경 준비 열기
                </button>
              )}
            </span>
          </li>
        ))}
      </ul>
      {!i.custom_kernel && (
        <p className="field-hint remote-kernel-stock">
          {i.custom_kernel_reason
            ? `기본 커널로 부팅합니다: ${i.custom_kernel_reason}.`
            : "기본 커널로 부팅합니다. stackbox 커널이 설치되지 않았습니다."}{" "}
          mtty GPU를 쓰려면 환경 준비를 실행하세요.
        </p>
      )}
      <details className="remote-kernel-detail">
        <summary>커널·GPU 상세</summary>
        <dl className="build-compare">
          <div>
            <dt>게스트 커널</dt>
            <dd className={i.custom_kernel ? "" : "build-mismatch"}>
              {i.custom_kernel ? "stackbox 커널" : "기본 커널"}
            </dd>
          </div>
          {i.custom_kernel && (
            <div>
              <dt>커널 ID</dt>
              <dd>
                <code>{kernelId ?? "미상"}</code>
              </dd>
            </div>
          )}
          {i.custom_kernel && (
            <div>
              <dt>경로</dt>
              <dd>
                <code>{i.custom_kernel}</code>
              </dd>
            </div>
          )}
          {i.custom_kernel_reason && (
            <div>
              <dt>기본 커널 이유</dt>
              <dd className="build-mismatch">{i.custom_kernel_reason}</dd>
            </div>
          )}
          {gpu && (
            <div>
              <dt>커널 릴리스</dt>
              <dd>
                <code>{gpu.kernel_release || "미상"}</code>
              </dd>
            </div>
          )}
          {gpu && (
            <div>
              <dt>VFIO</dt>
              <dd>{gpu.vfio ? "/dev/vfio/vfio 준비됨" : "없음"}</dd>
            </div>
          )}
          {gpu && (
            <div>
              <dt>mdev 버스</dt>
              <dd>{gpu.vfio_mdev ? "/sys/class/mdev_bus 준비됨" : "없음"}</dd>
            </div>
          )}
          {gpu && (
            <div>
              <dt>mtty 장치</dt>
              <dd>
                {gpu.mtty_registered
                  ? "/sys/class/mdev_bus/mtty 등록됨"
                  : "등록 안 됨"}
              </dd>
            </div>
          )}
          {gpu?.mdev_types?.map((type) => (
            <div key={type.name}>
              <dt>{type.name}</dt>
              <dd>{type.available_instances}개 생성 가능</dd>
            </div>
          ))}
        </dl>
        <p className="field-hint">
          stackbox 커널은 VFIO·mdev를 내장(built-in)으로 넣으므로 모듈을
          적재하지 않습니다. 위 값은 검증 VM의 게스트 커널에서 읽은 내장 기능의
          활성 상태입니다.
        </p>
      </details>
      <dl className="build-compare">
        <div>
          <dt>msb</dt>
          <dd className={!i.msb_version ? "build-unknown" : ""}>
            {i.msb_version ?? "미설치"}
            {i.msb_pci_capable && (
              <span
                className="build-chip pci-chip"
                title="msb --pci/--iommu 지원"
              >
                PCI
              </span>
            )}
          </dd>
        </div>
        <div>
          <dt>coordinator</dt>
          <dd className={!coordinatorBuildId ? "build-unknown" : ""}>
            {coordinatorBuildId || "미상"}
          </dd>
        </div>
        {!local && (
          <div>
            <dt>remote</dt>
            <dd
              className={
                agentBuildMismatch(host.agent?.artifact, coordinatorBuildId)
                  ? "build-mismatch"
                  : !host.agent
                    ? "build-unknown"
                    : ""
              }
            >
              {host.agent?.artifact?.build_id || "설치 안 됨"}
            </dd>
          </div>
        )}
      </dl>
      {i.pci_candidates?.length ? (
        <PciCandidates
          host={host}
          onCheck={onCheck}
          checkDisabled={checkDisabled}
        />
      ) : (
        <PciDevices devices={i.pci_devices ?? []} />
      )}
      <p className="field-hint">
        최근 점검 {dateTime(i.checked_at)}
        {!i.kvm_available &&
          " · VM 위에서 실행한다면 nested virtualization을 먼저 활성화하세요."}
      </p>
    </>
  );
}

// `purge` keeps the fallback below, as it always has.
