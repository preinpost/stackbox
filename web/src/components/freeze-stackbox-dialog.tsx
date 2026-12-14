import { Dialog } from "@base-ui/react/dialog";
import { Input } from "@base-ui/react/input";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { LoaderCircle, Snowflake } from "lucide-react";
import { useState } from "react";
import {
  api,
  hostQuery,
  hostsQuery,
  snapshotsQuery,
  type Stackbox,
} from "../api/client";
import {
  awaitsCompute,
  stackboxNodesRunning,
  isDeployableStackbox,
  isMultiNodeStackbox,
  snapshotHost,
} from "../lib";
import { Button, ErrorNotice, Modal, SelectInput } from "./ui";
import { idPattern, refresh, useDialog } from "./snapshot-dialog-shared";

/** VMs of a deployed multi-node stackbox that can be frozen as templates: the control VM,
 * while every VM runs on the stackbox's own host, and every compute VM (local or on a share
 * host, which keeps its own template snapshot). */
export const templateNodes = (stackbox: Stackbox) =>
  stackbox.status === "ready" && isMultiNodeStackbox(stackbox)
    ? [
        ...(stackbox.shares?.length ? [] : ["control"]),
        ...(stackbox.plan?.nodes ?? [])
          .filter((spec) => spec.role === "compute" && spec.index)
          .map((spec) => `compute-${spec.index}`),
      ]
    : [];
export const templateLabel = (node: string) =>
  node === "control" ? "control (control 템플릿)" : `${node} (compute 템플릿)`;

/** A PCI stackbox's compute-1 holds a device the snapshot does not carry, so it is never frozen. */
export const hasPciPassthrough = (stackbox: Stackbox) =>
  (stackbox.plan?.pci_devices?.length ?? 0) > 0;

/** Multi-host stackboxes can only freeze one compute template at a time (when ready). */
export const canFreeze = (stackbox: Stackbox, hostIds: string[] = []) =>
  !hasPciPassthrough(stackbox) &&
  Boolean(stackbox.host_id && hostIds.includes(stackbox.host_id)) &&
  (!stackbox.shares?.length || stackbox.status === "ready") &&
  !stackbox.active_job &&
  Boolean(stackbox.plan && stackbox.exposure) &&
  isDeployableStackbox(stackbox) &&
  ["created", "ready", "failed"].includes(stackbox.status) &&
  stackboxNodesRunning(stackbox);

