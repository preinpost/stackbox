import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import {
  flexRender,
  getCoreRowModel,
  getFilteredRowModel,
  getPaginationRowModel,
  getSortedRowModel,
  useReactTable,
  type ColumnDef,
  type PaginationState,
  type SortingState,
} from "@tanstack/react-table";
import {
  Activity,
  ArrowDown,
  ArrowRight,
  ArrowUpDown,
  Boxes,
  Check,
  ChevronLeft,
  ChevronRight,
  Cpu,
  Layers,
  Monitor,
  Network,
  Search,
  Server,
} from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import {
  activeJob,
  catalogQuery,
  stackboxesQuery,
  hostsQuery,
  jobsQuery,
  type Stackbox,
} from "../api/client";
import { CreateStackboxDialog } from "../components/stackbox-actions";
import { StackboxRelease, stackboxReleaseLabel } from "../components/stackbox-release";
import {
  Button,
  EmptyState,
  ErrorNotice,
  Loading,
  PageHeading,
    StatusBadge,
} from "../components/ui";
import {
  componentLabel,
  dateTime,
  stackboxMemory,
  stackboxNodeCount,
  stackboxState,
  jobKindLabels,
  memory,
} from "../lib";

/** One compact line: the first services show, the rest fold into a +N badge. */
const tagLimit = 2;
const pageSize = 8;
const sortableColumns = ["id", "openstack", "host", "status", "resources", "created_at"];
const statusFilters = [
  { value: "ready", label: "Ready" },
  { value: "snapshotting", label: "얼리는 중" },
  { value: "created", label: "VM 준비됨" },
  { value: "creating", label: "생성 중" },
  { value: "deploying", label: "배포 중" },
  { value: "deleting", label: "삭제 중" },
  { value: "failed", label: "실패" },
  { value: "broken", label: "점검 필요" },
];
/** Statuses the summary card groups as needing attention. */
const attention = ["failed", "broken"];

type ListParams = {
  q: string;
  status: string;
  sort: string;
  dir: "asc" | "desc";
  page: number;
};

/** The list state lives in the URL so reload and back-navigation keep the filters. */
function readParams(): ListParams {
  const params = new URLSearchParams(
    typeof window === "undefined" ? "" : window.location.search,
  );
  const status = params.get("status") ?? "all";
  const sort = params.get("sort");
  const page = Number.parseInt(params.get("page") ?? "1", 10);
  return {
    q: params.get("q") ?? "",
    status:
      status === "attention" || statusFilters.some((f) => f.value === status)
        ? status
        : "all",
    sort: sort && sortableColumns.includes(sort) ? sort : "created_at",
    dir: params.get("dir") === "asc" ? "asc" : "desc",
    page: Number.isFinite(page) && page > 0 ? page : 1,
  };
}

function writeParams(next: ListParams) {
  const params = new URLSearchParams();
  if (next.q.trim()) params.set("q", next.q);
  if (next.status !== "all") params.set("status", next.status);
  if (next.sort !== "created_at" || next.dir !== "desc") {
    params.set("sort", next.sort);
    params.set("dir", next.dir);
  }
  if (next.page > 1) params.set("page", String(next.page));
  const query = params.toString();
  const url = `${window.location.pathname}${query ? `?${query}` : ""}${window.location.hash}`;
  if (url !== `${window.location.pathname}${window.location.search}${window.location.hash}`)
    window.history.replaceState(window.history.state, "", url);
}

function matchesStatus(stackbox: Stackbox, status: string) {
  if (status === "all") return true;
  if (status === "attention") return attention.includes(stackbox.status);
  return stackbox.status === status;
}

