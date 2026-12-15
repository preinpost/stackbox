import { Dialog } from "@base-ui/react/dialog";
import { Input } from "@base-ui/react/input";
import { Checkbox } from "@base-ui/react/checkbox";
import {
  keepPreviousData,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import {
  ArrowRight,
  Boxes,
  Check,
  ChevronRight,
  CopyPlus,
  Cpu,
  Download,
  HardDrive,
  LoaderCircle,
  Play,
  Plus,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Trash2,
  TriangleAlert,
} from "lucide-react";
import { useEffect, useId, useState, type ReactNode } from "react";
import {
  api,
  catalogQuery,
  stackboxesQuery,
  hostQuery,
  hostsQuery,
  keys,
  releasesQuery,
  type ComputeSize,
  type Stackbox,
  type GpuMode,
  type HostPciDevice,
  type Job,
  type Phase,
  type ReleaseCreateRequest,
  type RemoteHost,
} from "../api/client";
import {
  componentInfo,
  hostKernelNote,
  hostLabel,
  hostNotice,
  hostReady,
  remoteAgentNeedsUpdate,
  componentLabel,
  stackboxComponents,
  awaitsCompute,
  stackboxNodesRunning,
  isDeployableStackbox,
  memory,
  phases,
  resolveComponents,
} from "../lib";
import {
  Button,
  CopyText,
  ErrorNotice,
  ForgetOption,
  Loading,
  Modal,
  SelectInput,
} from "./ui";
import { PciDevicePicker, occupiedPciOn, pciSelectable } from "./pci-picker";
import { archName, releaseLabel, runsOn, sourceLabel } from "./release-create";
import { refresh } from "./stackbox-shared";
import { toast } from "./toast";

export { AddComputeDialog } from "./add-compute-dialog";

/** A `year.release` at least `min`; a legacy series name never is. */
function releaseAtLeast(release: string | undefined, min: string) {
  return !!release && /^\d{4}\.\d+$/.test(release) && release >= min;
}

function publicHostName(hostId: string, hosts: RemoteHost[] = []) {
  const chosen = hosts.find((h) => h.id === hostId);
  if (chosen?.kind === "local") return "localhost";
  return chosen && /^[a-z0-9.-]+$/i.test(chosen.address) ? chosen.address : "";
}
/** Compute VM sizes the create form offers. Few disk sizes keep few golden images per host. */
export const stackboxId = /^[a-z0-9]([a-z0-9-]{0,46}[a-z0-9])?$/;

/** One bucket the release search could not reach, shown as one short line.
 * `detail` keeps the coordinator's own error for the log it folds away. */
export type BucketIssue = {
  bucket: string;
  reason: string;
  detail: string;
};

/** The plan route reports the same failures as notes with this prefix. */
const bucketNote = "bucket not searched: ";

/** What a reader can act on, from the transport error a bucket search leaves behind. */
const bucketReasons: [RegExp, string][] = [
  [
    /failed to lookup address|dns error|nodename nor servname|name or service not known/i,
    "주소를 찾지 못했습니다 (DNS 조회 실패)",
  ],
  [/connection refused/i, "연결이 거부되었습니다"],
  [/timed? ?out|timeout/i, "시간 안에 응답하지 않았습니다"],
  [/certificate|tls|ssl/i, "보안 연결을 맺지 못했습니다"],
  [
    /403|access ?denied|invalidaccesskeyid|signaturedoesnotmatch/i,
    "접근이 거부되었습니다",
  ],
  [/404|no ?such ?bucket/i, "버킷이 없습니다"],
];

const bucketReason = (detail: string) =>
  bucketReasons.find(([pattern]) => pattern.test(detail))?.[1] ??
  detail.split(": ")[0];

/** Unreachable buckets as written by the API (`bucket: error`) or a plan note, split
 * into the bucket, one short reason, and the error itself. */
export function bucketIssues(errors: string[] = []): BucketIssue[] {
  return errors.map((error) => {
    const text = error.startsWith(bucketNote)
      ? error.slice(bucketNote.length)
      : error;
    const cut = text.indexOf(": ");
    // The name is the first colon-delimited part when it is a bare label, not the error's prose.
    const name = cut > 0 ? text.slice(0, cut) : "";
    const bucket = name && !name.includes(" ") ? name : "";
    const detail = bucket ? text.slice(cut + 2) : text;
    return { bucket, reason: bucketReason(detail), detail };
  });
}

/** Buckets a release search could not reach, above the log that explains each one. */
function BucketNotice({ errors }: { errors: string[] }) {
  const issues = bucketIssues(errors);
  if (!issues.length) return null;
  return (
    <div className="bucket-notice">
      <div className="bucket-notice-head">
        <TriangleAlert size={16} className="shrink-0" />
        <span>
          버킷 {issues.length}개를 조회하지 못했습니다. 그 버킷의 템플릿은
          후보에서 빠지고, 찾은 템플릿이나 클린 설치로 계획합니다.
        </span>
      </div>
      <ul className="bucket-notice-list">
        {issues.map((issue) => (
          <li key={`${issue.bucket} ${issue.detail}`}>
            <code>{issue.bucket || "이름 없음"}</code>
            <span title={issue.detail}>{issue.reason}</span>
          </li>
        ))}
      </ul>
      <details className="bucket-notice-log">
        <summary>원문 로그 {issues.length}건</summary>
        {issues.map((issue) => (
          <pre key={issue.detail}>{issue.detail}</pre>
        ))}
      </details>
    </div>
  );
}

const computeSizes: { name: string; size: ComputeSize }[] = [
  { name: "기본", size: { cpus: 2, memory_mib: 3072, disk_mib: 32768 } },
  { name: "중간", size: { cpus: 4, memory_mib: 6144, disk_mib: 65536 } },
  { name: "큰", size: { cpus: 4, memory_mib: 10240, disk_mib: 65536 } },
  { name: "최대", size: { cpus: 8, memory_mib: 16384, disk_mib: 131072 } },
];

export function CreateStackboxDialog({
  prominent = false,
  hostId,
  label = "Stackbox 만들기",
  disabled,
}: {
  prominent?: boolean;
  hostId?: string;
  label?: string;
  disabled?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [pending, setPending] = useState(false);
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(next) => {
        if (!pending) setOpen(next);
      }}
    >
      <Dialog.Trigger
        disabled={disabled}
        render={
          <Button variant="primary" className={prominent ? "mt-5" : ""} />
        }
      >
        <Plus size={16} />
        {label}
      </Dialog.Trigger>
      {open && (
        <CreateStackboxForm
          close={() => setOpen(false)}
          onPending={setPending}
          initialHost={hostId}
        />
      )}
    </Dialog.Root>
  );
}
function useCreateStackboxForm({
  close,
  onPending,
  initialHost,
}: {
  close: () => void;
  onPending: (pending: boolean) => void;
  initialHost?: string;
}) {
  const client = useQueryClient();
  const navigate = useNavigate();
  const coordinator = useQuery(hostQuery());
  const hosts = useQuery(hostsQuery());
  const buildId = coordinator.data?.build_id;
  const [name, setName] = useState("");
  const [owner, setOwner] = useState("");
  const [pickedRelease, setPickedRelease] = useState<string>();
  const [selected, setSelected] = useState<string[]>([]);
  // A new stackbox always runs a control VM and the compute VMs it is made with; one compute
  // by default so a compute template can join it later.
  const [setup, setSetup] = useState("1");
  const computes = Number(setup);
  const [sizeIndex, setSizeIndex] = useState(0);
  // A virtual GPU on every compute; "none" means the stackbox has none.
  const [gpuMode, setGpuMode] = useState<GpuMode | "none">("none");
  const [gpuCount, setGpuCount] = useState("1");
  // A simulated GPU's own contract: how many fake cards the virtual GPUs sit on, and the
  // traits its flavor requires.
  const [gpuDevices, setGpuDevices] = useState("1");
  const [gpuTraits, setGpuTraits] = useState("CUSTOM_STACKBOX_VGPU");
  // Compute VMs placed on another host than the control VM's (`compute-2` → host id).
  const [placed, setPlaced] = useState<Record<string, string>>({});
  // Host PCI devices compute-1 receives through VFIO (`0000:04:00.3`).
  const [selectedPci, setSelectedPci] = useState<string[]>([]);
  const compute = computeSizes[sizeIndex].size;
  // A compute VM runs Nova instances, so Nova always comes with it.
  const requested = selected.includes("nova")
    ? selected
    : [...selected, "nova"];
  // Until the user picks one, default to the given host, else the first ready one.
  const [picked, setPicked] = useState(initialHost);
  // Templates live on the local host, so it is the default for the control VM.
  const hostId =
    picked ??
    (
      hosts.data?.find((h) => h.kind === "local" && hostReady(h, buildId)) ??
      hosts.data?.find((h) => hostReady(h, buildId)) ??
      hosts.data?.[0]
    )?.id;
  const [editedHostName, setHostName] = useState<string>();
  const hostName = editedHostName ?? publicHostName(hostId ?? "", hosts.data);
  const target = hosts.data?.find((h) => h.id === hostId);
  // Releases and templates are offered for the control VM's host, not this coordinator.
  const hostArch =
    target?.inspection?.arch ??
    (target?.kind === "local" ? coordinator.data?.arch : undefined);
  const releases = useQuery(releasesQuery(hostArch));
  // One release for every VM: templates of it boot a VM when they match the services, and
  // only a release whose images run on the host is picked by default.
  const offered = releases.data?.releases ?? [];
  const release =
    pickedRelease ??
    [...offered]
      .filter((r) => runsOn(r, hostArch))
      .sort(
        (a, b) =>
          b.local_control +
          b.bucket_control -
          (a.local_control + a.bucket_control),
      )[0]?.release;
  const releaseInfo = offered.find((r) => r.release === release);
  // The catalog says which services the chosen release can run; it is asked again on change.
  const catalog = useQuery({
    ...catalogQuery(release),
    placeholderData: keepPreviousData,
  });
  // A release that cannot run a selected service drops it from the selection.
  useEffect(() => {
    const services = catalog.data?.components;
    if (!services) return;
    setSelected((current) => {
      const kept = current.filter(
        (id) => services.find((c) => c.id === id)?.available !== false,
      );
      return kept.length === current.length ? current : kept;
    });
  }, [catalog.data]);
  // Only the computes that exist, on hosts other than the control VM's.
  const placement = Object.fromEntries(
    Object.entries(placed).filter(
      ([node, host]) =>
        host !== hostId && Number(node.slice("compute-".length)) <= computes,
    ),
  );
  // The simulated mode writes Placement providers itself, which needs a provider with a
  // parent (microversion 1.14, long before 2025.1); the mtty mdev path needs every
  // compute's host to boot the custom kernel, and stackbox patches Nova's driver on the
  // releases before 2026.2. A GPU is a virtual device, never hardware. The coordinator
  // checks the same set of hosts when the stackbox is created (src/manager/mod.rs), so the
  // form asks each compute's host, not the control's.
  const mttyHosts = new Set(
    (hosts.data ?? [])
      .filter((h) => h.inspection?.mtty_available === true)
      .map((h) => h.id),
  );
  const computeHostIds = Array.from(
    { length: computes },
    (_, i) => placement[`compute-${i + 1}`] ?? hostId,
  );
  const mttyHost =
    computes > 0 && computeHostIds.every((id) => !!id && mttyHosts.has(id));
  // 2025.1 is the oldest release stackbox supports: its Placement takes a provider with a
  // parent, and stackbox's Nova backport gives it the mediated device.
  const gpuModeMinRelease = "2025.1";
  const gpuModeRelease = releaseAtLeast(release, gpuModeMinRelease);
  const gpuCountShown = Math.max(1, Math.min(24, Number(gpuCount) || 1));
  const gpuDevicesShown = Math.max(
    1,
    Math.min(gpuCountShown, Number(gpuDevices) || 1),
  );
  const gpuTraitsShown = gpuTraits
    .split(",")
    .map((trait) => trait.trim())
    .filter(Boolean);
  const gpu =
    gpuMode !== "none" &&
    computes > 0 &&
    gpuModeRelease &&
    (gpuMode !== "mtty" || mttyHost)
      ? gpuMode === "simulated"
        ? {
            mode: gpuMode,
            count: gpuCountShown,
            ...(gpuDevicesShown > 1 ? { devices: gpuDevicesShown } : {}),
            traits: gpuTraitsShown,
          }
        : { mode: gpuMode, count: gpuCountShown }
      : undefined;
  // What the request carries: a mode the release or a compute's host cannot express is not
  // sent, and the notice below says why instead of leaving the select on a silent mismatch.
  const gpuModeShown = gpu?.mode ?? "none";
  const missingMttyHosts = Array.from(
    new Set(
      computeHostIds.filter((id): id is string => !!id && !mttyHosts.has(id)),
    ),
  );
  // Why those hosts cannot bind an mtty vGPU now: their stored kernel and GPU probe say it.
  const missingMttyNotes = missingMttyHosts
    .map((id) => hosts.data?.find((h) => h.id === id))
    .filter((h): h is RemoteHost => !!h)
    .map((h) => `${h.id}: ${hostKernelNote(h)}`);
  const gpuProblem =
    gpuMode === "none" || gpu
      ? undefined
      : !gpuModeRelease
        ? `GPU(${gpuMode})는 OpenStack ${gpuModeMinRelease} 이상에서만 됩니다. 이 릴리스로는 GPU 없이 stackbox를 만듭니다.`
        : gpuMode === "mtty"
          ? `compute 호스트(${missingMttyHosts.join(", ") || hostId})가 mtty 커널 검증을 마치지 않아 GPU 없이 stackbox를 만듭니다. ${missingMttyNotes.join(" ")} Hosts에서 환경 준비를 실행하면 stackbox 커널 설치와 검증 VM의 mtty 확인까지 한 번에 끝납니다.`
          : undefined;
  const readyHosts = (hosts.data ?? []).filter((h) => hostReady(h, buildId));
  const canSpan =
    computes > 0 &&
    !!coordinator.data?.relay_url &&
    (hosts.data ?? []).filter((h) => hostReady(h, buildId)).length > 1;
  const stackboxes = useQuery(stackboxesQuery());
  // PCI passthrough belongs to compute-1, so its host's inspection lists the devices. A device
  // an active stackbox on that host already passes through is taken, whatever its binding says.
  const pciHostId = computeHostIds[0];
  const pciInspection = hosts.data?.find((h) => h.id === pciHostId)?.inspection;
  const pciDevices: HostPciDevice[] = pciInspection?.pci_devices ?? [];
  const occupiedPci = occupiedPciOn(stackboxes.data, pciHostId);
  const pciUsable = (bdf: string) => {
    const device = pciDevices.find((d) => d.bdf === bdf);
    return (
      computes > 0 &&
      pciInspection?.msb_pci_capable === true &&
      !!device &&
      pciSelectable(device, occupiedPci.get(bdf))
    );
  };
  // Only devices still valid for this host and plan are sent; the effect drops the rest.
  const pciPicked = selectedPci.filter(pciUsable);
  const togglePci = (bdf: string, next: boolean) =>
    setSelectedPci((current) =>
      next ? [...current, bdf] : current.filter((picked) => picked !== bdf),
    );
  const occupiedKey = Array.from(occupiedPci.keys()).join(",");
  useEffect(() => {
    setSelectedPci((current) => {
      const kept = current.filter(pciUsable);
      return kept.length === current.length ? current : kept;
    });
  }, [pciHostId, computes, pciInspection, occupiedKey]);
  const components = resolveComponents(
    catalog.data?.components ?? [],
    requested,
  );
  // Estimated footprints are planning guesses; the plan's memory already includes them.
  const estimated = (catalog.data?.components ?? []).some(
    (c) => c.estimated && components.includes(c.id),
  );
  const plan = useQuery({
    queryKey: ["plan", components, computes, compute, gpu, pciPicked],
    queryFn: ({ signal }) =>
      api.plan(components, computes, signal, compute, gpu, pciPicked),
    enabled: catalog.isSuccess,
    staleTime: Infinity,
  });
  // One release for the whole stackbox. The preview follows the ID once typing settles, so a
  // pause sends one request and the last plan stays on screen while the next one loads.
  const [planId, setPlanId] = useState("");
  useEffect(() => {
    const timer = setTimeout(() => setPlanId(name), 300);
    return () => clearTimeout(timer);
  }, [name]);
  const releaseFields: Omit<ReleaseCreateRequest, "id"> | undefined =
    release && hostId
      ? {
          release,
          host_id: hostId,
          components,
          computes,
          compute_hosts: Array.from(
            { length: computes },
            (_, i) => placement[`compute-${i + 1}`] ?? "",
          ),
          ...(compute ? { compute } : {}),
          ...(gpu ? { gpu } : {}),
          ...(pciPicked.length ? { pci_devices: pciPicked } : {}),
          external_host: hostName,
        }
      : undefined;
  const previewBody: ReleaseCreateRequest | undefined =
    releaseFields && stackboxId.test(planId)
      ? { ...releaseFields, id: planId }
      : undefined;
  const releasePlan = useQuery({
    queryKey: ["release-plan", previewBody],
    queryFn: ({ signal }) => api.releasePlan(previewBody!, signal),
    enabled: !!previewBody,
    retry: false,
    staleTime: 10_000,
    placeholderData: keepPreviousData,
  });
  // The catalog and the plan both name a bucket they could not search, once each.
  const bucketErrors = Array.from(
    new Set([
      ...(releases.data?.unreachable ?? []),
      ...(releasePlan.data?.notes ?? [])
        .filter((note) => note.startsWith(bucketNote))
        .map((note) => note.slice(bucketNote.length)),
    ]),
  );
  const mutation = useMutation({
    mutationFn: api.createRelease,
    onMutate: () => onPending(true),
    onSettled: () => onPending(false),
    onSuccess: async (job) => {
      await Promise.all([
        refresh(client),
        client.invalidateQueries({ queryKey: keys.snapshots }),
      ]);
      close();
      toast.success(`'${job.stackbox_id}' 생성을 시작했습니다.`);
      // The dialog closes on the stackbox it made: its page lists the assemble job and every step
      // under it while the stackbox still reads as deploying.
      await navigate({
        to: "/stackboxes/$stackboxId",
        params: { stackboxId: job.stackbox_id },
      });
    },
  });
  const duplicate = stackboxes.data?.some((f) => f.id === name);
  const capacity = target?.capacity;
  const remaining = capacity
    ? capacity.memory_budget_mib - capacity.memory_reserved_mib
    : null;
  // Computes placed elsewhere count against their own host.
  const placedMemory = plan.data
    ? Object.keys(placement).length * (plan.data.nodes[1]?.memory_mib ?? 0)
    : 0;
  const overBudget =
    remaining !== null &&
    plan.data &&
    plan.data.memory_mib - placedMemory > remaining;
  const targetError = hosts.error || coordinator.error;
  const noHosts = hosts.isSuccess && !hosts.data.length;
  const hostUnavailable = !target || !hostReady(target, buildId);
  const idInvalid = name !== "" && !stackboxId.test(name);
  const externalMissing = hostName.trim() === "";
  const advancedSummary = [
    gpu ? `GPU: ${gpu.mode}` : undefined,
    pciPicked.length ? `PCI ${pciPicked.length}개` : undefined,
    Object.keys(placement).length ? "원격 배치" : undefined,
  ].filter(Boolean).join(" · ") || "기본값";
  // The first condition that keeps the submit button off, in the order a user fixes them.
  const blockReason: string | undefined = noHosts
    ? "등록된 호스트가 없어 만들 수 없습니다."
    : targetError
      ? "호스트 정보를 불러오지 못했습니다."
      : hosts.isPending || coordinator.isPending
        ? "호스트 정보를 불러오는 중입니다."
        : hostUnavailable
          ? "선택한 호스트가 아직 준비되지 않았습니다."
          : name === ""
            ? "Stackbox ID를 입력하세요."
            : idInvalid
              ? "Stackbox ID 형식이 올바르지 않습니다."
              : duplicate
                ? "이미 사용 중인 Stackbox ID입니다."
                : releases.isPending
                  ? "릴리스를 불러오는 중입니다."
                  : !release
                    ? "선택할 수 있는 릴리스가 없습니다."
                    : externalMissing
                      ? "외부 접속 호스트를 입력하세요."
                      : catalog.isPending || plan.isPending
                        ? "리소스 계획을 계산하는 중입니다."
                        : !capacity
                          ? "호스트의 메모리 용량을 확인할 수 없습니다."
                          : overBudget
                            ? "호스트의 남은 메모리가 부족합니다."
                            : !releasePlan.data || releasePlan.isFetching
                              ? "생성 계획을 확인하는 중입니다."
                              : undefined;
  return {
    idInvalid,
    externalMissing,
    advancedSummary,
    blockReason,
    coordinator,
    hosts,
    buildId,
    name,
    setName,
    owner,
    setOwner,
    setPickedRelease,
    setSelected,
    setup,
    setSetup,
    computes,
    sizeIndex,
    setSizeIndex,
    setGpuMode,
    gpuCount,
    setGpuCount,
    gpuDevices,
    setGpuDevices,
    gpuTraits,
    setGpuTraits,
    setPlaced,
    requested,
    setPicked,
    hostId,
    setHostName,
    hostName,
    target,
    hostArch,
    releases,
    offered,
    release,
    releaseInfo,
    catalog,
    placement,
    mttyHost,
    gpuCountShown,
    gpuModeShown,
    gpuProblem,
    readyHosts,
    canSpan,
    pciInspection,
    pciDevices,
    occupiedPci,
    pciPicked,
    togglePci,
    components,
    estimated,
    plan,
    releaseFields,
    previewBody,
    releasePlan,
    bucketErrors,
    mutation,
    duplicate,
    capacity,
    remaining,
    overBudget,
    targetError,
    noHosts,
    hostUnavailable,
  };
}

