import { useQueryClient } from "@tanstack/react-query";
import { Cloud, HardDrive } from "lucide-react";
import { useState, type KeyboardEvent } from "react";
import { keys } from "../api/client";

export const idPattern = "[a-z0-9]([a-z0-9\\-]{0,46}[a-z0-9])?";

export async function refresh(client: ReturnType<typeof useQueryClient>) {
  await Promise.all([
    client.invalidateQueries({ queryKey: keys.snapshots }),
    client.invalidateQueries({ queryKey: keys.stackboxes }),
    client.invalidateQueries({ queryKey: keys.jobs }),
    client.invalidateQueries({ queryKey: keys.host }),
  ]);
}
/** Dialog open state that ignores close requests while its mutation runs. */
export function useDialog(pending: boolean, onOpen?: () => void) {
  const [open, setOpen] = useState(false);
  return {
    open,
    setOpen,
    onOpenChange: (next: boolean) => {
      if (pending) return;
      setOpen(next);
      if (next) onOpen?.();
    },
  };
}

const arrowStep: Record<string, 1 | -1> = {
  ArrowRight: 1,
  ArrowDown: 1,
  ArrowLeft: -1,
  ArrowUp: -1,
};
/**
 * WAI-ARIA radio group keys for a `role="radiogroup"` of buttons: arrows move focus to the
 * next enabled radio (wrapping) and select it. Attach to the group element.
 */
export function radioGroupKeyDown(event: KeyboardEvent<HTMLElement>) {
  const step = arrowStep[event.key];
  if (!step || event.altKey || event.ctrlKey || event.metaKey) return;
  const radios = Array.from(
    event.currentTarget.querySelectorAll<HTMLButtonElement>(
      '[role="radio"]:not(:disabled)',
    ),
  );
  const from = radios.findIndex((radio) => radio === document.activeElement);
  if (from < 0 || radios.length < 2) return;
  event.preventDefault();
  const next = radios[(from + step + radios.length) % radios.length];
  next.focus();
  next.click();
}

/** Where an archive goes to, or comes from. */
export function TransferMode({
  value,
  onChange,
  fileLabel,
  hasBuckets,
  disabled,
}: {
  value: "file" | "bucket";
  onChange: (value: "file" | "bucket") => void;
  fileLabel: string;
  hasBuckets: boolean;
  disabled?: boolean;
}) {
  return (
    <div
      className="segmented-control"
      role="radiogroup"
      aria-label="전송 방식"
      onKeyDown={radioGroupKeyDown}
    >
      {(
        [
          { value: "bucket", label: "S3 버킷", icon: <Cloud size={16} /> },
          { value: "file", label: fileLabel, icon: <HardDrive size={16} /> },
        ] as const
      ).map((item) => (
        <button
          key={item.value}
          type="button"
          role="radio"
          aria-checked={value === item.value}
          tabIndex={value === item.value ? 0 : -1}
          className={`flex flex-1 items-center justify-center gap-1.5 ${value === item.value ? "selected" : ""}`}
          disabled={disabled || (item.value === "bucket" && !hasBuckets)}
          title={
            item.value === "bucket" && !hasBuckets
              ? "Snapshots 화면 아래에서 S3 버킷을 먼저 등록하세요."
              : undefined
          }
          onClick={() => onChange(item.value)}
        >
          {item.icon}
          {item.label}
        </button>
      ))}
    </div>
  );
}