export function StackboxesPage() {
  const stackboxes = useQuery(stackboxesQuery());
  const catalog = useQuery(catalogQuery());
  const hosts = useQuery(hostsQuery());
  const jobs = useQuery(jobsQuery());
  const [initial] = useState(readParams);
  const [search, setSearchState] = useState(initial.q);
  const [status, setStatusState] = useState(initial.status);
  const [sorting, setSortingState] = useState<SortingState>([
    { id: initial.sort, desc: initial.dir === "desc" },
  ]);
  const [pagination, setPagination] = useState<PaginationState>({
    pageIndex: initial.page - 1,
    pageSize,
  });
  const firstPage = () => setPagination((p) => ({ ...p, pageIndex: 0 }));
  const setSearch = (value: string) => {
    setSearchState(value);
    firstPage();
  };
  const setStatus = (value: string) => {
    setStatusState(value);
    firstPage();
  };
  const sortKey = sorting[0]?.id ?? "created_at";
  const sortDir = sorting[0]?.desc === false ? "asc" : "desc";
  const pageNumber = pagination.pageIndex + 1;
  useEffect(() => {
    writeParams({ q: search, status, sort: sortKey, dir: sortDir, page: pageNumber });
  }, [search, status, sortKey, sortDir, pageNumber]);
  const data = useMemo(
    () => (stackboxes.data ?? []).filter((f) => matchesStatus(f, status)),
    [stackboxes.data, status],
  );
  // Counts ignore the search box so each chip shows how many a click would reveal.
  const counts = useMemo(() => {
    const byStatus = new Map<string, number>();
    for (const f of stackboxes.data ?? [])
      byStatus.set(f.status, (byStatus.get(f.status) ?? 0) + 1);
    return byStatus;
  }, [stackboxes.data]);
  const total = stackboxes.data?.length;
  const attentionCount = attention.reduce((n, s) => n + (counts.get(s) ?? 0), 0);
  // A snapshot job leaves its stackbox ready, so each row reads the job it is running.
  const activeJobs = useMemo(
    () => new Map((jobs.data ?? []).map((job) => [job.id, job])),
    [jobs.data],
  );
  // A local stackbox runs on this machine, which the list names instead of the host ID.
  const localHosts = useMemo(
    () =>
      new Set(
        (hosts.data ?? []).filter((h) => h.kind === "local").map((h) => h.id),
      ),
    [hosts.data],
  );
  const columns = useMemo<ColumnDef<Stackbox>[]>(
    () => [
      {
        accessorKey: "id",
        header: "Stackbox",
        cell: ({ row }) => (
          <Link
            to="/stackboxes/$stackboxId"
            params={{ stackboxId: row.original.id }}
            className="stackbox-name-cell"
            title={row.original.id}
          >
            <span className="stackbox-avatar">
              <Boxes size={16} strokeWidth={1.7} />
            </span>
            <span>
              <strong>{row.original.id}</strong>
              <small>{row.original.owner || "담당자 미지정"}</small>
            </span>
          </Link>
        ),
      },
      {
        id: "openstack",
        header: "OpenStack",
        accessorFn: (stackbox) =>
          stackbox.openstack?.release ?? stackbox.plan?.release ?? "",
        cell: ({ row }) => (
          <span className="release-cell">
            {stackboxReleaseLabel(row.original) ? (
              <StackboxRelease stackbox={row.original} />
            ) : (
              "릴리스 미기록"
            )}
          </span>
        ),
      },
      {
        id: "host",
        header: "호스트",
        accessorFn: (stackbox) => stackbox.host_id ?? "—",
        cell: ({ row }) => {
          const host = row.original.host_id;
          const local = host ? localHosts.has(host) : false;
          return (
            <span className="hostname">
              {local ? (
                <Monitor size={14} strokeWidth={1.9} />
              ) : (
                <Server size={14} strokeWidth={1.9} />
              )}
              {host ? (local ? "로컬" : host) : "—"}
            </span>
          );
        },
      },
      {
        accessorKey: "status",
        header: "상태",
        cell: ({ row }) => {
          const job = activeJobs.get(row.original.active_job ?? "");
          return (
            <>
              <StatusBadge status={stackboxState(row.original, job)} />
              {job && (
                <span
                  className="cellnote"
                  title={`${jobKindLabels[job.kind]}${job.phase ? ` · ${job.phase}` : ""}`}
                >
                  {jobKindLabels[job.kind]}
                  {job.phase ? ` · ${job.phase}` : ""}
                </span>
              )}
            </>
          );
        },
      },
      {
        id: "resources",
        header: "VM",
        // The column counts running VMs, so the header sorts by that count.
        accessorFn: (stackbox) =>
          stackbox.nodes.filter((n) => n.status === "running").length,
        cell: ({ row }) => (
          <span className="vmcount">
            {row.original.nodes.filter((n) => n.status === "running").length}
            <small> / {stackboxNodeCount(row.original)}</small>
            <small className="cellnote">
              {memory(stackboxMemory(row.original))}
            </small>
          </span>
        ),
      },
      {
        id: "services",
        header: "서비스",
        enableSorting: false,
        cell: ({ row }) => {
          const components = row.original.plan?.components;
          if (!components?.length)
            return <span className="muted">기존 환경</span>;
          const shown = components.slice(0, tagLimit);
          return (
            <div
              className="tags"
              title={components.map((c) => componentLabel(c)).join(", ")}
            >
              {shown.map((c) => (
                <span className="tag" key={c}>
                  {componentLabel(c)}
                </span>
              ))}
              {components.length > shown.length && (
                <span className="tag more">
                  +{components.length - shown.length}
                </span>
              )}
            </div>
          );
        },
      },
      {
        accessorKey: "created_at",
        header: "생성",
        cell: ({ row }) => (
          <span className="date-cell">{dateTime(row.original.created_at)}</span>
        ),
      },
      {
        id: "action",
        header: "",
        enableSorting: false,
        cell: ({ row }) => (
          <Link
            to="/stackboxes/$stackboxId"
            params={{ stackboxId: row.original.id }}
            className="icon-button"
            aria-label={`${row.original.id} 상세 보기`}
            tabIndex={-1}
          >
            <ChevronRight size={16} />
          </Link>
        ),
      },
    ],
    [activeJobs, localHosts],
  );
  const table = useReactTable({
    data,
    columns,
    state: { sorting, globalFilter: search, pagination },
    onSortingChange: (updater) => {
      setSortingState(updater);
      firstPage();
    },
    onPaginationChange: setPagination,
    autoResetPageIndex: false,
    globalFilterFn: (row, _id, value: string) => {
      const s = row.original;
      const components = s.plan?.components ?? [];
      const haystack = [
        s.id,
        s.owner,
        s.host_id,
        s.openstack?.release,
        s.openstack?.codename,
        s.plan?.release,
        ...components,
        ...components.map((c) => componentLabel(c)),
      ]
        .filter(Boolean)
        .join(" ")
        .toLowerCase();
      return value
        .toLowerCase()
        .split(/\s+/)
        .filter(Boolean)
        .every((term) => haystack.includes(term));
    },
    getCoreRowModel: getCoreRowModel(),
    getFilteredRowModel: getFilteredRowModel(),
    getSortedRowModel: getSortedRowModel(),
    getPaginationRowModel: getPaginationRowModel(),
  });
  // Every host reserves guest memory against its own budget; this sums them.
  const capacities = (hosts.data ?? []).flatMap((h) =>
    h.capacity ? [h.capacity] : [],
  );
  const reserved = capacities.reduce(
    (sum, c) => sum + c.memory_reserved_mib,
    0,
  );
  const budget = capacities.reduce((sum, c) => sum + c.memory_budget_mib, 0);
  const ratio = budget ? Math.min(100, (reserved / budget) * 100) : 0;
  return (
    <>
      <PageHeading
        eyebrow="YOUR ENVIRONMENTS"
        title="Stackboxes"
        description="OpenStack 환경을 만들고, 배포하고, 한곳에서 관리하세요."
        actions={<CreateStackboxDialog />}
      />
      <section className="metrics-grid" aria-label="Stackbox 요약">
        <Metric
          label="전체 stackbox"
          icon={<Layers size={16} />}
          value={total}
          onFilter={() => setStatus("all")}
          pressed={status === "all"}
          detail={
            <>
              <button
                type="button"
                className="metric-filter metric-positive"
                aria-pressed={status === "ready"}
                onClick={() => setStatus(status === "ready" ? "all" : "ready")}
              >
                Ready {stackboxes.data ? counts.get("ready") ?? 0 : "—"}
              </button>
              <span className="metric-separator">·</span>
              <button
                type="button"
                className="metric-filter"
                aria-pressed={status === "attention"}
                onClick={() =>
                  setStatus(status === "attention" ? "all" : "attention")
                }
              >
                실패·점검 {stackboxes.data ? attentionCount : "—"}
              </button>
            </>
          }
        />
        <Metric
          label="실행 중인 VM"
          icon={<Server size={16} />}
          value={stackboxes.data?.reduce(
            (sum, f) =>
              sum + f.nodes.filter((n) => n.status === "running").length,
            0,
          )}
          detail="stackbox마다 독립된 가상 머신"
        />
        <div className="metric-card">
          <div className="metric-label">
            호스트 예약 메모리
            <Cpu size={16} />
          </div>
          <div className="metric-value">
            {hosts.data ? memory(reserved) : "—"}
            <small>/ {hosts.data ? memory(budget) : "—"}</small>
          </div>
          <div className="meter">
            <span style={{ width: `${ratio}%` }} />
          </div>
        </div>
        <Metric
          label="진행 중인 작업"
          icon={<Activity size={16} />}
          value={jobs.data?.filter(activeJob).length}
          detail={
            <Link to="/jobs" className="metric-link">
              작업 내역 보기
              <ArrowRight size={14} />
            </Link>
          }
        />
      </section>
      {stackboxes.error && (
        <ErrorNotice
          error={stackboxes.error}
          retry={() => {
            void stackboxes.refetch();
          }}
        />
      )}
      <div className="toolbar">
        <div className="filter-chips" role="group" aria-label="Stackbox 상태 필터">
          {[{ value: "all", label: "전체" }, ...statusFilters]
            .filter((f) => f.value === "all" || counts.get(f.value) || status === f.value)
            .map((f) => (
              <button
                type="button"
                key={f.value}
                className="filter-chip"
                aria-pressed={status === f.value}
                onClick={() => setStatus(f.value)}
              >
                {f.label}{" "}
                <span className="chip-count">
                  {f.value === "all" ? total ?? "—" : counts.get(f.value) ?? 0}
                </span>
              </button>
            ))}
        </div>
        <div className="toolbar-right">
          <div className="search-input">
            <Search size={16} />
            <input
              aria-label="Stackbox 검색"
              placeholder="이름·담당자·호스트·릴리스·서비스 검색…"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
            />
          </div>
        </div>
      </div>
      <section className="panel" aria-label="Stackbox 목록">
        {stackboxes.isPending ? (
          <Loading label="Stackbox를 불러오는 중" />
        ) : !stackboxes.error && !stackboxes.data?.length ? (
          <EmptyState
            icon={<StackboxIllustration />}
            title="첫 번째 stackbox를 만들어보세요"
            description="control VM과 compute VM으로 이루어진 독립된 OpenStack 환경. 프로필과 설치할 서비스를 선택하세요."
            action={<CreateStackboxDialog prominent />}
          />
        ) : stackboxes.data && table.getRowModel().rows.length === 0 ? (
          <EmptyState
            icon={<Search size={24} />}
            title="검색 결과가 없습니다"
            description="다른 이름을 검색하거나 상태 필터를 변경해보세요."
            action={
              <Button
                onClick={() => {
                  setSearchState("");
                  setStatusState("all");
                  firstPage();
                }}
              >
                필터 초기화
              </Button>
            }
          />
        ) : (
          stackboxes.data && (
            <>
              <div className="table-scroll">
                <table className="data-table">
                  <thead>
                    {table.getHeaderGroups().map((g) => (
                      <tr key={g.id}>
                        {g.headers.map((h) => (
                          <th
                            key={h.id}
                            aria-sort={
                              h.column.getCanSort()
                                ? h.column.getIsSorted() === "asc"
                                  ? "ascending"
                                  : h.column.getIsSorted() === "desc"
                                    ? "descending"
                                    : "none"
                                : undefined
                            }
                          >
                            {h.column.getCanSort() ? (
                              <button
                                onClick={h.column.getToggleSortingHandler()}
                              >
                                {flexRender(
                                  h.column.columnDef.header,
                                  h.getContext(),
                                )}
                                {h.column.getIsSorted() ? (
                                  <ArrowDown
                                    size={14}
                                    className={
                                      h.column.getIsSorted() === "asc"
                                        ? "rotate-180"
                                        : ""
                                    }
                                  />
                                ) : (
                                  <ArrowUpDown size={14} />
                                )}
                              </button>
                            ) : (
                              flexRender(
                                h.column.columnDef.header,
                                h.getContext(),
                              )
                            )}
                          </th>
                        ))}
                      </tr>
                    ))}
                  </thead>
                  <tbody>
                    {table.getRowModel().rows.map((row) => (
                      <tr key={row.id}>
                        {row.getVisibleCells().map((cell) => (
                          <td key={cell.id} data-col={cell.column.id}>
                            {flexRender(
                              cell.column.columnDef.cell,
                              cell.getContext(),
                            )}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
              <div className="table-footer">
                <span>
                  {table.getFilteredRowModel().rows.length}개 stackbox ·{" "}
                  {table.getState().pagination.pageIndex + 1} /{" "}
                  {Math.max(1, table.getPageCount())} 페이지
                </span>
                <div className="flex gap-1">
                  <Button
                    variant="ghost"
                    aria-label="이전 페이지"
                    onClick={() => table.previousPage()}
                    disabled={!table.getCanPreviousPage()}
                  >
                    <ChevronLeft size={16} />
                  </Button>
                  <Button
                    variant="ghost"
                    aria-label="다음 페이지"
                    onClick={() => table.nextPage()}
                    disabled={!table.getCanNextPage()}
                  >
                    <ChevronRight size={16} />
                  </Button>
                </div>
              </div>
            </>
          )
        )}
      </section>
      <div className="below-grid">
        <section className="panel host-overview" aria-label="호스트 용량">
          <div className="panel-toolbar">
            <h2 className="flex items-center gap-2">
              <Cpu size={16} />
              호스트 용량
            </h2>
            <Link to="/hosts" className="text-link">
              Hosts
              <ArrowRight size={14} />
            </Link>
          </div>
          <div className="panel-body">
            {hosts.error ? (
              <ErrorNotice error={hosts.error} />
            ) : hosts.isPending ? (
              <Loading />
            ) : !capacities.length ? (
              <p className="capacity-note">
                준비된 호스트가 없습니다. Hosts에서 로컬 호스트나 원격 서버를
                등록하세요.
              </p>
            ) : (
              hosts.data && (
                <>
                  <div className="capacity-top">
                    <span>
                      {memory(reserved)} <small>예약됨</small>
                    </span>
                    <span className="muted">한도 {memory(budget)}</span>
                  </div>
                  <div className="capacity-meter">
                    <span style={{ width: `${ratio}%` }} />
                  </div>
                  <div className="capacity-legend">
                    <span>
                      <i />
                      Stackbox 예약
                    </span>
                    <span>
                      <i className="ghost" />
                      추가 예약 가능 {memory(Math.max(0, budget - reserved))}
                    </span>
                  </div>
                  <p className="capacity-note">
                    점검한 호스트 {capacities.length}대의 게스트 메모리 예약
                    합계입니다. 현재 호스트 사용량과는 다를 수 있습니다.
                  </p>
                </>
              )
            )}
          </div>
        </section>
        <section className="getting-started" aria-label="작업 흐름">
          <div className="panel-toolbar">
            <h2 className="flex items-center gap-2">
              <Network size={16} />
              작은 환경, 완전한 워크플로
            </h2>
          </div>
          <div className="workflow-steps">
            <span>
              <b>01</b>VM 생성
            </span>
            <ArrowRight size={14} />
            <span>
              <b>02</b>OpenStack 배포
            </span>
            <ArrowRight size={14} />
            <span>
              <b>03</b>API 연결
              <Check size={14} />
            </span>
          </div>
          <p>
            {catalog.data?.components?.length
              ? `OpenStack 서비스 ${catalog.data.components.length}개 지원 · `
              : ""}
            배포는 한 번에 하나씩 실행됩니다.
          </p>
        </section>
      </div>
    </>
  );
}
function Metric({
  label,
  icon,
  value,
  detail,
  onFilter,
  pressed,
}: {
  label: string;
  icon: React.ReactNode;
  value: number | undefined;
  detail: React.ReactNode;
  onFilter?: () => void;
  pressed?: boolean;
}) {
  return (
    <div className="metric-card">
      {onFilter ? (
        <button
          type="button"
          className="metric-label metric-filter"
          aria-pressed={pressed}
          onClick={onFilter}
        >
          {label}
          {icon}
        </button>
      ) : (
        <div className="metric-label">
          {label}
          {icon}
        </div>
      )}
      <div className="metric-value">
        {value ?? "—"}
        <small>개</small>
      </div>
      <div className="metric-detail">{detail}</div>
    </div>
  );
}
function StackboxIllustration() {
  return (
    <div className="stackbox-illustration" aria-hidden="true">
      <span className="illustration-line horizontal" />
      <span className="illustration-line vertical" />
      <span className="illustration-node side-node left-node">
        <Server size={19} />
      </span>
      <span className="illustration-node main-node">
        <Boxes size={29} strokeWidth={1.5} />
        <i>
          <Check size={13} strokeWidth={3} />
        </i>
      </span>
      <span className="illustration-node side-node right-node">
        <Server size={19} />
      </span>
    </div>
  );
}
