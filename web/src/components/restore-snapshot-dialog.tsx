import { Dialog } from "@base-ui/react/dialog";
import { Input } from "@base-ui/react/input";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { CopyPlus, LoaderCircle, Snowflake } from "lucide-react";
import { useEffect, useState } from "react";
import {
  api,
  stackboxesQuery,
  hostQuery,
  hostsQuery,
  type Snapshot,
} from "../api/client";
import {
  componentLabel,
  hostLabel,
  hostNotice,
  hostReady,
  memory,
  remoteAgentNeedsUpdate,
  snapshotHost,
  snapshotOrigin,
} from "../lib";
import { PciDevicePicker, occupiedPciOn, pciSelectable } from "./pci-picker";
import { Button, ErrorNotice, Modal, SelectInput } from "./ui";
import { idPattern, refresh, useDialog } from "./snapshot-dialog-shared";

export function RestoreSnapshotDialog({
  snapshot,
  foreignArch = false,
}: {
  snapshot: Snapshot;
  foreignArch?: boolean;
}) {
  const client = useQueryClient();
  const navigate = useNavigate();
  const stackboxes = useQuery(stackboxesQuery());
  const coordinator = useQuery(hostQuery());
  const buildId = coordinator.data?.build_id;
  const hosts = useQuery(hostsQuery()).data;
  const originId = snapshotOrigin(snapshot, hosts);
  const hostArchOf = (h: NonNullable<typeof hosts>[number]) =>
    h.inspection?.arch ??
    (h.kind === "local" ? coordinator.data?.arch : undefined);
  const archCompatible = (h: NonNullable<typeof hosts>[number]) => {
    const arch = hostArchOf(h);
    return !arch || arch === snapshot.arch;
  };
  const hasCopy = (h: NonNullable<typeof hosts>[number]) =>
    Boolean(snapshot.copies?.some((c) => c.host_id === h.id));
  const originRegistered = Boolean(
    originId && hosts?.some((h) => h.id === originId),
  );
  // Default to the host keeping the original when registered and ready, else the first
  // ready host of the same architecture (preferring one that already has a copy).
  const defaultHost =
    hosts?.find(
      (h) => h.id === originId && hostReady(h, buildId) && archCompatible(h),
    ) ??
    hosts?.find(
      (h) => hasCopy(h) && hostReady(h, buildId) && archCompatible(h),
    ) ??
    hosts?.find((h) => hostReady(h, buildId) && archCompatible(h)) ??
    hosts?.find((h) => h.id === originId) ??
    hosts?.find((h) => archCompatible(h)) ??
    hosts?.[0];
  const [pickedHost, setPickedHost] = useState<string>();
  const target = hosts?.find((h) => h.id === pickedHost) ?? defaultHost;
  // PCI devices go to compute-1, which only a multi-node snapshot holds. They are chosen on the
  // restore host; a choice is dropped whenever that host changes.
  const [pickedPci, setPickedPci] = useState<string[]>([]);
  useEffect(() => {
    setPickedPci([]);
  }, [target?.id]);
  const pciInspection = target?.inspection;
  const pciDevices = pciInspection?.pci_devices ?? [];
  const pciShown =
    (snapshot.plan.computes ?? 0) > 0 &&
    pciInspection?.pci_passthrough_available === true &&
    pciDevices.length > 0;
  const occupiedPci = occupiedPciOn(stackboxes.data, target?.id);
  const pciSend = pciShown
    ? pickedPci.filter((bdf) => {
        const device = pciDevices.find((d) => d.bdf === bdf);
        return !!device && pciSelectable(device, occupiedPci.get(bdf));
      })
    : [];
  const [id, setId] = useState("");
  const [owner, setOwner] = useState("");
  const [editedHostName, setEditedHostName] = useState<string>();
  const defaultExternalHost = (h?: NonNullable<typeof hosts>[number]) => {
    if (!h || h.kind === "local") return "localhost";
    return /^[a-z0-9.-]+$/i.test(h.address) ? h.address : "localhost";
  };
  const hostName = editedHostName ?? defaultExternalHost(target);
  const mutation = useMutation({
    mutationFn: () =>
      api.create({
        id,
        host_id: target?.id,
        snapshot_id: snapshot.id,
        external_host: hostName,
        ...(owner.trim() ? { owner: owner.trim() } : {}),
        ...(pciSend.length ? { pci_devices: pciSend } : {}),
      }),
    onSuccess: async (job) => {
      await refresh(client);
      dialog.setOpen(false);
      await navigate({
        to: "/stackboxes/$stackboxId",
        params: { stackboxId: job.stackbox_id },
      });
    },
  });
  const dialog = useDialog(mutation.isPending, () => {
    setPickedHost(undefined);
    setPickedPci([]);
    setId("");
    setOwner("");
    setEditedHostName(undefined);
    mutation.reset();
  });
  const duplicate = stackboxes.data?.some((f) => f.id === id);
  const capacity = target?.capacity;
  const remaining = capacity
    ? capacity.memory_budget_mib - capacity.memory_reserved_mib
    : null;
  const targetArch = target ? hostArchOf(target) : undefined;
  const targetWrongArch = Boolean(targetArch && targetArch !== snapshot.arch);
  const targetIsOrigin = Boolean(target && target.id === originId);
  const targetHasCopy = Boolean(target && hasCopy(target));
  const needsCopy = Boolean(target && !targetIsOrigin && !targetHasCopy);
  const copyBlockedByOrigin = Boolean(
    target &&
    !targetIsOrigin &&
    !targetHasCopy &&
    !originRegistered &&
    !snapshot.archive?.bucket,
  );
  const needsMtty = snapshot.plan.gpu?.mode === "mtty";
  const mttyMissing = Boolean(
    needsMtty && target && target.inspection?.mtty_available !== true,
  );
  const hostMissing = !target || !hostReady(target, buildId);
  const overBudget = remaining !== null && snapshot.plan.memory_mib > remaining;
  const anyCompatibleHost = hosts
    ? hosts.some((h) => archCompatible(h))
    : !foreignArch;
  const ready =
    ["ready", "exporting"].includes(snapshot.status) && anyCompatibleHost;
  const control = snapshot.template === "control";
  const canSubmit =
    !duplicate &&
    !overBudget &&
    !hostMissing &&
    !targetWrongArch &&
    !copyBlockedByOrigin &&
    !mttyMissing;
  return (
    <Dialog.Root open={dialog.open} onOpenChange={dialog.onOpenChange}>
      <Dialog.Trigger render={<Button variant="primary" disabled={!ready} />}>
        <CopyPlus size={16} />
        Stackbox 만들기
      </Dialog.Trigger>
      <Modal
        title={
          control
            ? "Control 템플릿에서 stackbox 만들기"
            : "스냅샷에서 stackbox 만들기"
        }
        description={
          control
            ? "얼려둔 control VM만 복사해 compute 없는 stackbox로 시작합니다. 원본의 compute 등록은 지워지고, Compute 추가로 compute-1부터 clean 설치하거나 compute 템플릿에서 붙입니다."
            : "얼려둔 VM을 복사해 새 stackbox로 시작합니다. OpenStack을 다시 설치하지 않습니다."
        }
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
              <Snowflake size={20} />
              <div>
                <strong className="font-mono">{snapshot.id}</strong>
                <p>
                  {snapshot.plan.components.map(componentLabel).join(" · ")} ·{" "}
                  {memory(snapshot.plan.memory_mib)}
                  {control
                    ? " · control VM만, compute 0대"
                    : snapshot.deployed
                      ? " · 배포 완료"
                      : " · 배포 전"}
                </p>
                <p>
                  {snapshotHost(snapshot)}에서 얼린 게스트 ·{" "}
                  {target
                    ? `${target.id}에 복원합니다`
                    : "복원할 호스트를 선택하세요"}
                </p>
              </div>
            </div>
            <div className="field">
              <span>실행 호스트</span>
              {hosts?.length ? (
                <>
                  <SelectInput
                    label="실행 호스트"
                    value={target?.id ?? ""}
                    onChange={(value) => {
                      setPickedHost(value);
                      setEditedHostName(undefined);
                    }}
                    disabled={mutation.isPending}
                    items={hosts.map((h) => {
                      const readyHost = hostReady(h, buildId);
                      const compatible = archCompatible(h);
                      const arch = hostArchOf(h);
                      const note = !compatible
                        ? `${arch} · 아키텍처 다름`
                        : !readyHost
                          ? remoteAgentNeedsUpdate(h)
                            ? "실행기 업데이트 필요"
                            : "준비 필요"
                          : h.id === originId
                            ? "원본 보관"
                            : hasCopy(h)
                              ? "사본 보관"
                              : "복사 후 복원";
                      return {
                        value: h.id,
                        label: `${hostLabel(h)} · ${note}`,
                        disabled:
                          (!readyHost || !compatible) && h.id !== target?.id,
                      };
                    })}
                  />
                  <small>
                    {remaining !== null &&
                      `여유 메모리 ${memory(Math.max(0, remaining))}`}
                    {needsCopy
                      ? `${remaining !== null ? " · " : ""}${
                          snapshot.archive?.bucket
                            ? `버킷(${snapshot.archive.bucket})에서 내려받은 뒤 복원합니다`
                            : "원본 호스트에서 복사한 뒤 복원합니다"
                        }`
                      : ""}
                  </small>
                </>
              ) : (
                <div className="warning-notice">
                  등록된 호스트가 없습니다. Hosts에서 호스트를 먼저 등록하고
                  환경 준비를 마치세요.
                </div>
              )}
            </div>
            <div className="grid gap-4 sm:grid-cols-2">
              <label className="field">
                <span>
                  Stackbox ID <span className="field-required">*</span>
                </span>
                <Input
                  autoFocus
                  value={id}
                  onValueChange={setId}
                  className="input font-mono"
                  placeholder="dev-openstack"
                  required
                  maxLength={48}
                  pattern={idPattern}
                  disabled={mutation.isPending}
                />
                {duplicate && (
                  <small className="field-error">
                    이미 사용 중인 Stackbox ID입니다.
                  </small>
                )}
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
              </label>
            </div>
            <label className="field">
              <span>외부 접속 호스트</span>
              <Input
                value={hostName}
                onValueChange={setEditedHostName}
                className="input font-mono"
                required
                maxLength={253}
                disabled={mutation.isPending}
              />
              <small>
                새 stackbox의 public 포트로 OpenStack 서비스 카탈로그를 다시
                등록합니다.
              </small>
            </label>
            {pciShown && (
              <div>
                <span className="field-label">PCI 패스스루 (compute-1)</span>
                <PciDevicePicker
                  devices={pciDevices}
                  occupied={occupiedPci}
                  picked={pciSend}
                  onToggle={(bdf, on) =>
                    setPickedPci((current) =>
                      on
                        ? [...current, bdf]
                        : current.filter((picked) => picked !== bdf),
                    )
                  }
                  disabled={mutation.isPending}
                />
                <p className="field-hint mt-2">
                  선택한 PCI 장치를 compute-1에 연결하고 Nova PCI 설정을 반영해
                  복원합니다. PCI가 연결된 Stackbox는 스냅샷을 만들 수 없습니다.
                </p>
              </div>
            )}
            {targetWrongArch && (
              <div className="warning-notice">
                이 스냅샷은 {snapshot.arch}에서 얼렸습니다. 선택한 호스트(
                {target?.id}, {targetArch})에서는 복원할 수 없습니다.
              </div>
            )}
            {mttyMissing && (
              <div className="warning-notice">
                이 스냅샷은 mtty GPU를 사용합니다. 선택한 호스트({target?.id})는
                mtty 커널 검증을 마치지 않았습니다.
              </div>
            )}
            {copyBlockedByOrigin && (
              <div className="warning-notice">
                원본을 보관하던 호스트({snapshot.host_id ?? "로컬 호스트"})가
                등록되어 있지 않아 복사할 수 없습니다. 원본 호스트를 다시
                등록하거나 이미 사본이 있는 호스트를 선택하세요.
              </div>
            )}
            {overBudget && (
              <div className="warning-notice">
                예약 가능한 메모리가 부족합니다. 현재 여유:{" "}
                {memory(Math.max(0, remaining ?? 0))}.
              </div>
            )}
            {hostMissing && (
              <div className="warning-notice">
                {target
                  ? hostNotice(target, buildId)
                  : snapshot.host_id
                    ? `스냅샷 원본은 ${snapshot.host_id}에 있습니다. Hosts에서 이 호스트를 다시 등록하세요.`
                    : "Hosts에서 호스트를 등록하고 환경 준비를 마치세요."}
              </div>
            )}
            {mutation.error && <ErrorNotice error={mutation.error} />}
          </div>
          <div className="modal-footer justify-end">
            <Dialog.Close render={<Button disabled={mutation.isPending} />}>
              취소
            </Dialog.Close>
            <Button
              type="submit"
              variant="primary"
              disabled={mutation.isPending || !canSubmit}
            >
              {mutation.isPending ? (
                <LoaderCircle size={16} className="animate-spin" />
              ) : (
                <CopyPlus size={16} />
              )}
              Stackbox 만들기
            </Button>
          </div>
        </form>
      </Modal>
    </Dialog.Root>
  );
}
