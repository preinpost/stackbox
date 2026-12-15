import { Dialog } from "@base-ui/react/dialog";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  CircleAlert,
  Fingerprint,
  KeyRound,
  LoaderCircle,
  Monitor,
  Plus,
  RadioTower,
  RefreshCw,
  Server,
  Terminal,
} from "lucide-react";
import { useState } from "react";
import { toast } from "../toast";
import { RelaySettingsDialog } from "../relay-settings";
import {
  api,
  stackboxesQuery,
  hostsQuery,
  hostJobsQuery,
  keys,
  hostQuery,
  snapshotsQuery,
  type RemoteHost,
} from "../../api/client";
import { CreateStackboxDialog } from "../stackbox-actions";
import { Button, ErrorNotice, Loading, PageHeading } from "../ui";
import {
  hostNotice,
  hostReady,
  memory,
  platform,
  remoteAgentNeedsUpdate,
} from "../../lib";
import { RegisterAgentHostDialog } from "./register-agent-host-dialog";
import {
  HostStateBadge,
  HostLinkNotice,
  capacityPercent,
  hasAgent,
} from "./host-status";
import { HostInspection } from "./host-inspection";
import { HostJobHistory } from "./host-job-history";
import { HostActionDialog } from "./host-action-dialog";
import { RegisterHostForm } from "./register-host-form";

const actionLabel = {
  check: "점검",
  prepare: "환경 준비",
  remove: "등록 해제",
  purge: "등록 해제",
} as const;