type Form = ReturnType<typeof useCreateStackboxForm>;

function HostSection({
  hosts,
  buildId,
  hostId,
  target,
  remaining,
  noHosts,
  mutation,
  setPicked,
  setHostName,
  close,
}: Pick<
  Form,
  | "hosts"
  | "buildId"
  | "hostId"
  | "target"
  | "remaining"
  | "noHosts"
  | "mutation"
  | "setPicked"
  | "setHostName"
> & { close: () => void }) {
  return (
    <div>
      <span className="field-label">실행 호스트</span>
      {noHosts ? (
        <div className="warning-notice">
          등록된 호스트가 없습니다.{" "}
          <Link to="/hosts" className="text-link" onClick={close}>
            Hosts
          </Link>
          에서 로컬 호스트나 원격 서버를 등록하고 환경 준비를 마치세요.
        </div>
      ) : (
        <>
          <SelectInput
            value={hostId ?? ""}
            onChange={(value) => {
              setPicked(value);
              setHostName(undefined);
            }}
            disabled={mutation.isPending || !hosts.data}
            label="실행 호스트"
            items={(hosts.data ?? []).map((h) => {
              const ready = hostReady(h, buildId);
              return {
                value: h.id,
                label: `${hostLabel(h)}${ready ? "" : remoteAgentNeedsUpdate(h) ? " · 실행기 업데이트 필요" : " · 준비 필요"}`,
                // Keep the current choice selectable so a preselected host that went stale still renders.
                disabled: !ready && h.id !== hostId,
              };
            })}
          />
          <p className="field-hint mt-2">
            {target?.kind === "local"
              ? "coordinator(stackboxd) 머신에서 VM을 실행합니다"
              : "선택한 서버에서 VM을 실행합니다"}
            {remaining !== null && ` · 여유 ${memory(Math.max(0, remaining))}`}
          </p>
        </>
      )}
    </div>
  );
}

