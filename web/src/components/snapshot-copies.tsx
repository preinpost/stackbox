import { useMutation, useQueryClient } from "@tanstack/react-query";
import { HardDrive, LoaderCircle, Trash2 } from "lucide-react";
import { useState } from "react";
import { api, busySnapshot, keys, type Snapshot } from "../api/client";
import { bytes, dateTime } from "../lib";
import { toast } from "./toast";
import { ErrorNotice } from "./ui";

type Copy = NonNullable<Snapshot["copies"]>[number];

const via: Record<Copy["via"], string> = {
  bucket: "버킷에서 받음",
  stream: "coordinator가 보냄",
  found: "이미 있던 사본",
};

/** Hosts that keep a copy of the snapshot, each removable on its own after a second click. */
export function SnapshotCopies({ snapshot }: { snapshot: Snapshot }) {
  const client = useQueryClient();
  const [confirming, setConfirming] = useState<string | null>(null);
  const mutation = useMutation({
    mutationFn: (hostId: string) => api.removeSnapshotCopy(snapshot.id, hostId),
    onSuccess: async (_data, hostId) => {
      setConfirming(null);
      toast.success(`${hostId}의 ${snapshot.id} 사본을 삭제했습니다.`);
      await client.invalidateQueries({ queryKey: keys.snapshots });
    },
    onError: (error, hostId) => {
      toast.error(`${hostId}의 사본을 삭제하지 못했습니다: ${error.message}`);
    },
  });
  const copies = snapshot.copies ?? [];
  if (!copies.length) return null;
  const locked = mutation.isPending || busySnapshot(snapshot);
  return (
    <div className="mt-2.5">
      <div className="snapshot-copies" aria-label="사본이 있는 호스트">
        <span className="snapshot-copies-label">사본</span>
        {copies.map((copy) => {
          const pending =
            mutation.isPending && mutation.variables === copy.host_id;
          const asking = confirming === copy.host_id && !pending;
          return (
            <span
              key={copy.host_id}
              className="snapshot-host"
              title={`${via[copy.via]} · ${dateTime(copy.copied_at)}${copy.size_bytes ? ` · ${bytes(copy.size_bytes)}` : ""}`}
            >
              <HardDrive size={14} />
              <b>{copy.host_id}</b>
              <small className="snapshot-host-meta">
                {[via[copy.via], copy.size_bytes ? bytes(copy.size_bytes) : null]
                  .filter(Boolean)
                  .join(" · ")}
              </small>
              {asking ? (
                <span className="snapshot-copy-confirm" role="group" aria-label={`${copy.host_id} 사본 삭제 확인`}>
                  <button
                    type="button"
                    className="snapshot-copy-yes"
                    disabled={locked}
                    onClick={() => mutation.mutate(copy.host_id)}
                  >
                    삭제 확인
                  </button>
                  <button
                    type="button"
                    className="snapshot-copy-cancel"
                    onClick={() => setConfirming(null)}
                  >
                    취소
                  </button>
                </span>
              ) : (
                <button
                  type="button"
                  className="snapshot-copy-remove"
                  aria-label={`${copy.host_id}의 ${snapshot.id} 사본 삭제`}
                  title="이 호스트의 사본만 지웁니다. 다음에 쓰면 다시 복사합니다."
                  disabled={locked}
                  onClick={() => setConfirming(copy.host_id)}
                >
                  {pending ? (
                    <LoaderCircle size={14} className="animate-spin" />
                  ) : (
                    <Trash2 size={14} />
                  )}
                </button>
              )}
            </span>
          );
        })}
      </div>
      {mutation.error && <ErrorNotice error={mutation.error} />}
    </div>
  );
}
