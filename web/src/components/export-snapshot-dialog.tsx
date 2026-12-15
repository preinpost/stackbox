import { Dialog } from "@base-ui/react/dialog";
import { Input } from "@base-ui/react/input";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CloudUpload, Download, LoaderCircle } from "lucide-react";
import { useState } from "react";
import { api, bucketsQuery, hostQuery, type Snapshot } from "../api/client";
import { bucketLocation } from "./bucket-actions";
import { Button, ErrorNotice, Modal, SelectInput } from "./ui";
import { refresh, useDialog, TransferMode } from "./snapshot-dialog-shared";

export function ExportSnapshotDialog({ snapshot }: { snapshot: Snapshot }) {
  const client = useQueryClient();
  const host = useQuery(hostQuery());
  const buckets = useQuery(bucketsQuery()).data ?? [];
  const [mode, setMode] = useState<"file" | "bucket">("file");
  const [path, setPath] = useState("");
  const [bucketId, setBucketId] = useState("");
  const [name, setName] = useState("");
  const bucket = buckets.find((b) => b.id === bucketId);
  // Only the name is typed; the prefix and the extension imports look for are fixed.
  const key = `${bucket?.prefix ?? ""}${name.trim().replace(/\.msb$/i, "") || snapshot.id}.msb`;
  const mutation = useMutation({
    mutationFn: () =>
      api.exportSnapshot(
        snapshot.id,
        mode === "bucket"
          ? { bucket: bucketId, key }
          : path.trim()
            ? { path: path.trim() }
            : {},
      ),
    onSuccess: async () => {
      await refresh(client);
      dialog.setOpen(false);
    },
  });
  const dialog = useDialog(mutation.isPending, () => {
    setMode(buckets.length ? "bucket" : "file");
    setPath("");
    setBucketId(buckets[0]?.id ?? "");
    setName("");
    mutation.reset();
  });
  const defaultPath = host.data
    ? `${host.data.state_dir}/exports/${snapshot.id}.msb`
    : `exports/${snapshot.id}.msb`;
  return (
    <Dialog.Root open={dialog.open} onOpenChange={dialog.onOpenChange}>
      <Dialog.Trigger
        render={<Button disabled={snapshot.status !== "ready"} />}
      >
        <Download size={16} />
        내보내기
      </Dialog.Trigger>
      <Modal
        title="스냅샷 내보내기"
        description={
          snapshot.nodes?.length
            ? `control과 compute를 포함한 ${snapshot.nodes.length}개 VM의 .msb 아카이브를 하나의 파일로 묶어 저장합니다. 다른 호스트에서 가져오기로 불러올 수 있습니다.`
            : "golden image까지 포함한 .msb 아카이브 하나로 저장합니다. 다른 호스트에서 가져오기로 불러올 수 있습니다."
        }
        closeDisabled={mutation.isPending}
      >
        <form
          onSubmit={(event) => {
            event.preventDefault();
            mutation.mutate();
          }}
        >
          <div className="modal-body space-y-5">
            <TransferMode
              value={mode}
              onChange={setMode}
              fileLabel="이 호스트의 파일"
              hasBuckets={buckets.length > 0}
              disabled={mutation.isPending}
            />
            {mode === "bucket" ? (
              <>
                <div className="field">
                  <span>버킷</span>
                  <SelectInput
                    label="버킷"
                    value={bucketId}
                    onChange={setBucketId}
                    disabled={mutation.isPending}
                    items={buckets.map((b) => ({
                      value: b.id,
                      label: `${b.id} · ${bucketLocation(b)}`,
                    }))}
                  />
                </div>
                <label className="field">
                  <span>
                    파일 이름 <span className="optional">선택</span>
                  </span>
                  <div className="input input-affix font-mono">
                    {bucket?.prefix && (
                      <span title={bucket.prefix}>{bucket.prefix}</span>
                    )}
                    <Input
                      autoFocus
                      value={name}
                      onValueChange={setName}
                      onBlur={() => setName((n) => n.replace(/\.msb$/i, ""))}
                      placeholder={snapshot.id}
                      aria-label="파일 이름"
                      disabled={mutation.isPending}
                    />
                    <span>.msb</span>
                  </div>
                  <small>
                    s3://{bucket?.name}/{key}에 올립니다. 같은 이름의 파일이
                    있으면 덮어쓰지 않습니다.
                  </small>
                </label>
                <div className="info-notice">
                  stackboxd 호스트에 아카이브를 잠시 만든 뒤 올리고, 다 올리면
                  지웁니다. 그동안 스냅샷 크기만큼의 디스크 공간이 필요합니다.
                </div>
              </>
            ) : (
              <label className="field">
                <span>
                  저장 경로 <span className="optional">선택</span>
                </span>
                <Input
                  autoFocus
                  value={path}
                  onValueChange={setPath}
                  className="input font-mono"
                  placeholder={defaultPath}
                  disabled={mutation.isPending}
                />
                <small>
                  stackboxd 호스트의 절대 경로입니다. 폴더를 지정하면 그 안에{" "}
                  {snapshot.id}.msb로 저장합니다.
                </small>
              </label>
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
              disabled={mutation.isPending || (mode === "bucket" && !bucket)}
            >
              {mutation.isPending ? (
                <LoaderCircle size={16} className="animate-spin" />
              ) : mode === "bucket" ? (
                <CloudUpload size={16} />
              ) : (
                <Download size={16} />
              )}
              내보내기 시작
            </Button>
          </div>
        </form>
      </Modal>
    </Dialog.Root>
  );
}
