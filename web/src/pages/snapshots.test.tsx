import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { Snapshot } from "../api/client";
import { TransferProgress, transferSpeed } from "./snapshots";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const MiB = 1024 * 1024;

function exportingSnapshot(
  doneBytes: number,
  totalBytes: number | null,
  extra?: Partial<NonNullable<Snapshot["transfer"]>>,
): Snapshot {
  return {
    id: "dev-stackbox-001-clean",
    status: "exporting",
    arch: "x86_64",
    plan: {
      components: ["keystone"],
      computes: 1,
      nodes: [],
      memory_mib: 12544,
      disk_mib: 100000,
      warnings: [],
    },
    deployed: true,
    source_exposure: { host: "127.0.0.1", bind: "0.0.0.0", port_base: 15000 },
    transfer: {
      bucket: "s3",
      key: "dev-stackbox-001-clean.msb",
      done_bytes: doneBytes,
      total_bytes: totalBytes,
      ...extra,
    },
    created_at: 1,
    updated_at: 2,
  };
}

test("computes transfer speed across the observed sample window", () => {
  expect(transferSpeed([])).toBeNull();
  expect(transferSpeed([{ done: 64 * MiB, at: 1000 }])).toBeNull();
  expect(
    transferSpeed([
      { done: 64 * MiB, at: 1000 },
      { done: 128 * MiB, at: 9000 },
    ]),
  ).toBe(8 * MiB);
});

test("displays upload speed and estimated remaining time once progress advances", () => {
  let now = 10_000;
  vi.spyOn(Date, "now").mockImplementation(() => now);
  const total = 1024 * MiB;
  const { rerender } = render(
    <TransferProgress snapshot={exportingSnapshot(128 * MiB, total)} />,
  );
  // First sample has no speed or ETA yet.
  expect(screen.getByText(/S3에 올리는 중 · 12%/)).toBeTruthy();
  expect(screen.queryByText(/남음/)).toBeNull();

  // 8 seconds later, 64 MiB more uploaded => 8 MiB/s, 832 MiB left => 104s (1분 44초).
  now += 8_000;
  rerender(<TransferProgress snapshot={exportingSnapshot(192 * MiB, total)} />);
  expect(screen.getByText(/8 MiB\/s · 약 1분 44초 남음/)).toBeTruthy();
});

test("shows phase-specific labels for node compression, packing, fallback streaming, and direct S3 upload", () => {
  let now = 10_000;
  vi.spyOn(Date, "now").mockImplementation(() => now);
  const total = 1000 * MiB;
  const { rerender } = render(
    <TransferProgress
      snapshot={exportingSnapshot(0, null, {
        phase: "exporting",
        node: "control",
        node_index: 1,
        node_total: 2,
        direct: true,
      })}
    />,
  );
  expect(screen.getByText(/스냅샷 압축 중 · control \(1\/2\)/)).toBeTruthy();
  expect(screen.queryByRole("progressbar")).toBeNull();

  rerender(
    <TransferProgress
      snapshot={exportingSnapshot(500 * MiB, total, {
        phase: "packing",
        direct: true,
      })}
    />,
  );
  expect(screen.getByText(/아카이브 묶는 중 · 50%/)).toBeTruthy();
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe(
    "50",
  );

  // Transitioning to direct upload resets speed tracking so packing bytes are not mixed in.
  now += 1_000;
  rerender(
    <TransferProgress
      snapshot={exportingSnapshot(100 * MiB, total, {
        phase: "uploading",
        direct: true,
      })}
    />,
  );
  expect(screen.getByText(/호스트에서 S3로 직접 올리는 중 · 10%/)).toBeTruthy();
  expect(screen.queryByText(/남음/)).toBeNull();

  rerender(
    <TransferProgress
      snapshot={exportingSnapshot(250 * MiB, total, {
        phase: "streaming",
        direct: false,
      })}
    />,
  );
  expect(screen.getByText(/호스트에서 가져오는 중 · 25%/)).toBeTruthy();
});
