import { Dialog } from "@base-ui/react/dialog";
import { Input } from "@base-ui/react/input";
import { useMutation } from "@tanstack/react-query";
import { LoaderCircle, RadioTower } from "lucide-react";
import { useState } from "react";
import { api } from "../../api/client";
import { Button, CopyText, ErrorNotice, Modal } from "../ui";

export function RegisterAgentHostDialog({
  onRegistered,
  card,
}: {
  onRegistered: (id: string) => Promise<void>;
  /** When set, the trigger renders as an empty-state choice card with this hint. */
  card?: string;
}) {
  const [open, setOpen] = useState(false);
  const [id, setId] = useState("");
  const register = useMutation({
    mutationFn: () => api.registerAgentHost(id),
    onSuccess: (registered) => onRegistered(registered.host.id),
  });
  const token = register.data?.token;
  const command = token
    ? `STACKBOX_AGENT_TOKEN=${token} stackbox agent connect <coordinator URL>`
    : "";
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(next) => {
        if (register.isPending) return;
        setOpen(next);
        if (!next) {
          // The token is not shown again once the dialog closes.
          register.reset();
          setId("");
        }
      }}
    >
      {card ? (
        <Dialog.Trigger
          render={<button type="button" className="host-choice" />}
        >
          <span className="host-choice-icon" aria-hidden>
            <RadioTower size={16} strokeWidth={1.7} />
          </span>
          <span className="host-choice-text">
            <strong>에이전트 호스트 등록</strong>
            <small aria-hidden>{card}</small>
          </span>
        </Dialog.Trigger>
      ) : (
        <Dialog.Trigger render={<Button />}>
          <RadioTower size={16} />
          에이전트 호스트 등록
        </Dialog.Trigger>
      )}
      {open && (
        <Modal
          title={token ? `${id} 에이전트 연결` : "에이전트 호스트 등록"}
          description={
            token
              ? "호스트에서 아래 명령을 실행하면 coordinator로 접속합니다. 토큰은 지금만 표시됩니다."
              : "호스트의 에이전트가 coordinator로 직접 접속합니다. SSH나 열린 포트가 필요 없어 NAT 뒤의 머신이나 클라우드에 둔 coordinator에도 연결할 수 있습니다."
          }
          closeDisabled={register.isPending}
        >
          {token ? (
            <div className="modal-body space-y-4">
              <label className="field">
                <span>실행할 명령</span>
                <code className="agent-command">{command}</code>
                <CopyText value={command} hideValue name="실행 명령" />
              </label>
              <p className="field-hint">
                <code>&lt;coordinator URL&gt;</code>에는 호스트에서 접근할 수
                있는 stackboxd 주소(예: <code>https://stackbox.example</code>)를
                넣으세요. 호스트에는 같은 빌드의 <code>stackbox</code>
                (Linux 서버는 <code>stackbox-agent connect</code>)이 필요합니다.
                호스트의 에이전트가 연결되면 환경 준비를 자동으로 시작합니다.
                이미 준비된 호스트는 다시 시작하지 않으며, 실패하면 호스트
                목록의 &lsquo;환경 준비&rsquo; 버튼으로 다시 시도하세요.
              </p>
              <div className="modal-footer justify-end">
                <Dialog.Close render={<Button variant="primary" />}>
                  완료
                </Dialog.Close>
              </div>
            </div>
          ) : (
            <form
              onSubmit={(event) => {
                event.preventDefault();
                register.mutate();
              }}
            >
              <div className="modal-body space-y-4">
                <label className="field">
                  <span>호스트 ID</span>
                  <Input
                    autoFocus
                    value={id}
                    onValueChange={setId}
                    className="input font-mono"
                    placeholder="edge-01"
                    required
                    maxLength={48}
                    pattern="[a-z0-9]([a-z0-9-]{0,46}[a-z0-9])?"
                    disabled={register.isPending}
                  />
                </label>
                {register.error && <ErrorNotice error={register.error} />}
              </div>
              <div className="modal-footer justify-end">
                <Dialog.Close render={<Button disabled={register.isPending} />}>
                  취소
                </Dialog.Close>
                <Button
                  type="submit"
                  variant="primary"
                  disabled={register.isPending || !id}
                >
                  {register.isPending && (
                    <LoaderCircle size={16} className="animate-spin" />
                  )}
                  등록하고 토큰 받기
                </Button>
              </div>
            </form>
          )}
        </Modal>
      )}
    </Dialog.Root>
  );
}

/** The host's state as its last attempt to reach it saw it. A host that stopped answering
 * reads as disconnected, and an old check as unconfirmed, never as Ready. */
