import { useEffect, useState } from "react";
import { Check, CircleAlert, LoaderCircle } from "lucide-react";
import { activeJob, type Job } from "../api/client";
import { duration } from "../lib";

type Step = NonNullable<Job["steps"]>[number];

/** The numbered step a running job is in, such as a freeze's capture of one VM. */
export function currentStep(job: Job | undefined): Step | undefined {
  if (!job || !activeJob(job)) return undefined;
  const last = job.steps?.at(-1);
  return last && last.finished_at == null ? last : undefined;
}

/** Readable Korean names for the engine's phase ids; anything else is shown as it came. */
const stepNames: Record<string, string> = {
  prepare: "준비",
  install: "설치",
  configure: "설정",
  bootstrap: "부트스트랩",
  pull: "이미지 받기",
  prechecks: "사전 검사",
  deploy: "배포",
  "post-deploy": "사후 설정",
  verify: "검증",
  assemble: "조립",
  freeze: "얼리기",
  restore: "복원",
};
export const stepName = (id: string) =>
  Object.hasOwn(stepNames, id) ? stepNames[id] : id;

export const stepLabel = (step: Step) =>
  `${step.index}/${step.total} ${step.step}`;

/** Seconds since the epoch, ticking while `live`. */
export function useNow(live: boolean) {
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    if (!live) return;
    setNow(Date.now() / 1000);
    const tick = setInterval(() => setNow(Date.now() / 1000), 1000);
    return () => clearInterval(tick);
  }, [live]);
  return now;
}

/** The running job's current step with a spinner, i/N and the time spent in it. */
export function StepProgress({ job }: { job: Job | undefined }) {
  const step = currentStep(job);
  const now = useNow(Boolean(step));
  if (!step) return null;
  return (
    <span
      className="phase-step"
      title={stepLabel(step)}
      aria-label={`${step.total}단계 중 ${step.index}단계: ${step.step}`}
    >
      <LoaderCircle size={14} className="animate-spin" />
      <span className="phase-step-text">
        {stepLabel(step)} · {duration(now - step.started_at)}
      </span>
    </span>
  );
}

/** Every step a job went through, with how long each took. */
export function StepList({ job, now }: { job: Job; now: number }) {
  if (!job.steps?.length) return null;
  return (
    <ol className="job-steps" aria-label="작업 단계">
      {job.steps.map((step) => {
        const running = step.finished_at == null && activeJob(job);
        return (
          <li
            key={`${step.index}-${step.started_at}`}
            className={step.failed ? "failed" : running ? "running" : "done"}
          >
            {step.failed ? (
              <CircleAlert size={15} />
            ) : running ? (
              <LoaderCircle size={15} className="animate-spin" />
            ) : (
              <Check size={15} />
            )}
            <span className="font-mono">
              {step.index}/{step.total}
            </span>
            <span className="job-step-text">
              {stepName(step.step)}
              <span className="job-step-state">
                {step.failed ? "실패" : running ? "진행 중" : "완료"}
              </span>
            </span>
            <span className="muted">
              {duration((step.finished_at ?? now) - step.started_at)}
            </span>
          </li>
        );
      })}
    </ol>
  );
}