function IdOwnerFields({
  name,
  setName,
  owner,
  setOwner,
  duplicate,
  idInvalid,
  mutation,
}: Pick<
  Form,
  | "name"
  | "setName"
  | "owner"
  | "setOwner"
  | "duplicate"
  | "idInvalid"
  | "mutation"
>) {
  const hintId = useId();
  const idError = idInvalid
    ? "소문자·숫자·하이픈만 쓰고, 처음과 끝은 소문자나 숫자여야 합니다 (최대 48자)."
    : duplicate
      ? "이미 사용 중인 Stackbox ID입니다."
      : undefined;
  return (
    <div className="grid gap-4 sm:grid-cols-2">
      <label className="field">
        <span>
          Stackbox ID{" "}
          <span className="field-required" aria-hidden="true">
            *
          </span>
        </span>
        <Input
          value={name}
          onValueChange={setName}
          className="input font-mono"
          placeholder="dev-openstack"
          autoFocus
          required
          minLength={1}
          maxLength={48}
          pattern={"[a-z0-9]([a-z0-9\\-]{0,46}[a-z0-9])?"}
          aria-invalid={idError ? true : undefined}
          aria-describedby={hintId}
          disabled={mutation.isPending}
        />
        <small
          id={hintId}
          className={idError ? "field-error" : undefined}
          role={idError ? "alert" : undefined}
        >
          {idError ?? "소문자, 숫자, 하이픈 · 최대 48자"}
        </small>
      </label>
      <label className="field">
        <span>
          담당자 <span className="optional">선택</span>
        </span>
        <Input
          value={owner}
          onValueChange={setOwner}
          className="input"
          placeholder="이름 또는 팀"
          maxLength={256}
          disabled={mutation.isPending}
        />
        <small>환경을 관리하는 담당자를 표시합니다.</small>
      </label>
    </div>
  );
}