export function RemoteHostsPage() {
  const hosts = useQuery(hostsQuery());
  const jobs = useQuery(hostJobsQuery());
  const coordinator = useQuery(hostQuery());
  const stackboxes = useQuery(stackboxesQuery());
  const snapshots = useQuery(snapshotsQuery());
  const client = useQueryClient();
  const buildId = coordinator.data?.build_id;
  // Unset selects the first host.
  const [selectedId, setSelectedState] = useState<string | undefined>(
    () => new URLSearchParams(window.location.search).get("host") ?? undefined,
  );
  // Mirror the selection in ?host= so a reload or shared link opens the same host.
  const setSelectedId = (id: string) => {
    setSelectedState(id);
    const url = new URL(window.location.href);
    url.searchParams.set("host", id);
    window.history.replaceState(window.history.state, "", url);
  };
  const [prepareOpen, setPrepareOpen] = useState(false);
  const [open, setOpen] = useState(false);
  const [editing, setEditing] = useState<RemoteHost>();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<unknown>();
  const selected =
    hosts.data?.find((h) => h.id === selectedId) ?? hosts.data?.[0];
  const local = selected?.kind === "local";
  // Only SSH hosts have credentials, a host key and an installed agent.
  const ssh = selected?.kind === "ssh";
  const localRegistered = hosts.data?.some((h) => h.kind === "local");
  const stackboxCount = (hostId: string) =>
    stackboxes.data?.filter(
      (f) => f.status !== "deleted" && f.host_id === hostId,
    ).length ?? 0;
  const refresh = async () => {
    await Promise.all([
      client.invalidateQueries({ queryKey: keys.hosts }),
      client.invalidateQueries({ queryKey: keys.hostJobs }),
      client.invalidateQueries({ queryKey: keys.host }),
    ]);
  };
  const action = useMutation({
    mutationFn: ({
      id,
      kind,
      snapshots = false,
      remoteFiles = false,
      allVms = false,
    }: {
      id: string;
      kind: "check" | "prepare" | "remove" | "purge";
      snapshots?: boolean;
      remoteFiles?: boolean;
      allVms?: boolean;
    }) =>
      kind === "check"
        ? api.checkHost(id)
        : kind === "prepare"
          ? api.prepareHost(id)
          : kind === "purge"
            ? api.purgeHost(id, snapshots, remoteFiles, allVms)
            : api.unregisterHost(id),
    onSuccess: async (_job, vars) => {
      if (vars.kind === "check" || vars.kind === "prepare")
        toast.success(
          `'${vars.id}' ${vars.kind === "check" ? "점검" : "환경 준비"}을 시작했습니다.`,
        );
      await refresh();
    },
    onError: (e, vars) => {
      if (vars.kind === "check" || vars.kind === "prepare")
        toast.error(
          `'${vars.id}' ${vars.kind === "check" ? "점검" : "환경 준비"}을 시작하지 못했습니다: ${e instanceof Error ? e.message : String(e)}`,
        );
    },
  });
  // The registration starts this machine's preparation itself, like a new remote host's.
  const registerLocal = useMutation({
    mutationFn: async () => {
      const host = await api.registerLocalHost();
      setSelectedId(host.id);
    },
    onSettled: refresh,
  });
  const busyReason = selected?.active_job
    ? "진행 중인 작업이 끝나면 인증 변경·점검·환경 준비·등록 해제를 사용할 수 있습니다."
    : action.isPending
      ? "요청을 처리하는 동안 호스트 작업을 잠시 사용할 수 없습니다."
      : undefined;
  const hostJobs =
    jobs.data
      ?.filter((j) => j.host_id === selected?.id)
      .sort(
        (a, b) => b.created_at - a.created_at || b.id.localeCompare(a.id),
      ) ?? [];
  const noHosts = hosts.isSuccess && !hosts.data.length;
  return (
    <>
      <PageHeading
        eyebrow="INFRASTRUCTURE"
        title="Hosts"
        description="Stackbox를 실행할 호스트를 등록하고 준비하세요. 로컬 호스트와 원격 서버를 같은 방식으로 관리합니다."
        actions={
          <>
            <div className="host-actions-secondary">
              <Button
                variant="ghost"
                onClick={() => void refresh()}
                disabled={hosts.isFetching}
              >
                <RefreshCw size={16} />
                새로고침
              </Button>
              <RelaySettingsDialog hostCount={hosts.data?.length ?? 0} />
            </div>
            <div
              className="host-actions-register"
              role="group"
              aria-label="호스트 등록"
            >
              {hosts.isSuccess && !localRegistered && (
                <Button
                  disabled={registerLocal.isPending}
                  onClick={() => registerLocal.mutate()}
                >
                  {registerLocal.isPending ? (
                    <LoaderCircle size={16} className="animate-spin" />
                  ) : (
                    <Monitor size={16} />
                  )}
                  로컬 호스트 등록
                </Button>
              )}
              <RegisterAgentHostDialog
                onRegistered={async (id) => {
                  setSelectedId(id);
                  await refresh();
                }}
              />
              <Dialog.Root
                open={open}
                onOpenChange={(next) => {
                  if (!pending) setOpen(next);
                }}
              >
                <Dialog.Trigger
                  render={<Button variant="primary" />}
                  onClick={() => setEditing(undefined)}
                >
                  <Plus size={16} />
                  원격 호스트 등록
                </Dialog.Trigger>
                {open && (
                  <RegisterHostForm
                    host={editing}
                    onPending={setPending}
                    close={() => setOpen(false)}
                    onRegistered={async (host) => {
                      // The registration already started the host's check and preparation.
                      setSelectedId(host.id);
                      setError(undefined);
                      await refresh();
                    }}
                  />
                )}
              </Dialog.Root>
            </div>
          </>
        }
      />
      {hosts.error && (
        <ErrorNotice
          title="호스트 목록을 불러오지 못했습니다"
          error={hosts.error}
          retry={() => void hosts.refetch()}
        />
      )}
      {jobs.error && (
        <ErrorNotice
          title="작업 이력을 불러오지 못했습니다"
          error={jobs.error}
          retry={() => void jobs.refetch()}
        />
      )}
      {action.error && (
        <ErrorNotice
          title={`호스트 ${actionLabel[action.variables?.kind ?? "check"]}에 실패했습니다`}
          error={action.error}
        />
      )}
      {registerLocal.error && (
        <ErrorNotice
          title="로컬 호스트를 등록하지 못했습니다"
          error={registerLocal.error}
        />
      )}
      {!!error && (
        <ErrorNotice title="호스트를 등록하지 못했습니다" error={error} />
      )}
      <div className="remote-host-grid">
        <section
          className={`panel remote-host-list${noHosts ? " is-empty" : ""}`}
          aria-label="호스트 목록"
        >
          <div className="panel-toolbar">
            <h2>
              호스트 <span className="muted">{hosts.data?.length ?? 0}</span>
            </h2>
            <span className="muted text-xs">
              {hosts.data?.filter((h) => hostReady(h, buildId)).length ?? 0}{" "}
              사용 가능
            </span>
          </div>
          {hosts.isPending ? (
            <Loading />
          ) : (
            hosts.data?.map((host) => (
              <button
                key={host.id}
                type="button"
                onClick={() => setSelectedId(host.id)}
                className={`remote-host-row ${selected?.id === host.id ? "selected" : ""}`}
                aria-pressed={selected?.id === host.id}
              >
                <span className="remote-server-icon">
                  {host.kind === "local" ? (
                    <Monitor size={16} strokeWidth={1.7} />
                  ) : host.kind === "agent" ? (
                    <RadioTower size={16} strokeWidth={1.7} />
                  ) : (
                    <Server size={16} strokeWidth={1.7} />
                  )}
                </span>
                <span className="remote-host-row-body">
                  <span className="remote-host-row-top">
                    <strong title={host.id}>{host.id}</strong>
                    {/* A runner that needs an update is the row's state, so it stands in for the badge. */}
                    {remoteAgentNeedsUpdate(host) ? (
                      <span className="cellnote">실행기 업데이트 필요</span>
                    ) : (
                      <HostStateBadge host={host} />
                    )}
                  </span>
                  <span className="remote-host-row-sub">
                    <code>
                      {host.kind === "local"
                        ? "로컬"
                        : host.kind === "agent"
                          ? host.connected
                            ? "에이전트 연결됨"
                            : "에이전트 연결 끊김"
                          : `${host.address}:${host.port}`}
                      {host.inspection &&
                        ` · ${platform(host.inspection.os, host.inspection.arch)}`}
                      {` · Stackbox ${stackboxCount(host.id)}개`}
                    </code>
                    {host.capacity && (
                      <small>
                        {memory(host.capacity.memory_reserved_mib)} /{" "}
                        {memory(host.capacity.memory_budget_mib)}
                      </small>
                    )}
                  </span>
                  {host.capacity && (
                    <span
                      className="remote-host-row-meter"
                      role="meter"
                      aria-label={`${host.id} 메모리 예약`}
                      aria-valuemin={0}
                      aria-valuemax={100}
                      aria-valuenow={capacityPercent(host.capacity)}
                      aria-valuetext={`${memory(host.capacity.memory_reserved_mib)} / ${memory(host.capacity.memory_budget_mib)}`}
                    >
                      <i
                        style={{ width: `${capacityPercent(host.capacity)}%` }}
                      />
                    </span>
                  )}
                </span>
              </button>
            ))
          )}
          {noHosts && (
            <div className="remote-empty">
              <h3>Stackbox를 실행할 호스트가 없습니다</h3>
              <p>
                coordinator가 실행 중인 이 머신에서 바로 쓰려면 로컬 호스트를,
                다른 서버에서 쓰려면 원격 또는 에이전트 호스트를 등록하세요.
              </p>
              <div className="host-choices">
                <button
                  type="button"
                  className="host-choice"
                  disabled={registerLocal.isPending}
                  onClick={() => registerLocal.mutate()}
                >
                  <span className="host-choice-icon" aria-hidden>
                    <Monitor size={16} strokeWidth={1.7} />
                  </span>
                  <span className="host-choice-text">
                    <strong>로컬 호스트 등록</strong>
                    <small aria-hidden>이 머신에서 바로 실행</small>
                  </span>
                </button>
                <button
                  type="button"
                  className="host-choice"
                  onClick={() => {
                    setEditing(undefined);
                    setOpen(true);
                  }}
                >
                  <span className="host-choice-icon" aria-hidden>
                    <Server size={16} strokeWidth={1.7} />
                  </span>
                  <span className="host-choice-text">
                    <strong>원격 호스트 등록</strong>
                    <small aria-hidden>SSH로 접속하는 다른 서버</small>
                  </span>
                </button>
                <RegisterAgentHostDialog
                  card="서버가 coordinator에 연결"
                  onRegistered={async (id) => {
                    setSelectedId(id);
                    await refresh();
                  }}
                />
              </div>
            </div>
          )}
        </section>
        {selected && (
          <section
            className="panel remote-host-detail"
            aria-label={`${selected.id} 호스트 상세`}
          >
            <div className="remote-detail-heading">
              <span className="remote-detail-glyph" aria-hidden>
                {local ? (
                  <Monitor size={16} strokeWidth={1.7} />
                ) : ssh ? (
                  <Server size={16} strokeWidth={1.7} />
                ) : (
                  <RadioTower size={16} strokeWidth={1.7} />
                )}
              </span>
              <div className="remote-detail-title">
                <p className="eyebrow">
                  {local ? "LOCAL HOST" : ssh ? "REMOTE HOST" : "AGENT HOST"}
                </p>
                <h2>{selected.id}</h2>
                <code>
                  {local
                    ? "localhost · coordinator(stackboxd)가 실행 중인 머신"
                    : ssh
                      ? `${selected.username}@${selected.address}:${selected.port}`
                      : selected.connected
                        ? "에이전트 연결됨 · 호스트가 coordinator로 접속해 있습니다"
                        : "에이전트 연결 끊김 · 호스트에서 stackbox agent connect를 실행하세요"}
                </code>
              </div>
              <HostStateBadge host={selected} />
            </div>
            {selected.error && (
              <div role="alert" className="remote-error">
                <CircleAlert size={16} />
                <p>{selected.error}</p>
              </div>
            )}
            <HostLinkNotice host={selected} />
            {ssh && (
              <div className="remote-fingerprint">
                <Fingerprint size={17} />
                <div>
                  <span>
                    등록된 서버 지문 ·{" "}
                    {selected.auth_method === "password"
                      ? "비밀번호 인증"
                      : "SSH 키 인증"}
                  </span>
                  <code>{selected.fingerprint}</code>
                </div>
              </div>
            )}
            {selected.inspection ? (
              <HostInspection
                host={selected}
                stackboxes={stackboxCount(selected.id)}
                coordinatorBuildId={buildId}
                onPrepare={() => setPrepareOpen(true)}
                onCheck={() =>
                  action.mutate({ id: selected.id, kind: "check" })
                }
                checkDisabled={!!selected.active_job || action.isPending}
              />
            ) : (
              <p className="remote-unchecked">
                {ssh
                  ? "아직 점검하지 않았습니다. SSH 접속과 실행 조건을 확인하세요."
                  : "아직 점검하지 않았습니다. 호스트의 msb와 가상화를 확인하세요."}
              </p>
            )}
            <div className="remote-actions">
              <CreateStackboxDialog
                key={`${selected.id}-stackbox`}
                hostId={selected.id}
                label="이 호스트에 Stackbox 만들기"
                disabled={!hostReady(selected, buildId)}
              />
              {ssh && (
                <Button
                  disabled={!!selected.active_job || action.isPending}
                  title={busyReason}
                  onClick={() => {
                    setEditing(selected);
                    setOpen(true);
                  }}
                >
                  <KeyRound size={16} />
                  인증 변경
                </Button>
              )}
              <Button
                disabled={!!selected.active_job || action.isPending}
                title={busyReason}
                onClick={() =>
                  action.mutate({ id: selected.id, kind: "check" })
                }
              >
                <RefreshCw size={16} />
                {ssh ? "SSH 점검" : "점검"}
              </Button>
              <HostActionDialog
                key={`${selected.id}-prepare`}
                host={selected}
                kind="prepare"
                open={prepareOpen}
                onOpenChange={setPrepareOpen}
                disabled={!!selected.active_job || action.isPending}
                disabledReason={busyReason}
                stackboxes={stackboxCount(selected.id)}
                run={() =>
                  action.mutateAsync({ id: selected.id, kind: "prepare" })
                }
              />
              <HostActionDialog
                key={`${selected.id}-remove`}
                host={selected}
                kind="remove"
                disabled={!!selected.active_job || action.isPending}
                disabledReason={busyReason}
                stackboxes={stackboxCount(selected.id)}
                snapshots={
                  snapshots.data?.filter((s) =>
                    local ? !s.host_id : s.host_id === selected.id,
                  ).length ?? 0
                }
                coordinatorBuildId={buildId}
                run={(purge, deleteSnapshots, removeFiles, allVms) =>
                  action.mutateAsync({
                    id: selected.id,
                    kind: purge ? "purge" : "remove",
                    snapshots: deleteSnapshots,
                    remoteFiles: removeFiles,
                    allVms,
                  })
                }
              />
            </div>
            {selected.active_job && (
              <div role="status" className="remote-progress">
                <LoaderCircle size={16} className="animate-spin" />
                {hostJobs
                  .find((j) => j.id === selected.active_job)
                  ?.events.at(-1)?.message ?? "작업 대기 중"}
              </div>
            )}
            {busyReason && (
              <p className="field-hint remote-busy-reason">{busyReason}</p>
            )}
            {!hostReady(selected, buildId) && !selected.active_job && (
              <p className="field-hint mt-3">{hostNotice(selected, buildId)}</p>
            )}
            {ssh &&
              selected.inspection &&
              !hasAgent(coordinator.data?.agent_artifacts, selected) && (
                <p className="field-hint mt-3">
                  {selected.inspection.os}-{selected.inspection.arch} 실행기가
                  없습니다. 이 빌드가 릴리스되지 않았다면 task agent-build로
                  빌드하고 Coordinator를 재시작한 뒤 환경 준비를 다시
                  실행하세요.
                </p>
              )}
          </section>
        )}
      </div>
      {selected && (
        <section className="panel mt-5">
          <div className="panel-toolbar">
            <h2 className="flex items-center gap-2">
              <Terminal size={16} />
              {selected.id} 작업 이력
            </h2>
            <span className="muted text-xs">최근 10개</span>
          </div>
          {jobs.isPending ? (
            <Loading />
          ) : !hostJobs.length ? (
            <p className="remote-unchecked">
              점검·준비 작업의 진행 단계와 결과가 여기에 표시됩니다.
            </p>
          ) : (
            hostJobs
              .slice(0, 10)
              .map((job) => <HostJobHistory job={job} key={job.id} />)
          )}
        </section>
      )}
    </>
  );
}

/** A host whose agent dials in. Its token is shown once, with the command to run there. */
