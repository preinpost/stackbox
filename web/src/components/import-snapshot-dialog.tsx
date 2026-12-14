import { Dialog } from "@base-ui/react/dialog";
import { Input } from "@base-ui/react/input";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CloudDownload, LoaderCircle, RefreshCw, Upload } from "lucide-react";
import { useState } from "react";
import {
  api,
  bucketObjectsQuery,
  bucketsQuery,
  hostsQuery,
} from "../api/client";
import { archiveSummary, bytes, dateTime } from "../lib";
import { bucketLocation } from "./bucket-actions";
import { Button, ErrorNotice, Loading, Modal, SelectInput } from "./ui";
import {
  idPattern,
  refresh,
  useDialog,
  TransferMode,
} from "./snapshot-dialog-shared";

export function ImportSnapshotDialog() {
  const client = useQueryClient();
  const buckets = useQuery(bucketsQuery()).data ?? [];
  const hostsState = useQuery(hostsQuery());
  const hosts = hostsState.data ?? [];
  // Only warn once the host list has loaded, so the notice does not flicker.
  const noLocalHost =
    hostsState.isSuccess && !hosts.some((h) => h.kind === "local");
  const [mode, setMode] = useState<"file" | "bucket">("file");
  const [path, setPath] = useState("");
  const [bucketId, setBucketId] = useState("");
  const [key, setKey] = useState("");
  const [id, setId] = useState("");
  const mutation = useMutation({
    mutationFn: () =>
      api.importSnapshot({
        ...(mode === "bucket"
          ? { bucket: bucketId, key }
          : { path: path.trim() }),
        ...(id ? { id } : {}),
      }),
    onSuccess: async () => {
      await refresh(client);
      dialog.setOpen(false);
    },
  });
  const dialog = useDialog(mutation.isPending, () => {
    setMode(buckets.length ? "bucket" : "file");
    setPath("");
    setBucketId(buckets[0]?.id ?? "");
    setKey("");
    setId("");
    mutation.reset();
  });
  const objects = useQuery({
    ...bucketObjectsQuery(bucketId),
    enabled: dialog.open && mode === "bucket" && Boolean(bucketId),
  });
  const bucket = buckets.find((b) => b.id === bucketId);
  const source = mode === "bucket" ? key : path;
  const fileId = (source.split("/").pop() ?? "").replace(/\.msb$/, "");
  return (
    <Dialog.Root open={dialog.open} onOpenChange={dialog.onOpenChange}>
      <Dialog.Trigger render={<Button />}>
        <Upload size={16} />
        가져오기
      </Dialog.Trigger>
      <Modal
        title="스냅샷 가져오기"
        description="내보낸 .msb 아카이브를 이 호스트의 스냅샷으로 등록합니다."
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
              onChange={(next) => {
                setMode(next);
                setId("");
              }}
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
                    onChange={(next) => {
                      setBucketId(next);
                      setKey("");
                    }}
                    disabled={mutation.isPending}
                    items={buckets.map((b) => ({
                      value: b.id,
                      label: `${b.id} · ${bucketLocation(b)}`,
                    }))}
                  />
                </div>
                <div className="field">
                  <span className="flex items-center justify-between gap-2">
                    아카이브
                    <button
                      type="button"
                      className="text-link"
                      disabled={objects.isFetching}
                      onClick={() => void objects.refetch()}
                    >
                      <RefreshCw size={15} />
                      새로 고침
                    </button>
                  </span>
                  {objects.isPending ? (
                    <Loading label="버킷을 읽는 중" />
                  ) : objects.error ? (
                    <ErrorNotice error={objects.error} />
                  ) : !objects.data.length ? (
                    <p className="field-hint">
                      {bucket && bucketLocation(bucket)} 아래에 .msb 파일이
                      없습니다.
                    </p>
                  ) : (
                    <div
                      className="bucket-objects"
                      role="radiogroup"
                      aria-label="아카이브"
                    >
                      {objects.data.map((object) => {
                        const summary = archiveSummary(object.metadata);
                        return (
                          <button
                            type="button"
                            role="radio"
                            aria-checked={key === object.key}
                            key={object.key}
                            className={key === object.key ? "selected" : ""}
                            disabled={mutation.isPending}
                            onClick={() => setKey(object.key)}
                          >
                            <span className="font-mono">{object.key}</span>
                            <span
                              className={
                                object.metadata ? "" : "bucket-object-legacy"
                              }
                            >
                              {summary.title}
                            </span>
                            <small>
                              {[
                                summary.detail,
                                bytes(object.size_bytes),
                                object.modified_at &&
                                  dateTime(object.modified_at),
                              ]
                                .filter(Boolean)
                                .join(" · ")}
                            </small>
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>
              </>
            ) : (
              <label className="field">
                <span>
                  파일 경로 <span className="field-required">*</span>
                </span>
                <Input
                  autoFocus
                  value={path}
                  onValueChange={setPath}
                  className="input font-mono"
                  placeholder="/Users/me/stackbox-snapshots/dev-clean.msb"
                  required
                  disabled={mutation.isPending}
                />
                <small>stackboxd 호스트의 절대 경로</small>
              </label>
            )}
            <label className="field">
              <span>
                스냅샷 ID <span className="optional">선택</span>
              </span>
              <Input
                value={id}
                onValueChange={setId}
                className="input font-mono"
                placeholder={fileId || "파일 이름을 사용"}
                maxLength={48}
                pattern={idPattern}
                disabled={mutation.isPending}
              />
              <small>비워 두면 파일 이름을 ID로 사용합니다.</small>
            </label>
            {mode === "bucket" && (
              <div className="info-notice">
                stackboxd 호스트로 내려받아 등록한 뒤, 내려받은 파일은 지웁니다.
              </div>
            )}
            {noLocalHost && (
              <div className="warning-notice">
                가져오기는 코디네이터가 실행 중인 로컬 호스트에 스냅샷을
                등록합니다. 원격 호스트에서 S3 아카이브를 실행하려면 '버킷에서
                Stackbox 만들기'를 사용하거나, Hosts에서 로컬 호스트를 먼저
                등록하세요.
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
              disabled={mutation.isPending || !source.trim() || noLocalHost}
            >
              {mutation.isPending ? (
                <LoaderCircle size={16} className="animate-spin" />
              ) : mode === "bucket" ? (
                <CloudDownload size={16} />
              ) : (
                <Upload size={16} />
              )}
              가져오기 시작
            </Button>
          </div>
        </form>
      </Modal>
    </Dialog.Root>
  );
}