function VmSetupSection({
  setup,
  setSetup,
  sizeIndex,
  setSizeIndex,
  mutation,
}: Pick<
  Form,
  "setup" | "setSetup" | "sizeIndex" | "setSizeIndex" | "mutation"
>) {
  return (
    <>
      <div>
        <span className="field-label">VM 구성</span>
        <SelectInput
          value={setup}
          onChange={setSetup}
          disabled={mutation.isPending}
          label="VM 구성"
          items={[1, 2, 3].map((n) => ({
            value: String(n),
            label: `Control + Compute ${n}대`,
          }))}
        />
        <p className="field-hint mt-2">
          control은 API·DB·네트워크, compute는 Nova 인스턴스를 실행합니다.
        </p>
      </div>
      <div>
        <span className="field-label">Compute VM 사양</span>
        <SelectInput
          value={String(sizeIndex)}
          onChange={(value) => setSizeIndex(Number(value))}
          disabled={mutation.isPending}
          label="Compute VM 사양"
          items={computeSizes.map(({ name, size }, index) => ({
            value: String(index),
            label: `${name} · ${size.cpus} vCPU · 메모리 ${memory(size.memory_mib)} · 디스크 ${memory(size.disk_mib)}`,
          }))}
        />
        <p className="field-hint mt-2">
          compute VM마다 같은 사양이 적용됩니다 (약 0.8 GiB는 시스템용).
        </p>
      </div>
    </>
  );
}

function GpuModeSelect({
  gpuModeShown,
  setGpuMode,
  mutation,
  release,
  mttyHost,
}: Pick<
  Form,
  "gpuModeShown" | "setGpuMode" | "mutation" | "release" | "mttyHost"
>) {
  return (
    <SelectInput
      value={gpuModeShown}
      onChange={(value) => setGpuMode(value as GpuMode | "none")}
      disabled={mutation.isPending}
      label="GPU 모드"
      items={[
        { value: "none", label: "없음" },
        {
          value: "simulated",
          label: "simulated · 표준 VGPU (2025.1+)",
          disabled: !releaseAtLeast(release, "2025.1"),
        },
        {
          value: "mtty",
          label: `mtty · 커널 mdev (2025.1+)${mttyHost ? "" : " · 호스트 준비 필요"}`,
          disabled: !releaseAtLeast(release, "2025.1") || !mttyHost,
        },
      ]}
    />
  );
}

