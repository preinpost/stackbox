import { Dialog } from "@base-ui/react/dialog";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Cpu, LoaderCircle, Lock, Plus, RefreshCw } from "lucide-react";
import { useState } from "react";
import {
  api,
  hostQuery,
  hostsQuery,
  stackboxesQuery,
  snapshotsQuery,
  type Job,
  type Snapshot,
  type Stackbox,
} from "../api/client";
import {
  hostLabel,
  hostReady,
  isDeployableStackbox,
  isMultiNodeStackbox,
  memory,
  snapshotOrigin,
} from "../lib";
import { Button, ErrorNotice, Modal, SelectInput } from "./ui";
import { PciDevicePicker, occupiedPciOn, pciSelectable } from "./pci-picker";
import { refresh } from "./stackbox-shared";

/** Compute templates a new compute of `stackbox` can boot from: a compute VM of the stackbox's
 * OpenStack release with the same services. A template of another release is never an
 * option — its containers could not join the stackbox's control plane — and the API checks the
 * same rule again when the job starts. */
export const computeTemplatesFor = (
  stackbox: Stackbox,
  snapshots: Snapshot[] = [],
  arch?: string | null,
) => {
  const release = stackbox.plan?.release;
  const components = (stackbox.plan?.components ?? []).join(",");
  return snapshots.filter(
    (s) =>
      s.template === "compute" &&
      ["ready", "exporting"].includes(s.status) &&
      (!arch || s.arch === arch) &&
      s.plan.components.join(",") === components &&
      // A stackbox recorded before releases were kept takes whatever the coordinator installs.
      (!release || s.release === release),
  );
};
export function AddComputeDialog({
  stackbox,
  lastJob,
}: {
  stackbox: Stackbox;
  lastJob?: Job;
}) {
  const resumable =
    lastJob?.kind === "expand" &&
    ["failed", "interrupted"].includes(lastJob.status) &&
    Boolean(lastJob.target_node);
  const [open, setOpen] = useState(false);
  const [hostId, setHostId] = useState(
    lastJob?.target_host ?? stackbox.host_id ?? "",
  );
  const resumedTemplate = resumable ? (lastJob?.snapshot_id ?? "") : "";
  const [mode, setMode] = useState<"clean" | "snapshot">(
    resumedTemplate ? "snapshot" : "clean",
  );
  const [template, setTemplate] = useState(resumedTemplate);
  // PCI devices compute-1 takes; only the first compute of a stackbox can have them.
  const [pciPicked, setPciPicked] = useState<string[]>([]);
  const client = useQueryClient();
  const hosts = useQuery(hostsQuery());
  const coordinator = useQuery(hostQuery());
  const snapshots = useQuery(snapshotsQuery());
  const stackboxes = useQuery(stackboxesQuery());
  // The guest must boot on the new compute's host.
  const templates = computeTemplatesFor(
    stackbox,
    snapshots.data,
    hosts.data?.find((host) => host.id === hostId)?.inspection?.arch ??
      coordinator.data?.arch,
  );
  // A template boots on any host; one without a copy gets it when the job starts.
  const chosen = templates.find((snapshot) => snapshot.id === template);
  const copying = chosen
    ? hostId !== snapshotOrigin(chosen, hosts.data) &&
      !chosen.copies?.some((copy) => copy.host_id === hostId)
    : false;
  const plan = stackbox.plan;
  // Every compute joins the stackbox's own release; it cannot change with the VM being added.
  const release = plan?.release ?? null;
  const computes = plan?.computes ?? 0;
  const next = computes + 1;
  const ready = (hosts.data ?? []).filter((host) =>
    hostReady(host, coordinator.data?.build_id),
  );
  const remote = hostId !== stackbox.host_id;
  const relay = coordinator.data?.relay_url;
  const allowed =
    isDeployableStackbox(stackbox) &&
    // A failed attempt leaves its VM running, and the inventory then no longer matches the
    // plan: the stackbox reads `broken` although the same expansion can go on where it stopped.
    (stackbox.status === "ready" || resumable) &&
    !stackbox.active_job &&
    isMultiNodeStackbox(stackbox) &&
    computes < 3;
  const fromSnapshot = mode === "snapshot";
  // compute-1 alone takes PCI devices, and a resumed expansion keeps the attempt it failed with.
  const pciInspection = hosts.data?.find(
    (host) => host.id === hostId,
  )?.inspection;
  const pciDevices = pciInspection?.pci_devices ?? [];
  const pciShown =
    next === 1 &&
    !resumable &&
    pciInspection?.pci_passthrough_available === true &&
    pciDevices.length > 0;
  const occupiedPci = occupiedPciOn(stackboxes.data, hostId);
  const pciSend = pciShown
    ? pciPicked.filter((bdf) => {
        const device = pciDevices.find((d) => d.bdf === bdf);
        return !!device && pciSelectable(device, occupiedPci.get(bdf));
      })
    : [];
  const canSubmit =
    allowed &&
    Boolean(hostId) &&
    (!remote || Boolean(relay)) &&
    (!fromSnapshot || Boolean(template));
  const mutation = useMutation({
    mutationFn: () =>
      api.addCompute(
        stackbox.id,
        hostId || undefined,
        fromSnapshot ? template : undefined,
        pciSend,
      ),
    onSuccess: async () => {
      await refresh(client);
      setOpen(false);
    },
  });
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(value) => {
        if (!mutation.isPending) {
          setOpen(value);
          if (value) {
            mutation.reset();
            setHostId(lastJob?.target_host ?? stackbox.host_id ?? "");
            setMode(resumedTemplate ? "snapshot" : "clean");
            setTemplate(resumedTemplate);
            setPciPicked([]);
          }
        }
      }}
    >
      <Dialog.Trigger
        render={<Button disabled={!allowed} />}
        title={
          computes >= 3
            ? "한 stackbox에는 compute VM을 3대까지 둘 수 있습니다."
            : !isMultiNodeStackbox(stackbox)
              ? "all-in-one stackbox에는 compute를 추가할 수 없습니다. control과 compute로 이루어진 stackbox를 새로 만드세요."
              : resumable
                ? "실패한 compute 추가를 같은 VM·같은 방식으로 이어서 재시도합니다."
                : "배포가 끝난 stackbox에 다음 compute VM을 추가합니다."
        }
      >
        <Cpu size={16} />
        Compute 추가
      </Dialog.Trigger>
      <Modal
        title={`Compute ${next} 추가`}
        description="control VM은 그대로 두고, 새 compute VM만 준비해 Kolla에 등록합니다."
        closeDisabled={mutation.isPending}
      >
        <form
          onSubmit={(event) => {
            event.preventDefault();
            if (canSubmit) mutation.mutate();
          }}
        >
          <div className="modal-body space-y-5">
            <div className="action-context">
              <Cpu size={20} />
              <div>
                <strong className="font-mono">
                  {stackbox.id}-
                  {resumable && lastJob?.target_node
                    ? lastJob.target_node
                    : `compute-${next}`}
                </strong>
                <p>
                  기존 compute와 같은 크기 · {plan?.compute?.cpus ?? 2} vCPU ·{" "}
                  {memory(plan?.compute?.memory_mib ?? 3072)}
                </p>
              </div>
            </div>
            <div className="field">
              <span>OpenStack 릴리스</span>
              <span className="fixed-release">
                <Lock size={15} />
                OpenStack {release ?? "기록 없음"}
              </span>
              <small>
                stackbox의 릴리스는 바뀌지 않습니다. compute는 같은 릴리스로만
                붙으며, 클린 설치도 이 릴리스로 설치합니다. 다른 릴리스의
                compute 템플릿은 목록에 없고 보내도 거부됩니다.
              </small>
            </div>
            <div className="field">
              <span>설치 방식</span>
              <div className="segmented-control" role="radiogroup">
                {(
                  [
                    { value: "clean", label: "클린 설치" },
                    { value: "snapshot", label: "스냅샷에서" },
                  ] as const
                ).map((item) => (
                  <button
                    key={item.value}
                    type="button"
                    role="radio"
                    aria-checked={mode === item.value}
                    className={`flex-1 ${mode === item.value ? "selected" : ""}`}
                    disabled={mutation.isPending || resumable}
                    onClick={() => {
                      setMode(item.value);
                      if (item.value === "snapshot") {
                        if (!template && templates[0])
                          setTemplate(templates[0].id);
                      }
                    }}
                  >
                    {item.label}
                  </button>
                ))}
              </div>
            </div>
            {fromSnapshot && (
              <label className="field">
                <span>Compute 템플릿</span>
                <SelectInput
                  label="compute 템플릿 스냅샷"
                  value={template}
                  onChange={setTemplate}
                  items={(resumedTemplate && !templates.length
                    ? [{ id: resumedTemplate }]
                    : templates
                  ).map((snapshot) => ({
                    value: snapshot.id,
                    label: snapshot.id,
                  }))}
                  disabled={mutation.isPending || resumable}
                />
                <small>
                  이 stackbox와 같은 릴리스·서비스로 얼린 compute 템플릿만
                  보입니다. 다른 릴리스의 템플릿은 추가할 수 없습니다.
                </small>
              </label>
            )}
            {fromSnapshot && !templates.length && !resumedTemplate && (
              <div className="warning-notice">
                쓸 수 있는 compute 템플릿이 없습니다. 이 stackbox와 같은 릴리스
                {release ? `(OpenStack ${release})` : ""}·서비스로 얼린 compute
                템플릿만 붙일 수 있습니다. 배포된 stackbox의 얼리기에서 compute
                VM 하나를 템플릿으로 얼려두세요.
              </div>
            )}
            <label className="field">
              <span>호스트</span>
              <SelectInput
                label={`compute-${next} 호스트`}
                value={hostId}
                onChange={(value) => {
                  setHostId(value);
                  // Devices belong to one host; a choice made for another is dropped.
                  setPciPicked([]);
                }}
                items={ready.map((host) => ({
                  value: host.id,
                  label: hostLabel(host),
                }))}
                disabled={mutation.isPending || resumable}
              />
            </label>
            {pciShown && (
              <div>
                <span className="field-label">PCI 패스스루 (compute-1)</span>
                <PciDevicePicker
                  devices={pciDevices}
                  occupied={occupiedPci}
                  picked={pciSend}
                  onToggle={(bdf, on) =>
                    setPciPicked((current) =>
                      on
                        ? [...current, bdf]
                        : current.filter((picked) => picked !== bdf),
                    )
                  }
                  disabled={mutation.isPending}
                />
                <p className="field-hint mt-2">
                  선택한 PCI 장치를 compute-1에 연결하고 Nova PCI 설정을 반영해
                  추가합니다. PCI가 연결된 Stackbox는 스냅샷을 만들 수 없습니다.
                </p>
              </div>
            )}
            {fromSnapshot && template && hostId && copying && (
              <div className="info-notice">
                <Cpu size={18} />
                <div>
                  이 호스트에는 템플릿 사본이 없어 작업이 먼저 복사합니다.
                  버킷에 올려둔 템플릿이면 호스트가 직접 내려받고, 아니면 이
                  coordinator가 보냅니다. 진행은 작업 로그에 나옵니다.
                </div>
              </div>
            )}
            {remote && !relay && (
              <div className="warning-notice">
                다른 호스트의 compute를 붙이려면 먼저 Hosts에서 호스트 간
                relay를 설정하세요.
              </div>
            )}
            {resumable && (
              <div className="info-notice">
                <RefreshCw size={18} />
                <div>
                  <strong>실패한 확장을 이어서 진행합니다.</strong> 새 VM은 이미
                  만들어졌을 수 있으며, 이 작업은 준비와 Kolla 등록부터 다시
                  실행합니다.
                </div>
              </div>
            )}
            <p className="field-hint">
              새 VM은 stackbox의 링크에 붙고, control VM의 Kolla inventory에
              추가됩니다. 기존 인스턴스는 새 compute로 자동 이동하지 않습니다.
              {fromSnapshot
                ? " 템플릿 디스크로 부팅해 노드 identity를 지우고, 이미지 pull 없이 Kolla reconfigure만 실행합니다."
                : " 다른 호스트를 고르면 중계 링크를 거칩니다."}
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
              disabled={!canSubmit || mutation.isPending}
            >
              {mutation.isPending ? (
                <LoaderCircle size={16} className="animate-spin" />
              ) : (
                <Plus size={16} />
              )}
              추가
            </Button>
          </div>
        </form>
      </Modal>
    </Dialog.Root>
  );
}
