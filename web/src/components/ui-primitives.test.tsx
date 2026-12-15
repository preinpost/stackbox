import { Dialog } from "@base-ui/react/dialog";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { clearToasts, toast, ToastViewport } from "./toast";
import { Button, CopyText, ErrorNotice, Modal } from "./ui";

beforeEach(() => vi.useFakeTimers({ shouldAdvanceTime: true }));
afterEach(() => {
  act(() => clearToasts());
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

test("toast calls are harmless without a viewport", () => {
  expect(() => toast.info("hello")).not.toThrow();
});

test("ToastViewport shows at most three, closes, and auto-dismisses", () => {
  render(<ToastViewport />);
  act(() => {
    toast.info("one");
    toast.info("two");
    toast.success("three");
    toast.success("four");
  });
  expect(screen.queryByText("one")).toBeNull();
  expect(screen.getByText("four")).toBeTruthy();
  fireEvent.click(screen.getAllByRole("button", { name: "알림 닫기" })[0]);
  expect(screen.queryByText("two")).toBeNull();
  act(() => {
    toast.error("boom");
  });
  expect(screen.getByRole("alert").textContent).toContain("boom");
  act(() => {
    vi.advanceTimersByTime(3600);
  });
  expect(screen.queryByText("three")).toBeNull();
  expect(screen.getByText("boom")).toBeTruthy();
  act(() => {
    vi.advanceTimersByTime(1500);
  });
  expect(screen.queryByText("boom")).toBeNull();
});

test("CopyText confirms a copy with a toast and a live message", async () => {
  vi.stubGlobal("navigator", { clipboard: { writeText: vi.fn(async () => {}) } });
  render(
    <>
      <CopyText value="abc" label="토큰" />
      <ToastViewport />
    </>,
  );
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "토큰 복사" }));
  });
  expect(screen.getByText("토큰 복사했습니다")).toBeTruthy();
  expect(screen.getByText("복사했습니다").getAttribute("aria-live")).toBe("polite");
});

test("CopyText shows an inline error when copying fails", async () => {
  vi.stubGlobal("navigator", {
    clipboard: { writeText: vi.fn(async () => Promise.reject(new Error("no"))) },
  });
  render(
    <>
      <CopyText value="secret" hideValue label="비밀번호" />
      <ToastViewport />
    </>,
  );
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "비밀번호 복사" }));
  });
  expect(screen.getAllByText("복사하지 못했습니다").length).toBeGreaterThan(0);
  expect(screen.getByRole("alert").textContent).toContain("복사하지 못했습니다");
  expect(document.body.textContent).not.toContain("secret");
});

test("ErrorNotice accepts a custom title and keeps the default", () => {
  const { rerender } = render(<ErrorNotice error={new Error("x")} />);
  expect(screen.getByText("요청을 완료하지 못했습니다")).toBeTruthy();
  rerender(<ErrorNotice error="y" title="불러오지 못했습니다" />);
  expect(screen.getByText("불러오지 못했습니다")).toBeTruthy();
});

test("Button loading is busy and disabled; size sm adds its class", () => {
  render(
    <Button loading size="sm">
      저장
    </Button>,
  );
  const button = screen.getByRole("button", { name: "저장" }) as HTMLButtonElement;
  expect(button.getAttribute("aria-busy")).toBe("true");
  expect(button.disabled).toBe(true);
  expect(button.className).toContain("btn-sm");
});

test("Modal focuses an autoFocus input and renders description only when given", () => {
  const { rerender } = render(
    <Dialog.Root open>
      <Modal title="제목">
        <input aria-label="이름" autoFocus />
      </Modal>
    </Dialog.Root>,
  );
  expect(document.activeElement).toBe(screen.getByLabelText("이름"));
  expect(document.querySelector(".modal-heading .muted")).toBeNull();
  rerender(
    <Dialog.Root open>
      <Modal title="제목" description="설명">
        <input aria-label="이름" autoFocus />
      </Modal>
    </Dialog.Root>,
  );
  expect(screen.getByText("설명")).toBeTruthy();
});