function GpuSection({
  gpuModeShown,
  setGpuMode,
  mutation,
  release,
  mttyHost,
  gpuCount,
  setGpuCount,
  gpuDevices,
  setGpuDevices,
  gpuTraits,
  setGpuTraits,
  gpuCountShown,
  gpuProblem,
}: Pick<
  Form,
  | "gpuModeShown"
  | "setGpuMode"
  | "mutation"
  | "release"
  | "mttyHost"
  | "gpuCount"
  | "setGpuCount"
  | "gpuDevices"
  | "setGpuDevices"
  | "gpuTraits"
  | "setGpuTraits"
  | "gpuCountShown"
  | "gpuProblem"
>) {
  return (
    <div>
      {gpuModeShown === "none" ? (
        <div>
          <span className="field-label">GPU</span>
          <GpuModeSelect
            gpuModeShown={gpuModeShown}
            setGpuMode={setGpuMode}
            mutation={mutation}
            release={release}
            mttyHost={mttyHost}
          />
        </div>
      ) : (
        <div className="grid gap-3 sm:grid-cols-2">
          <div className="field">
            <span>GPU</span>
            <GpuModeSelect
              gpuModeShown={gpuModeShown}
              setGpuMode={setGpuMode}
              mutation={mutation}
              release={release}
              mttyHost={mttyHost}
            />
          </div>
          <label className="field">
            <span>GPU 수량 (compute마다)</span>
            <Input
              value={gpuCount}
              onValueChange={setGpuCount}
              className="input"
              type="number"
              min={1}
              max={24}
              required
              disabled={mutation.isPending}
            />
          </label>
          {gpuModeShown === "simulated" && (
            <>
              <label className="field">
                <span>가짜 GPU 장치 수 (compute마다)</span>
                <Input
                  value={gpuDevices}
                  onValueChange={setGpuDevices}
                  className="input"
                  type="number"
                  min={1}
                  max={gpuCountShown}
                  disabled={mutation.isPending}
                />
              </label>
              <label className="field">
                <span>flavor가 요구할 trait (쉼표 구분)</span>
                <Input
                  value={gpuTraits}
                  onValueChange={setGpuTraits}
                  className="input font-mono"
                  type="text"
                  placeholder="CUSTOM_STACKBOX_VGPU"
                  disabled={mutation.isPending}
                />
              </label>
            </>
          )}
        </div>
      )}
      <p className="field-hint mt-2">
        실제 GPU가 아닌 가상 장치입니다. GPU stackbox는 클린 설치됩니다.
      </p>
      {gpuProblem && <div className="warning-notice mt-2">{gpuProblem}</div>}
    </div>
  );
}

function PciSection({
  pciDevices,
  occupiedPci,
  pciPicked,
  togglePci,
  mutation,
  pciInspection,
}: Pick<
  Form,
  "pciDevices" | "occupiedPci" | "pciPicked" | "togglePci" | "mutation"
> & { pciInspection: NonNullable<Form["pciInspection"]> }) {
  return (
    <div>
      {pciDevices.length > 0 && pciInspection.pci_passthrough_available ? (
        <>
          <span className="field-label">PCI 패스스루 (compute-1)</span>
          <PciDevicePicker
            devices={pciDevices}
            occupied={occupiedPci}
            picked={pciPicked}
            onToggle={togglePci}
            disabled={mutation.isPending}
          />
          <p className="field-hint mt-2">
            PCI 장치는 compute-1에 연결되며, PCI가 연결된 stackbox는 스냅샷을
            만들 수 없습니다. 장치 하나는 stackbox 하나만 쓸 수 있습니다.
          </p>
        </>
      ) : (
        <p className="field-hint">
          {pciDevices.length === 0
            ? "compute-1 호스트에 vfio-pci로 바인딩된 PCI 장치가 없어 PCI 패스스루를 쓸 수 없습니다."
            : "compute-1 호스트가 PCI 패스스루를 준비하지 않아 장치를 고를 수 없습니다. Hosts에서 점검하세요."}
        </p>
      )}
    </div>
  );
}

function PlacementSection({
  coordinator,
  hostId,
  readyHosts,
  computes,
  placement,
  setPicked,
  setHostName,
  setPlaced,
  mutation,
}: Pick<
  Form,
  | "coordinator"
  | "hostId"
  | "readyHosts"
  | "computes"
  | "placement"
  | "setPicked"
  | "setHostName"
  | "setPlaced"
  | "mutation"
>) {
  return (
    <div>
      <span className="field-label">VM 배치</span>
      <div className="grid gap-3 sm:grid-cols-2">
        {/* The control VM's host is the stackbox's host, the same choice as 실행 호스트. */}
        <SelectInput
          value={hostId ?? ""}
          onChange={(value) => {
            setPicked(value);
            setHostName(undefined);
          }}
          disabled={mutation.isPending}
          label="control 호스트"
          items={readyHosts.map((h) => ({
            value: h.id,
            label: `control · ${hostLabel(h)}`,
          }))}
        />
        {Array.from({ length: computes }, (_, i) => {
          const node = `compute-${i + 1}`;
          return (
            <SelectInput
              key={node}
              value={placement[node] ?? hostId ?? ""}
              onChange={(value) =>
                setPlaced((current) => ({
                  ...current,
                  [node]: value,
                }))
              }
              disabled={mutation.isPending}
              label={`${node} 호스트`}
              items={readyHosts.map((h) => ({
                value: h.id,
                label: `${node} · ${hostLabel(h)}${h.id === hostId ? " (control과 같은 호스트)" : ""}`,
              }))}
            />
          );
        })}
      </div>
      <p className="field-hint mt-2">
        control VM의 호스트는 위의 실행 호스트와 같습니다. 다른 호스트에 둔
        compute VM은 coordinator의 relay(
        {coordinator.data?.relay_url})를 거쳐 control VM과 같은 망에 연결되며,
        링크는 종단 간 암호화됩니다.
      </p>
    </div>
  );
}

function ReleaseSection({
  releases,
  release,
  releaseInfo,
  offered,
  hostArch,
  hostId,
  bucketErrors,
  setPickedRelease,
  mutation,
}: Pick<
  Form,
  | "releases"
  | "release"
  | "releaseInfo"
  | "offered"
  | "hostArch"
  | "hostId"
  | "bucketErrors"
  | "setPickedRelease"
  | "mutation"
>) {
  return (
    <div>
      <span className="field-label">OpenStack 릴리스</span>
      {releases.isPending ? (
        <Loading compact label="릴리스를 불러오는 중" />
      ) : releases.error ? (
        <ErrorNotice
          error={releases.error}
          retry={() => void releases.refetch()}
        />
      ) : (
        <>
          <SelectInput
            value={release ?? ""}
            onChange={setPickedRelease}
            disabled={mutation.isPending}
            label="OpenStack 릴리스"
            items={offered.map((r) => ({
              value: r.release,
              label: releaseLabel(r, hostArch),
              // A selected release that the new host cannot run stays in the list so
              // the warning below can name it; it is still not choosable here.
              disabled: !runsOn(r, hostArch),
            }))}
          />
          {releaseInfo && hostArch && !runsOn(releaseInfo, hostArch) && (
            <div className="warning-notice mt-2">
              OpenStack {releaseInfo.release}의 이미지는{" "}
              {(releaseInfo.arches ?? []).map(archName).join("/")}용만 있어{" "}
              {archName(hostArch)} 호스트({hostId})에서 만들 수 없습니다. 다른
              릴리스나 호스트를 고르세요.
            </div>
          )}
          <p className="field-hint mt-2">
            템플릿이 있으면 사용하고, 없으면 클린 설치합니다.
          </p>
        </>
      )}
      <BucketNotice errors={bucketErrors} />
    </div>
  );
}

