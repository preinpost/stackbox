import { Checkbox } from "@base-ui/react/checkbox";
import { Dialog } from "@base-ui/react/dialog";
import { useQuery } from "@tanstack/react-query";
import { Check, LoaderCircle, Terminal, Trash2 } from "lucide-react";
import { useState } from "react";
import { fetchHostPciHelperRemove, type RemoteHost } from "../../api/client";
import { CopyCommandButton } from "../host-pci";
import { Button, ErrorNotice, Loading, Modal } from "../ui";
import { agentBuildMismatch, MSB_REQUIRED_VERSION } from "../../lib";

function RemoveHelperPanel({ host }: { host: RemoteHost }) {
  const script = useQuery({
    queryKey: ["host-pci-helper-remove", host.id],
    queryFn: () => fetchHostPciHelperRemove(host.id),
    staleTime: Infinity,
    retry: false,
  });
  return (
    <div className="remote-pci-helper">
      <p className="field-hint">
        PCI 헬퍼(stackbox-vfio-bind)와 sudoers 규칙을 이 호스트에 설치했다면,
        호스트의 root 셸에서 아래 스크립트를 직접 실행하세요. 이 화면은
        스크립트를 실행하지 않습니다. 등록 해제 후에는 이 주소를 조회할 수
        없으니 먼저 복사해 두세요.
      </p>
      {script.isFetching && <Loading compact label="스크립트 준비 중" />}
      {script.error && <ErrorNotice error={script.error} />}
      {script.data && (
        <>
          <pre className="remote-pci-script" aria-label="헬퍼 제거 스크립트">
            <code>{script.data.script}</code>
          </pre>
          <div className="remote-pci-helper-foot">
            <span>
              <code>{script.data.sudoers_path}</code>
              <code>{script.data.helper_path}</code>
            </span>
            <CopyCommandButton
              label="스크립트 복사"
              value={script.data.script}
            />
          </div>
        </>
      )}
    </div>
  );
}