export function FreezeStackboxDialog({ stackbox }: { stackbox: Stackbox }) {
  const client = useQueryClient();
  const hosts = useQuery(hostsQuery()).data;
  const coordinator = useQuery(hostQuery());
  // The stackbox's host keeps the snapshot, and its architecture decides where it boots.
  const stackboxHost = hosts?.find((h) => h.id === stackbox.host_id);
  const local = stackboxHost?.kind === "local";
  const snapshots = useQuery(snapshotsQuery());
  const templates = templateNodes(stackbox);
  // A stackbox without computes yet or spanning hosts cannot be frozen whole.
  const whole = !awaitsCompute(stackbox) && !stackbox.shares?.length;
  const initialNode = whole ? "" : (templates[0] ?? "control");
  const [node, setNode] = useState(initialNode);
  const suggest = (node: string) =>
    node
      ? `${stackbox.id.slice(0, 36)}-${node}-tpl`
      : `${stackbox.id.slice(0, 42)}-${stackbox.status === "ready" ? "clean" : "base"}`;
  const suggested = suggest(initialNode);
  const [id, setId] = useState(suggested);
  const [note, setNote] = useState("");
  const pci = hasPciPassthrough(stackbox);
  const mutation = useMutation({
    mutationFn: () =>
      api.freeze(stackbox.id, {
        id,
        ...(note.trim() ? { note: note.trim() } : {}),
        ...(node ? { node } : {}),
      }),
    onSuccess: async () => {
      await refresh(client);
      dialog.setOpen(false);
    },
  });
  const dialog = useDialog(mutation.isPending, () => {
    setNode(initialNode);
    setId(suggested);
    setNote("");
    mutation.reset();
  });
  const duplicate = snapshots.data?.some((s) => s.id === id);
  return (
    <Dialog.Root open={dialog.open} onOpenChange={dialog.onOpenChange}>
      <Dialog.Trigger
        render={
          <Button
            disabled={
              !canFreeze(
                stackbox,
                hosts?.map((h) => h.id),
              )
            }
          />
        }
        title={
          pci
            ? "PCI 패스스루 stackbox는 스냅샷을 지원하지 않습니다."
            : !stackboxHost
              ? "stackbox의 호스트가 등록되어 있지 않아 얼릴 수 없습니다."
              : stackbox.shares?.length
                ? local
                  ? "compute VM을 템플릿으로 얼립니다. 다른 호스트의 compute 스냅샷은 그 호스트에 저장됩니다."
                  : `compute VM을 템플릿으로 얼립니다. ${stackboxHost.id}의 compute는 ${stackboxHost.id}에, 다른 호스트의 compute 스냅샷은 그 호스트에 저장됩니다.`
                : local
                  ? "VM을 스냅샷으로 얼려둡니다."
                  : `VM을 스냅샷으로 얼려 ${stackboxHost.id}에 둡니다.`
        }
      >
        <Snowflake size={16} />
        얼리기
      </Dialog.Trigger>
      {pci && (
        <p className="field-hint">
          PCI 패스스루 stackbox는 스냅샷을 지원하지 않습니다.
        </p>
      )}
      <Modal
        title="Stackbox 얼리기"
        description="VM의 디스크를 스냅샷으로 저장합니다. 이 스냅샷으로 같은 환경의 stackbox를 빠르게 만들 수 있습니다."
        closeDisabled={mutation.isPending}
      >
        <form
          onSubmit={(event) => {
            event.preventDefault();
            if (!duplicate) mutation.mutate();
          }}
        >
          <div className="modal-body space-y-5">
            <div className="action-context">
              <Snowflake size={20} />
              <div>
                <strong className="font-mono">
                  {node ? `${stackbox.id}-${node}` : stackbox.id}
                </strong>
                <p>
                  {node === "control"
                    ? "control VM 하나를 control 템플릿으로 저장합니다. 이 템플릿으로 compute 없는 stackbox를 만든 뒤 compute를 추가해 클러스터를 조립합니다."
                    : node
                      ? "이 compute VM 하나를 compute 템플릿으로 저장합니다. 같은 서비스와 릴리스의 stackbox에 compute를 빠르게 추가할 때 씁니다."
                      : stackbox.status === "ready"
                        ? "배포된 OpenStack을 그대로 저장합니다. 복원한 stackbox는 바로 Ready가 됩니다."
                        : "OpenStack 배포 전 상태입니다. 복원한 stackbox는 VM 준비됨 상태로 시작합니다."}
                </p>
              </div>
            </div>
            {templates.length > 0 && (
              <label className="field">
                <span>대상</span>
                <SelectInput
                  label="얼릴 대상"
                  value={node}
                  onChange={(value) => {
                    setNode(value);
                    setId(suggest(value));
                  }}
                  items={[
                    ...(whole ? [{ value: "", label: "stackbox 전체" }] : []),
                    ...templates.map((suffix) => ({
                      value: suffix,
                      label: templateLabel(suffix),
                    })),
                  ]}
                  disabled={mutation.isPending}
                />
              </label>
            )}
            <label className="field">
              <span>스냅샷 ID</span>
              <Input
                autoFocus
                value={id}
                onValueChange={setId}
                className="input font-mono"
                required
                maxLength={48}
                pattern={idPattern}
                disabled={mutation.isPending}
              />
              <small>소문자, 숫자, 하이픈 · 최대 48자</small>
              {duplicate && (
                <small className="field-error">
                  이미 사용 중인 스냅샷 ID입니다.
                </small>
              )}
            </label>
            <label className="field">
              <span>
                메모 <span className="optional">선택</span>
              </span>
              <Input
                value={note}
                onValueChange={setNote}
                className="input"
                placeholder="예: Nova·Neutron 포함 clean 설치"
                maxLength={512}
                disabled={mutation.isPending}
              />
            </label>
            {node === "control" ? (
              <div className="warning-notice">
                stackbox 전체처럼 compute를 먼저 멈추고 control을 먼저 켜지만,
                control VM만 저장합니다. 원본 stackbox의 OpenStack은 바꾸지
                않습니다. 인스턴스가 있는 stackbox는 얼릴 수 없습니다. 이
                템플릿으로 만든 stackbox는 원본의 compute 등록(nova-compute,
                placement, Neutron agent)을 지우고 compute 없이 시작합니다.
              </div>
            ) : node ? (
              <div className="warning-notice">
                {node}만 잠시 정지했다가 다시 시작합니다. 인스턴스가 있는
                compute는 템플릿으로 얼릴 수 없습니다. 노드 identity(Nova
                compute_id, machine-id, OVS system-id)는 템플릿으로 compute를
                추가할 때 지워집니다.
              </div>
            ) : (
              <div className="warning-notice">
                데이터베이스를 깨끗하게 저장하기 위해 VM을 잠시 정지했다가 다시
                시작합니다. 여러 VM stackbox는 compute를 먼저 멈추고 control을
                먼저 켭니다. 서비스가 다시 응답할 때까지 몇 분 정도 걸립니다. 이
                스냅샷은{" "}
                {snapshotHost(
                  local || !stackboxHost?.inspection
                    ? {
                        arch: coordinator.data?.arch ?? undefined,
                        platform: coordinator.data?.os,
                      }
                    : {
                        arch: stackboxHost.inspection.arch,
                        platform: stackboxHost.inspection.os,
                      },
                )}
                에서만 복원할 수 있습니다.
                {!local &&
                  stackboxHost &&
                  ` 원본은 ${stackboxHost.id}에 두고, 다른 호스트에서 쓸 때 사본을 복사합니다.`}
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
              disabled={mutation.isPending || duplicate}
            >
              {mutation.isPending ? (
                <LoaderCircle size={16} className="animate-spin" />
              ) : (
                <Snowflake size={16} />
              )}
              얼리기 시작
            </Button>
          </div>
        </form>
      </Modal>
    </Dialog.Root>
  );
}