function PlanPreview({
  previewBody,
  releasePlan,
  plan,
  estimated,
  hostId,
  release,
  components,
  remaining,
  advancedSummary,
}: Pick<
  Form,
  | "previewBody"
  | "releasePlan"
  | "plan"
  | "estimated"
  | "hostId"
  | "release"
  | "components"
  | "remaining"
  | "advancedSummary"
>) {
  const need = plan.data?.memory_mib;
  const ratio =
    need !== undefined && remaining !== null && remaining > 0
      ? Math.min(1, need / remaining)
      : undefined;
  return (
    <section className="plan-summary">
      <span className="eyebrow">ENVIRONMENT PLAN</span>
      <dl className="plan-facts">
        <div>
          <dt>호스트</dt>
          <dd className="font-mono">{hostId ?? "—"}</dd>
        </div>
        <div>
          <dt>릴리스</dt>
          <dd>{release ?? "—"}</dd>
        </div>
        <div>
          <dt>서비스</dt>
          <dd>{components.length ? `${components.length}개` : "—"}</dd>
        </div>
        <div>
          <dt>고급 설정</dt>
          <dd>{advancedSummary}</dd>
        </div>
      </dl>
      {ratio !== undefined && remaining !== null && (
        <div className="plan-meter">
          <div
            className={`plan-meter-bar ${ratio >= 1 ? "over" : ratio > 0.8 ? "warn" : ""}`}
            role="meter"
            aria-label="호스트 여유 메모리 대비 예상 사용량"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={Math.round(ratio * 100)}
          >
            <span style={{ width: `${Math.round(ratio * 100)}%` }} />
          </div>
          <small className="muted">
            예상 {memory(need!)} / 호스트 여유 {memory(Math.max(0, remaining))}
          </small>
        </div>
      )}
      {!previewBody ? (
        <p>Stackbox ID를 입력하면 VM마다 어떻게 만들지 미리 보여 줍니다.</p>
      ) : releasePlan.isPending ? (
        <Loading compact label="계획을 확인하는 중" />
      ) : releasePlan.error ? (
        <p className="field-error">{releasePlan.error.message}</p>
      ) : releasePlan.data ? (
        <>
          <ul>
            {[releasePlan.data.control, ...releasePlan.data.computes].map(
              (node) => (
                <li key={node.node}>
                  {node.source === "clean" ? (
                    <Sparkles size={16} />
                  ) : node.source === "bucket" ? (
                    <Download size={16} />
                  ) : (
                    <CopyPlus size={16} />
                  )}{" "}
                  <strong>{node.node}</strong>
                  <span className="muted"> · {node.host_id}</span>:{" "}
                  <span>{sourceLabel(node)}</span>
                  <br />
                  <small className="muted">{node.reason}</small>
                </li>
              ),
            )}
          </ul>
          <p>
            OpenStack {releasePlan.data.release} ·{" "}
            {releasePlan.data.components.join(", ")}
          </p>
          {releasePlan.data.notes
            ?.filter((note) => !note.startsWith(bucketNote))
            .map((note) => (
              <p key={note} className="muted">
                {note}
              </p>
            ))}
        </>
      ) : null}
      {plan.data && (
        <div className="plan-stats">
          <span>
            <Boxes size={17} />
            <strong>{plan.data.nodes.length}</strong> VM
          </span>
          <span>
            <Cpu size={17} />
            <strong>{memory(plan.data.memory_mib)}</strong> 메모리
            {estimated && <small className="muted"> · 추정 포함</small>}
          </span>
          <span>
            <HardDrive size={17} />
            <strong>{memory(plan.data.disk_mib)}</strong> 디스크
          </span>
        </div>
      )}
    </section>
  );
}

function AdvancedSettings({
  open,
  onToggle,
  summary,
  children,
}: {
  open: boolean;
  onToggle: () => void;
  summary: string;
  children: ReactNode;
}) {
  const bodyId = useId();
  return (
    <section className="advanced-settings">
      <h4 className="advanced-head">
        <button
          type="button"
          className="advanced-toggle"
          aria-expanded={open}
          aria-controls={bodyId}
          onClick={onToggle}
        >
          <ChevronRight
            size={15}
            className={open ? "advanced-chevron open" : "advanced-chevron"}
            aria-hidden="true"
          />
          <span>고급 설정</span>
          <span className="advanced-badge">{summary}</span>
        </button>
      </h4>
      <div id={bodyId} className="advanced-body" hidden={!open}>
        {open && children}
      </div>
    </section>
  );
}

