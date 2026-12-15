import { Dialog } from "@base-ui/react/dialog";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { LoaderCircle, Snowflake, Trash2 } from "lucide-react";
import { useState } from "react";
import { api, busySnapshot, type Snapshot } from "../api/client";
import { Button, CopyText, ErrorNotice, ForgetOption, Modal } from "./ui";
import { refresh, useDialog } from "./snapshot-dialog-shared";

export function DeleteSnapshotDialog({ snapshot }: { snapshot: Snapshot }) {
  const client = useQueryClient();
  const [forget, setForget] = useState(false);
  const [left, setLeft] = useState<string[]>([]);
  const mutation = useMutation({
    mutationFn: () => api.deleteSnapshot(snapshot.id, forget),
    onSuccess: async (removed) => {
      await refresh(client);
      // The snapshot is gone either way; say which hosts kept their copy.
      if (removed.copies_left?.length) setLeft(removed.copies_left);
      else dialog.setOpen(false);
    },
  });
  const dialog = useDialog(mutation.isPending, () => {
    setForget(false);
    setLeft([]);
    mutation.reset();
  });
  return (
    <Dialog.Root open={dialog.open} onOpenChange={dialog.onOpenChange}>
      <Dialog.Trigger
        render={
          <Button
            variant="ghost"
            disabled={busySnapshot(snapshot)}
            className="delete-trigger"
          />
        }
        aria-label={`${snapshot.id} 스냅샷 삭제`}
      >
        <Trash2 size={16} />
      </Dialog.Trigger>
      <Modal
        title="스냅샷을 삭제할까요?"
        description={
          forget
            ? "이 스냅샷의 coordinator 기록만 삭제합니다. 이 스냅샷으로 만든 stackbox에는 영향이 없습니다."
            : "이 호스트에 저장된 스냅샷 디스크를 삭제합니다. 이 스냅샷으로 만든 stackbox에는 영향이 없습니다."
        }
        closeDisabled={mutation.isPending}
      >
        <div className="modal-body space-y-5">
          <div className="action-context">
            <Snowflake size={20} />
            <div>
              <strong className="font-mono">{snapshot.id}</strong>
              <p>
                {snapshot.archive
                  ? "내보낸 아카이브는 삭제하지 않습니다."
                  : "내보낸 아카이브가 없습니다. 삭제하면 되돌릴 수 없습니다."}
              </p>
              {snapshot.archive && <CopyText value={snapshot.archive.path} />}
              {!forget && snapshot.copies?.length ? (
                <p>
                  {snapshot.copies.map((copy) => copy.host_id).join(", ")}에 둔
                  사본도 지웁니다.
                </p>
              ) : null}
            </div>
          </div>
          <ForgetOption
            checked={forget}
            onChange={setForget}
            disabled={mutation.isPending}
            left="스냅샷 디스크"
          />
          {mutation.error && <ErrorNotice error={mutation.error} />}
          {left.length > 0 && (
            <div className="warning-notice">
              스냅샷은 삭제했지만 다음 호스트의 사본은 지우지 못했습니다. 그
              호스트에서 직접 지우세요.
              <ul className="mt-1.5 font-mono text-xs">
                {left.map((line) => (
                  <li key={line}>{line}</li>
                ))}
              </ul>
            </div>
          )}
        </div>
        <div className="modal-footer justify-end">
          <Dialog.Close render={<Button disabled={mutation.isPending} />}>
            {left.length ? "닫기" : "취소"}
          </Dialog.Close>
          <Button
            variant="danger"
            disabled={mutation.isPending || left.length > 0}
            onClick={() => mutation.mutate()}
          >
            {mutation.isPending ? (
              <LoaderCircle size={16} className="animate-spin" />
            ) : (
              <Trash2 size={16} />
            )}
            {forget ? "기록만 삭제" : "스냅샷 삭제"}
          </Button>
        </div>
      </Modal>
    </Dialog.Root>
  );
}