export function HostActionDialog({
  host,
  kind,
  disabled,
  disabledReason,
  stackboxes,
  snapshots = 0,
  coordinatorBuildId,
  open: openProp,
  onOpenChange,
  run,
}: {
  host: RemoteHost;
  kind: "prepare" | "remove";
  disabled: boolean;
  stackboxes: number;
  /** Snapshots whose original this host keeps: the ones frozen there, and on the local
   * host also imported and older ones. */
  snapshots?: number;
  coordinatorBuildId?: string;
  /** Optional controlled state, so an inline call to action can open the dialog. */
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  /** Why the trigger is disabled. */
  disabledReason?: string;
  run: (
    purge: boolean,
    deleteSnapshots: boolean,
    removeFiles: boolean,
    allVms: boolean,
  ) => Promise<unknown>;
}) {
  const [innerOpen, setInnerOpen] = useState(false);
  const open = openProp ?? innerOpen;
  const setOpen = (next: boolean) => {
    setInnerOpen(next);
    onOpenChange?.(next);
  };
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<unknown>();
  const prepare = kind === "prepare";
  // The local and dial-in hosts run their own agent and need no SSH installation.
  const local = host.kind !== "ssh";
  const place = host.kind === "local" ? "로컬 호스트" : "이 호스트";
  const [purge, setPurge] = useState(true);
  // Off by default: a snapshot that was never exported cannot be recovered.
  const [deleteSnapshots, setDeleteSnapshots] = useState(false);
  // Off by default: the host's golden image and msb are reused by the next registration.
  const [removeFiles, setRemoveFiles] = useState(false);
  // Off by default: other stackbox coordinators may share this host and still use their VMs.
  const [allVms, setAllVms] = useState(false);
  const mismatch =
    !prepare && agentBuildMismatch(host.agent?.artifact, coordinatorBuildId);
  // A mismatched agent cannot clean up, so the disabled box also means records only.
  const purging = purge && !mismatch;
  // The files go only with the VMs: without a purge the host keeps everything it holds.
  const filesShown = purging && removeFiles;
  // Only with the VMs too, and then the other coordinators' VMs go as well.
  const allVmsShown = purging && allVms;
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(next) => {
        if (!pending) setOpen(next);
      }}
    >
      <Dialog.Trigger
        render={
          <Button
            variant={prepare ? "primary" : "ghost"}
            disabled={disabled}
            title={disabled ? disabledReason : undefined}
          />
        }
      >
        {prepare ? <Terminal size={16} /> : <Trash2 size={16} />}
        {prepare ? "환경 준비" : "등록 해제"}
      </Dialog.Trigger>
      {open && (
        <Modal
          title={`${host.id} ${prepare ? "환경 준비" : "등록 해제"}`}
          description={
            prepare
              ? local
                ? `${place}에서 다음 작업을 실행합니다.`
                : "이 서버에서 다음 작업을 실행합니다."
              : local
                ? `Coordinator에 저장된 ${place}의 호스트 정보를 삭제합니다. 필요하면 ${place}의 stackbox VM과 디스크도 함께 정리합니다.`
                : "Coordinator에 저장된 호스트 정보와 인증 정보를 삭제합니다. 필요하면 이 호스트의 VM과 디스크도 함께 정리합니다."
          }
          closeDisabled={pending}
        >
          <div className="modal-body space-y-4">
            {prepare && local ? (
              <>
                <ol className="remote-prepare-list">
                  <li>
                    msb {MSB_REQUIRED_VERSION} 설치, 낮은 버전이면 업그레이드
                  </li>
                  <li>
                    stackbox 게스트 커널(VFIO · mdev · mtty 내장) 설치, 이
                    호스트에 설치할 수 없으면 기본 커널로 진행
                  </li>
                  <li>가상화 확인</li>
                  <li>
                    512 MiB 시험 VM을 그 커널로 부팅 → 커널·GPU 기능 확인 → 시험
                    VM 삭제
                  </li>
                </ol>
                <p className="field-hint">
                  golden image는 첫 Stackbox를 만들 때 msb가 Rocky Linux 10
                  이미지로 빌드합니다. 패키지를 내려받느라 첫 생성이 몇 분 더
                  걸릴 수 있습니다.
                </p>
              </>
            ) : prepare ? (
              <>
                <ol className="remote-prepare-list">
                  <li>
                    msb {MSB_REQUIRED_VERSION} 설치, 낮은 버전이면 업그레이드
                  </li>
                  <li>
                    stackbox 게스트 커널을 이 호스트의 아키텍처용으로 업로드하고
                    sha256 확인
                  </li>
                  <li>
                    512 MiB 시험 VM을 그 커널로 부팅 → 커널·GPU 기능 확인 → 시험
                    VM 삭제
                  </li>
                  <li>
                    이 빌드의 단일 VM Stackbox 실행기 업로드 · SHA256 · 프로토콜
                    확인 (환경 준비 하나로 끝납니다)
                  </li>
                </ol>
                <p className="field-hint">
                  Linux, 동일 CPU 아키텍처, /dev/kvm 접근, 가용 메모리 768 MiB와
                  디스크 8 GiB 이상이 필요합니다. golden image는 첫 Stackbox를
                  만들 때 msb가 빌드하므로 Docker는 필요 없습니다.
                </p>
              </>
            ) : (
              <>
                {agentBuildMismatch(
                  host.agent?.artifact,
                  coordinatorBuildId,
                ) && (
                  <div className="warning-notice">
                    설치된 Stackbox 실행기가 coordinator와 다른 빌드입니다
                    {` (${host.agent?.artifact?.build_id || "버전 미상"} ≠ ${coordinatorBuildId})`}
                    . VM 정리는 새 실행기가 필요하므로, 먼저 환경 준비를 다시
                    실행하거나 이 옵션을 끄고 기록만 지우세요.
                  </div>
                )}
                <label className="checkbox-row">
                  <Checkbox.Root
                    checked={purging}
                    disabled={mismatch}
                    onCheckedChange={(checked) => setPurge(checked === true)}
                    className="checkbox"
                  >
                    <Checkbox.Indicator>
                      <Check size={14} strokeWidth={3} />
                    </Checkbox.Indicator>
                  </Checkbox.Root>
                  <span>
                    이 호스트의 Stackbox {stackboxes}개와 VM·디스크도 삭제
                    <small>
                      {stackboxes > 0
                        ? "stackbox를 순서대로 삭제한 뒤, 실행기가 보관 중인 남은 VM까지 정리합니다."
                        : "남아 있는 예약 VM이 있으면 함께 정리합니다."}
                    </small>
                  </span>
                </label>
                <label className="checkbox-row">
                  <Checkbox.Root
                    checked={allVmsShown}
                    disabled={!purging}
                    onCheckedChange={(checked) => setAllVms(checked === true)}
                    className="checkbox"
                  >
                    <Checkbox.Indicator>
                      <Check size={14} strokeWidth={3} />
                    </Checkbox.Indicator>
                  </Checkbox.Root>
                  <span>
                    다른 stackbox가 이 서버에 만든 VM도 삭제
                    <small>
                      {purging
                        ? "이 coordinator가 예약하지 않은 VM까지 모두 지웁니다. 그 VM의 stackbox는 이 서버에서 동작하지 않게 되며, 되돌릴 수 없습니다."
                        : "VM 삭제를 켜야 선택할 수 있습니다. 끄면 이 coordinator의 VM만 지웁니다."}
                    </small>
                  </span>
                </label>
                {allVmsShown && (
                  <div className="warning-notice">
                    다른 coordinator의 stackbox가 이 서버에서 쓰는 VM과 디스크가
                    모두 삭제됩니다.
                  </div>
                )}
                {snapshots > 0 && (
                  <label className="checkbox-row">
                    <Checkbox.Root
                      checked={purging && deleteSnapshots}
                      disabled={!purging}
                      onCheckedChange={(checked) =>
                        setDeleteSnapshots(checked === true)
                      }
                      className="checkbox"
                    >
                      <Checkbox.Indicator>
                        <Check size={14} strokeWidth={3} />
                      </Checkbox.Indicator>
                    </Checkbox.Root>
                    <span>
                      {host.kind === "local"
                        ? `스냅샷 ${snapshots}개도 삭제`
                        : `이 호스트에서 얼린 스냅샷 ${snapshots}개도 삭제`}
                      <small>
                        {purging && deleteSnapshots
                          ? "내보내지 않은 스냅샷은 되돌릴 수 없습니다. 다른 호스트에 복사한 사본도 함께 지웁니다."
                          : host.kind === "local"
                            ? `스냅샷은 ${place}에 남고, 지우려면 ${place}를 다시 등록해야 합니다.`
                            : "스냅샷은 이 호스트에 남습니다. 다시 등록할 때까지는 다른 호스트에 복사해 둔 사본으로만 stackbox를 만들 수 있습니다."}
                      </small>
                    </span>
                  </label>
                )}
                <label className="checkbox-row">
                  <Checkbox.Root
                    checked={filesShown}
                    disabled={!purging}
                    onCheckedChange={(checked) =>
                      setRemoveFiles(checked === true)
                    }
                    className="checkbox"
                  >
                    <Checkbox.Indicator>
                      <Check size={14} strokeWidth={3} />
                    </Checkbox.Indicator>
                  </Checkbox.Root>
                  <span>
                    {host.kind === "ssh"
                      ? "호스트에 남은 stackbox 파일도 제거"
                      : "골든 이미지 그룹도 제거"}
                    <small>
                      {!purging
                        ? "VM 삭제를 켜야 선택할 수 있습니다. 파일은 VM보다 나중에 지웁니다."
                        : `${
                            host.kind === "ssh"
                              ? "골든 이미지 그룹, stackbox가 처음 설치한 msb(다른 샌드박스가 없을 때만), ~/.local/share/stackbox를 지웁니다. 직접 설치한 msb와 다른 파일은 남깁니다."
                              : host.kind === "local"
                                ? "골든 이미지 그룹만 지웁니다. 이 머신의 msb와 ~/.local/share/stackbox는 코디네이터가 쓰므로 남깁니다."
                                : "골든 이미지 그룹만 지웁니다. msb와 ~/.local/share/stackbox는 SSH가 없어 호스트에서 직접 지워야 합니다."
                          }${
                            allVms
                              ? ""
                              : " 다른 stackbox의 VM이 이 서버에 남아 있으면 이 파일들은 지우지 않습니다. 다른 stackbox의 VM도 지울 때만 지웁니다."
                          }`}
                    </small>
                  </span>
                </label>
                {filesShown && <RemoveHelperPanel host={host} />}
                <p className="field-hint">
                  {purging
                    ? `stackbox가 만든 VM과 디스크만 지웁니다. ${local ? place : "이 서버"}에서 직접 만든 msb 샌드박스는 그대로 둡니다.`
                    : local
                      ? `호스트 기록만 지웁니다. ${place}의 VM·디스크는 남습니다.`
                      : "호스트 기록과 인증 정보만 지웁니다. 서버의 VM·디스크는 남습니다."}
                </p>
              </>
            )}
            {error ? <ErrorNotice error={error} /> : null}
          </div>
          <div className="modal-footer justify-end">
            <Dialog.Close render={<Button disabled={pending} />}>
              취소
            </Dialog.Close>
            <Button
              disabled={pending}
              variant={prepare ? "primary" : "danger"}
              onClick={async () => {
                setPending(true);
                setError(undefined);
                try {
                  await run(
                    !prepare && purging,
                    !prepare && purging && deleteSnapshots,
                    !prepare && filesShown,
                    !prepare && allVmsShown,
                  );
                  setOpen(false);
                } catch (e) {
                  setError(e);
                } finally {
                  setPending(false);
                }
              }}
            >
              {pending && <LoaderCircle size={16} className="animate-spin" />}
              {prepare ? "준비 작업 시작" : "등록 해제"}
            </Button>
          </div>
        </Modal>
      )}
    </Dialog.Root>
  );
}