export function CreateStackboxForm({
  close,
  onPending,
  initialHost,
}: {
  close: () => void;
  onPending: (pending: boolean) => void;
  initialHost?: string;
}) {
  const {
    coordinator,
    hosts,
    buildId,
    name,
    setName,
    owner,
    setOwner,
    setPickedRelease,
    setSelected,
    setup,
    setSetup,
    computes,
    sizeIndex,
    setSizeIndex,
    setGpuMode,
    gpuCount,
    setGpuCount,
    gpuDevices,
    setGpuDevices,
    gpuTraits,
    setGpuTraits,
    setPlaced,
    requested,
    setPicked,
    hostId,
    setHostName,
    hostName,
    target,
    hostArch,
    releases,
    offered,
    release,
    releaseInfo,
    catalog,
    placement,
    mttyHost,
    gpuCountShown,
    gpuModeShown,
    gpuProblem,
    readyHosts,
    canSpan,
    pciInspection,
    pciDevices,
    occupiedPci,
    pciPicked,
    togglePci,
    components,
    estimated,
    plan,
    releaseFields,
    previewBody,
    releasePlan,
    bucketErrors,
    mutation,
    duplicate,
    remaining,
    overBudget,
    targetError,
    noHosts,
    hostUnavailable,
    idInvalid,
    externalMissing,
    advancedSummary,
    blockReason,
  } = useCreateStackboxForm({ close, onPending, initialHost });
  const [advancedPicked, setAdvancedPicked] = useState(false);
  const reasonId = useId();
  // A GPU problem the user must read keeps the section open.
  const advancedOpen = advancedPicked || Boolean(gpuProblem);
  return (
    <Modal
      title="새 stackbox 만들기"
      description="선택한 구성으로 VM을 만들고 OpenStack 서비스를 설치합니다."
      className="create-modal"
      closeDisabled={mutation.isPending}
    >
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (blockReason || !releaseFields || !plan.data) return;
          if (hostUnavailable) return;
          mutation.mutate({
            ...releaseFields,
            id: name,
            ...(owner.trim() ? { owner: owner.trim() } : {}),
          });
        }}
      >
        <div className="modal-body">
          <div className="modal-form">
            <HostSection
              hosts={hosts}
              buildId={buildId}
              hostId={hostId}
              target={target}
              remaining={remaining}
              noHosts={noHosts}
              mutation={mutation}
              setPicked={setPicked}
              setHostName={setHostName}
              close={close}
            />
            <IdOwnerFields
              name={name}
              setName={setName}
              owner={owner}
              setOwner={setOwner}
              duplicate={duplicate}
              idInvalid={idInvalid}
              mutation={mutation}
            />
            <VmSetupSection
              setup={setup}
              setSetup={setSetup}
              sizeIndex={sizeIndex}
              setSizeIndex={setSizeIndex}
              mutation={mutation}
            />
            <ReleaseSection
              releases={releases}
              release={release}
              releaseInfo={releaseInfo}
              offered={offered}
              hostArch={hostArch}
              hostId={hostId}
              bucketErrors={bucketErrors}
              setPickedRelease={setPickedRelease}
              mutation={mutation}
            />
            <fieldset className="field-group">
              <legend className="field-label">OpenStack 서비스</legend>
              <div className="component-options">
                {catalog.data?.components.map((c) => {
                  const included = components.includes(c.id);
                  // A dependency of another selection stays on until that selection is removed.
                  const neededBy = catalog.data.components
                    .filter(
                      (other) =>
                        other.id !== c.id &&
                        requested.includes(other.id) &&
                        resolveComponents(catalog.data.components, [
                          other.id,
                        ]).includes(c.id),
                    )
                    .map((other) => componentLabel(other.id));
                  const forCompute = c.id === "nova";
                  const locked =
                    c.required ||
                    !c.available ||
                    forCompute ||
                    neededBy.length > 0;
                  return (
                    <label
                      className={`component-option ${included ? "selected" : ""} ${!c.available ? "unavailable" : ""}`}
                      key={c.id}
                      title={c.reason ?? undefined}
                    >
                      <Checkbox.Root
                        checked={included}
                        disabled={locked || mutation.isPending}
                        onCheckedChange={(checked) =>
                          setSelected((current) =>
                            checked
                              ? [...current, c.id]
                              : current.filter((id) => id !== c.id),
                          )
                        }
                        className="checkbox"
                      >
                        <Checkbox.Indicator>
                          <Check size={14} strokeWidth={3} />
                        </Checkbox.Indicator>
                      </Checkbox.Root>
                      <span className="component-text">
                        <span className="component-head">
                          <strong>{componentLabel(c.id)}</strong>
                          <span className="component-badge">
                            {c.required
                              ? "필수"
                              : !c.available
                                ? c.min_release
                                  ? `${c.min_release}+`
                                  : "준비 중"
                                : forCompute
                                  ? "Compute VM에 필요"
                                  : neededBy.length
                                    ? `${neededBy.join("·")}에 필요`
                                    : "선택"}
                          </span>
                        </span>
                        <small>{componentInfo[c.id]?.description}</small>
                      </span>
                    </label>
                  );
                })}
              </div>
              <p className="field-hint mt-2">
                의존성은 자동으로 포함됩니다. Nova를 뺀 서비스와 DB·메시지 큐는
                control VM의 컨테이너로 실행됩니다.
              </p>
            </fieldset>
            <label className="field">
              <span>
                외부 접속 호스트{" "}
                <span className="field-required" aria-hidden="true">
                  *
                </span>
              </span>
              <Input
                value={hostName}
                onValueChange={setHostName}
                className="input font-mono"
                required
                maxLength={253}
                placeholder="localhost"
                aria-invalid={externalMissing ? true : undefined}
                disabled={mutation.isPending}
              />
              <small>
                OpenStack public URL에 사용할 VM 호스트의 DNS 이름 또는 IPv4
                주소
              </small>
            </label>
            <AdvancedSettings
              open={advancedOpen}
              onToggle={() => setAdvancedPicked(!advancedOpen)}
              summary={advancedSummary}
            >
              <GpuSection
                gpuModeShown={gpuModeShown}
                setGpuMode={setGpuMode}
                mutation={mutation}
                release={release}
                mttyHost={mttyHost}
                gpuCount={gpuCount}
                setGpuCount={setGpuCount}
                gpuDevices={gpuDevices}
                setGpuDevices={setGpuDevices}
                gpuTraits={gpuTraits}
                setGpuTraits={setGpuTraits}
                gpuCountShown={gpuCountShown}
                gpuProblem={gpuProblem}
              />
              {computes > 0 && pciInspection && (
                <PciSection
                  pciInspection={pciInspection}
                  pciDevices={pciDevices}
                  occupiedPci={occupiedPci}
                  pciPicked={pciPicked}
                  togglePci={togglePci}
                  mutation={mutation}
                />
              )}
              {canSpan && (
                <PlacementSection
                  coordinator={coordinator}
                  hostId={hostId}
                  readyHosts={readyHosts}
                  computes={computes}
                  placement={placement}
                  setPicked={setPicked}
                  setHostName={setHostName}
                  setPlaced={setPlaced}
                  mutation={mutation}
                />
              )}
            </AdvancedSettings>
            {(catalog.isPending || plan.isPending) && !plan.data && (
              <Loading compact label="리소스 계획 계산 중" />
            )}
            {(catalog.error || plan.error || targetError) && (
              <ErrorNotice
                error={catalog.error || plan.error || targetError}
                retry={() => {
                  void catalog.refetch();
                  void plan.refetch();
                  void coordinator.refetch();
                  void hosts.refetch();
                }}
              />
            )}
            {overBudget && (
              <div className="warning-notice">
                예약 가능한 메모리가 부족합니다. 현재 여유:{" "}
                {memory(Math.max(0, remaining ?? 0))}. 다른 stackbox를
                삭제하거나 호스트의 예약 한도를 조절하세요.
              </div>
            )}
            {target && hostUnavailable && (
              <div className="warning-notice">
                {hostNotice(target, buildId)}
              </div>
            )}
            {mutation.error && <ErrorNotice error={mutation.error} />}
          </div>
          <aside className="modal-aside" aria-label="생성 계획">
            <PlanPreview
              previewBody={previewBody}
              releasePlan={releasePlan}
              plan={plan}
              estimated={estimated}
              hostId={hostId}
              release={release}
              components={components}
              remaining={remaining}
              advancedSummary={advancedSummary}
            />
          </aside>
        </div>
        <div className="modal-footer">
          {blockReason && !mutation.isPending ? (
            <span
              id={reasonId}
              className="modal-footer-note submit-reason flex items-center gap-1.5"
            >
              <TriangleAlert size={16} aria-hidden="true" />
              {blockReason}
            </span>
          ) : (
            <span className="modal-footer-note flex items-center gap-1.5">
              <ShieldCheck size={16} />
              {`Stackbox 전용 VM ${computes + 1}대와 내부망`}
            </span>
          )}
          <div className="flex gap-2">
            <Dialog.Close render={<Button disabled={mutation.isPending} />}>
              취소
            </Dialog.Close>
            <Button
              type="submit"
              variant="primary"
              loading={mutation.isPending}
              disabled={Boolean(blockReason)}
              aria-describedby={blockReason ? reasonId : undefined}
            >
              {!mutation.isPending && <Plus size={16} />}
              {mutation.isPending ? "생성 요청 중" : "Stackbox 만들기"}
            </Button>
          </div>
        </div>
      </form>
    </Modal>
  );
}
export function DeployStackboxDialog({
  stackbox,
  lastJob,
  inMenu = false,
}: {
  stackbox: Stackbox;
  lastJob?: Job;
  /** Rendered as an overflow-menu item instead of the page's primary button. */
  inMenu?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [from, setFrom] = useState<Phase>("prepare");
  const client = useQueryClient();
  const mutation = useMutation({
    mutationFn: () => api.deploy(stackbox.id, from),
    onSuccess: async () => {
      await refresh(client);
      setOpen(false);
    },
  });
  const validNodes =
    isDeployableStackbox(stackbox) && stackboxNodesRunning(stackbox);
  // Kolla came with the control template; such a stackbox only gains computes. A control VM
  // created clean still installs OpenStack on itself.
  const restoredControl =
    awaitsCompute(stackbox) && Boolean(stackbox.snapshot_id);
  const allowed =
    ["created", "failed", "ready"].includes(stackbox.status) &&
    validNodes &&
    !restoredControl &&
    !stackbox.active_job;
  const resumable =
    (lastJob?.status === "failed" || lastJob?.status === "interrupted") &&
    lastJob.kind === "deploy" &&
    Boolean(lastJob.phase);
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(v) => {
        if (!mutation.isPending) {
          setOpen(v);
          if (v) {
            mutation.reset();
            setFrom(resumable ? lastJob!.phase! : "prepare");
          }
        }
      }}
    >
      <Dialog.Trigger
        render={
          inMenu ? (
            <Button disabled={!allowed} />
          ) : (
            <Button variant="primary" disabled={!allowed} />
          )
        }
        title={
          !isDeployableStackbox(stackbox)
            ? "기존 다중 VM Stackbox는 재배포할 수 없습니다. Stackbox를 새로 만드세요."
            : restoredControl
              ? "control 템플릿으로 만든 stackbox에는 아직 compute VM이 없습니다. Compute를 추가하세요."
              : undefined
        }
      >
        <Play size={16} />
        {stackbox.status === "creating"
          ? "VM 생성 중..."
          : stackbox.active_job
            ? "작업 진행 중"
            : resumable
              ? "배포 재개"
              : stackbox.status === "ready"
                ? "다시 배포"
                : "OpenStack 배포"}
      </Dialog.Trigger>
      <Modal
        title={resumable ? "OpenStack 배포 재개" : "OpenStack 배포"}
        description="Kolla 단계별 진행 상황과 로그를 실시간으로 확인할 수 있습니다."
        closeDisabled={mutation.isPending}
      >
        <form
          onSubmit={(event) => {
            event.preventDefault();
            mutation.mutate();
          }}
        >
          <div className="modal-body space-y-5">
            <div className="action-context">
              <Boxes size={20} />
              <div>
                <strong className="font-mono">{stackbox.id}</strong>
                <p>
                  {stackboxComponents(stackbox).map(componentLabel).join(" · ")}{" "}
                  배포
                </p>
              </div>
            </div>
            <label className="field">
              <span>시작 단계</span>
              <SelectInput
                label="배포 시작 단계"
                value={from}
                onChange={setFrom}
                items={phases.map((p) => ({
                  value: p.id,
                  label: `${p.label} — ${p.description}`,
                }))}
                disabled={mutation.isPending}
              />
            </label>
            <p className="field-hint">
              처음 배포할 때는 Prepare부터 시작하세요. 실패한 배포는 저장된
              단계부터 재개할 수 있습니다. 설정을 바꿨다면 configure부터
              재개하세요. 호스트당 배포는 한 번에 하나씩 실행됩니다.
            </p>
            {mutation.error && <ErrorNotice error={mutation.error} />}
          </div>
          <div className="modal-footer justify-end">
            <Dialog.Close render={<Button disabled={mutation.isPending} />}>
              취소
            </Dialog.Close>
            <Button
              type="submit"
              variant="primary"
              disabled={mutation.isPending}
            >
              {mutation.isPending ? (
                <LoaderCircle size={16} className="animate-spin" />
              ) : (
                <ArrowRight size={16} />
              )}
              배포 시작
            </Button>
          </div>
        </form>
      </Modal>
    </Dialog.Root>
  );
}
export function DeleteStackboxDialog({ stackbox }: { stackbox: Stackbox }) {
  const [open, setOpen] = useState(false);
  const [confirm, setConfirm] = useState("");
  const [forget, setForget] = useState(false);
  const client = useQueryClient();
  const mutation = useMutation({
    mutationFn: () => api.delete(stackbox.id, forget),
    onSuccess: async () => {
      await refresh(client);
      setOpen(false);
    },
  });
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(v) => {
        if (!mutation.isPending) {
          setOpen(v);
          if (v) {
            setConfirm("");
            setForget(false);
            mutation.reset();
          }
        }
      }}
    >
      <Dialog.Trigger
        render={
          <Button
            variant="ghost"
            disabled={
              Boolean(stackbox.active_job) || stackbox.status === "deleted"
            }
            className="delete-trigger"
          />
        }
        aria-label="Stackbox 삭제"
      >
        <Trash2 size={16} />
        Stackbox 삭제
      </Dialog.Trigger>
      <Modal
        title="Stackbox를 삭제할까요?"
        description={
          forget
            ? "이 stackbox의 coordinator 기록만 삭제합니다."
            : "이 stackbox의 모든 VM과 연결된 디스크가 삭제됩니다."
        }
        closeDisabled={mutation.isPending}
      >
        <form
          onSubmit={(event) => {
            event.preventDefault();
            if (confirm === stackbox.id) mutation.mutate();
          }}
        >
          <div className="modal-body space-y-5">
            <div className="warning-notice">
              이 작업은 되돌릴 수 없습니다. 필요한 이미지나 데이터를 먼저
              보관하세요.
            </div>
            <ForgetOption
              checked={forget}
              onChange={setForget}
              disabled={mutation.isPending}
              left="VM과 디스크"
            />
            <div className="field">
              <span>
                확인을 위해 <CopyText value={stackbox.id} /> 입력
              </span>
              <Input
                aria-label={`확인을 위해 ${stackbox.id} 입력`}
                className="input font-mono"
                value={confirm}
                onValueChange={setConfirm}
                placeholder={stackbox.id}
                disabled={mutation.isPending}
                autoComplete="off"
              />
            </div>
            {mutation.error && <ErrorNotice error={mutation.error} />}
          </div>
          <div className="modal-footer justify-end">
            <Dialog.Close render={<Button disabled={mutation.isPending} />}>
              취소
            </Dialog.Close>
            <Button
              type="submit"
              variant="danger"
              disabled={confirm !== stackbox.id || mutation.isPending}
            >
              {mutation.isPending ? (
                <LoaderCircle size={16} className="animate-spin" />
              ) : (
                <Trash2 size={16} />
              )}
              {forget ? "기록만 삭제" : "Stackbox 삭제"}
            </Button>
          </div>
        </form>
      </Modal>
    </Dialog.Root>
  );
}

