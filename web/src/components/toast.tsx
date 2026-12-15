import { CircleAlert, CircleCheck, Info, X } from "lucide-react";
import { useSyncExternalStore } from "react";

type ToastKind = "success" | "error" | "info";
export type ToastItem = { id: number; kind: ToastKind; message: string };

const MAX_VISIBLE = 3;
const DURATION_MS = 3500;
const ERROR_DURATION_MS = 5000;

let items: ToastItem[] = [];
let nextId = 1;
const timers = new Map<number, ReturnType<typeof setTimeout>>();
const listeners = new Set<() => void>();

const emit = () => listeners.forEach((listener) => listener());
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
};
const snapshot = () => items;

export function dismissToast(id: number) {
  clearTimeout(timers.get(id));
  timers.delete(id);
  if (!items.some((item) => item.id === id)) return;
  items = items.filter((item) => item.id !== id);
  emit();
}

export function clearToasts() {
  timers.forEach((timer) => clearTimeout(timer));
  timers.clear();
  if (!items.length) return;
  items = [];
  emit();
}

function push(kind: ToastKind, message: string) {
  const id = nextId++;
  items = [...items, { id, kind, message }];
  while (items.length > MAX_VISIBLE) {
    const [oldest] = items;
    clearTimeout(timers.get(oldest.id));
    timers.delete(oldest.id);
    items = items.slice(1);
  }
  timers.set(
    id,
    setTimeout(() => dismissToast(id), kind === "error" ? ERROR_DURATION_MS : DURATION_MS),
  );
  emit();
  return id;
}

/** Short action feedback. Safe to call anywhere: without a mounted viewport it only expires. */
export const toast = {
  success: (message: string) => push("success", message),
  error: (message: string) => push("error", message),
  info: (message: string) => push("info", message),
};

const icons = { success: CircleCheck, error: CircleAlert, info: Info };

export function ToastViewport() {
  const list = useSyncExternalStore(subscribe, snapshot, snapshot);
  return (
    <div className="toast-viewport" aria-live="polite" aria-relevant="additions">
      {list.map((item) => {
        const Icon = icons[item.kind];
        return (
          <div
            key={item.id}
            className={`toast toast-${item.kind}`}
            role={item.kind === "error" ? "alert" : undefined}
          >
            <Icon size={16} className="toast-icon" aria-hidden="true" />
            <span className="toast-message">{item.message}</span>
            <button
              type="button"
              className="toast-close"
              aria-label="알림 닫기"
              onClick={() => dismissToast(item.id)}
            >
              <X size={14} />
            </button>
          </div>
        );
      })}
    </div>
  );
}
