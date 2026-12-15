import { Checkbox } from "@base-ui/react/checkbox";
import { Check } from "lucide-react";
import type { HostPciDevice, Stackbox } from "../api/client";

/** The stackbox on `hostId` that already passes each device through, by BDF. A device taken
 * this way is not offered again, whatever its binding says. */
export function occupiedPciOn(
  stackboxes: Stackbox[] | undefined,
  hostId: string | undefined,
) {
  const occupied = new Map<string, string>();
  if (!hostId) return occupied;
  for (const f of stackboxes ?? []) {
    if (f.host_id !== hostId || f.status === "deleted") continue;
    for (const bdf of f.plan?.pci_devices ?? []) occupied.set(bdf, f.id);
  }
  return occupied;
}

const classNames: Record<string, string> = {
  gpu: "GPU",
  network: "네트워크",
  audio: "오디오",
  nvme: "NVMe",
  storage: "스토리지",
  usb: "USB",
};

/** A readable class: the host's `class_name` when the API sends it (the HostPciDevice schema
 * does not list it yet), else the same prefix rules as src/remote/pci.rs. */
export function pciClassLabel(device: HostPciDevice): string {
  const given = (device as { class_name?: string }).class_name;
  const c = device.class.toLowerCase();
  const name =
    given ??
    (c.startsWith("0108")
      ? "nvme"
      : c.startsWith("01")
        ? "storage"
        : c.startsWith("02")
          ? "network"
          : c.startsWith("03")
            ? "gpu"
            : c.startsWith("04")
              ? "audio"
              : c.startsWith("0c03")
                ? "usb"
                : "other");
  return name === "other" ? `클래스 ${device.class}` : (classNames[name] ?? name);
}

/** A device can be picked only when vfio-pci is ready and no other stackbox holds it. */
export const pciSelectable = (device: HostPciDevice, occupiedBy?: string) =>
  device.vfio_ready === true && !occupiedBy;

/** The checkbox list of a host's PCI devices for a compute VM, shared by every form that
 * attaches them. The parent owns the selection and filters it with `pciSelectable`. */
export function PciDevicePicker({
  devices,
  occupied,
  picked,
  onToggle,
  disabled = false,
}: {
  devices: HostPciDevice[];
  occupied: Map<string, string>;
  picked: string[];
  onToggle: (bdf: string, next: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <div className="space-y-2">
      {devices.map((device) => {
        const occupiedBy = occupied.get(device.bdf);
        const reason = occupiedBy
          ? `사용 중(${occupiedBy})`
          : device.vfio_ready
            ? undefined
            : "준비 안 됨";
        const hint = occupiedBy
          ? "해당 stackbox를 삭제하면 다시 선택할 수 있습니다."
          : reason
            ? "호스트 페이지에서 vfio-pci 바인딩을 확인하세요."
            : undefined;
        return (
          <label
            key={device.bdf}
            className="checkbox-row"
            title={reason}
            aria-disabled={reason ? true : undefined}
          >
            <Checkbox.Root
              checked={picked.includes(device.bdf)}
              disabled={!!reason || disabled}
              onCheckedChange={(next) => onToggle(device.bdf, next)}
              className="checkbox"
            >
              <Checkbox.Indicator>
                <Check size={14} strokeWidth={3} />
              </Checkbox.Indicator>
            </Checkbox.Root>
            <span>
              <code className="font-mono">{device.bdf}</code>{" "}
              <small className="font-mono">
                {device.vendor_id}:{device.product_id} · {pciClassLabel(device)}
                {device.iommu_group != null &&
                  ` · 그룹 ${device.iommu_group}`}
              </small>
              <small>
                {reason ?? "vfio-pci 준비됨"}
                {hint && <span className="pci-hint"> — {hint}</span>}
              </small>
            </span>
          </label>
        );
      })}
    </div>
  );
}