/** Re-checks a deployed stackbox's services after its VM started from disk; nothing is deployed. */
export function CheckServicesButton({
  stackbox,
  deployed,
}: {
  stackbox: Stackbox;
  deployed: boolean;
}) {
  const client = useQueryClient();
  const mutation = useMutation({
    mutationFn: () => api.settle(stackbox.id),
    onSuccess: () => {
      refresh(client);
      toast.success(`'${stackbox.id}' 서비스 확인을 시작했습니다. 결과는 Jobs에서 볼 수 있습니다.`);
    },
    onError: (error) =>
      toast.error(`서비스 확인에 실패했습니다: ${error.message}`),
  });
  const allowed =
    deployed &&
    !stackbox.active_job &&
    isDeployableStackbox(stackbox) &&
    ["created", "broken", "ready"].includes(stackbox.status) &&
    stackboxNodesRunning(stackbox);
  return (
    <Button
      onClick={() => mutation.mutate()}
      disabled={!allowed || mutation.isPending}
      title={
        deployed
          ? "VM을 다시 시작한 뒤 서비스가 응답하는지 확인합니다. 배포는 다시 실행하지 않습니다."
          : "배포를 한 번 완료한 stackbox에서 사용할 수 있습니다."
      }
    >
      {mutation.isPending ? (
        <LoaderCircle size={16} className="animate-spin" />
      ) : (
        <RefreshCw size={16} />
      )}
      서비스 확인
    </Button>
  );
}
