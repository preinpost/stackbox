mod backend;
mod buckets;
pub mod bundle;
mod gpu;
pub(crate) mod hosts;
mod logs;
mod releases;
mod snapshots;
mod store;
mod transfers;

use crate::link::endpoint_proxy::{EndpointProxy, Exposed, exposure_urls, public_services};
use crate::{
    kolla::{DeployEvent, EventSink},
    model::*,
    remote::HostKind,
    stackbox::Role,
};
use anyhow::{Context, Result, anyhow, bail};
pub use backend::{Backend, MicrosandboxBackend};
pub use releases::describe as describe_release_plan;
use std::{
    collections::BTreeMap,
    net::{IpAddr, Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use store::{State, Store};
use tokio::sync::Semaphore;

#[derive(Clone)]
pub struct ManagerOptions {
    pub state_dir: PathBuf,
    pub public_bind: IpAddr,
    pub memory_budget_mib: u64,
    pub agent_binary: Option<PathBuf>,
    /// Release bucket to fetch this build's agents from, for platforms no local artifact covers.
    pub agent_url: Option<String>,
    /// Relay settings to start with when none are stored yet, from `STACKBOX_RELAY_URL`,
    /// `STACKBOX_RELAY_TLS` (`private` or `proxy`) and `STACKBOX_RELAY_BIND`. The portal changes them.
    pub relay: Option<crate::link::relay::RelaySettings>,
    /// Built stackbox kernels (`<dir>/<arch>/manifest.txt`), installed on hosts during
    /// preparation. `None` leaves every host on the stock microsandbox kernel, which cannot
    /// run an `mtty` GPU stackbox.
    pub libkrunfw_dir: Option<PathBuf>,
    /// Where stackbox-published kernels are downloaded from when `libkrunfw_dir` has none for a
    /// host, verified and cached under `state_dir/libkrunfw-cache`. `None` turns that off;
    /// [`ManagerOptions::local`] takes it from `STACKBOX_LIBKRUNFW_URL`.
    pub kernel_release_url: Option<String>,
}
impl ManagerOptions {
    pub fn local(state_dir: PathBuf) -> Self {
        let sys = sysinfo::System::new_all();
        Self {
            state_dir,
            public_bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            memory_budget_mib: sys.total_memory() / (1024 * 1024) * 80 / 100,
            agent_binary: std::env::var_os("STACKBOX_AGENT_PATH").map(PathBuf::from),
            // An empty STACKBOX_AGENT_URL turns published agents off.
            agent_url: match std::env::var("STACKBOX_AGENT_URL") {
                Ok(url) => Some(url).filter(|url| !url.trim().is_empty()),
                Err(_) => Some(crate::remote::artifact::RELEASE_URL.into()),
            },
            relay: std::env::var("STACKBOX_RELAY_URL")
                .ok()
                .filter(|url| !url.trim().is_empty())
                .map(|url| crate::link::relay::RelaySettings {
                    url,
                    mode: match std::env::var("STACKBOX_RELAY_TLS").as_deref() {
                        Ok("proxy") => crate::link::relay::RelayTlsMode::Proxy,
                        Ok("private") | Err(_) => crate::link::relay::RelayTlsMode::Private,
                        Ok(other) => {
                            eprintln!(
                                "relay: STACKBOX_RELAY_TLS={other} is not private or proxy; using private"
                            );
                            crate::link::relay::RelayTlsMode::Private
                        }
                    },
                    bind: std::env::var("STACKBOX_RELAY_BIND")
                        .ok()
                        .and_then(|bind| bind.parse().ok()),
                }),
            libkrunfw_dir: crate::kernel::artifacts_dir(),
            kernel_release_url: crate::kernel::release_url(),
        }
    }
}
pub fn default_state_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("XDG_DATA_HOME") {
        PathBuf::from(path).join("stackbox")
    } else {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| ".".into()))
            .join(".local/share/stackbox")
    }
}

#[derive(Clone)]
pub struct StackboxManager(Arc<Inner>);
struct Inner {
    store: Mutex<Store>,
    logs: Mutex<logs::Logs>,
    /// This machine's stackbox-agent, for a host registered as local.
    local_link: Arc<dyn crate::remote::link::AgentLink>,
    /// Sockets of hosts whose agents dial in.
    hub: Arc<crate::remote::hub::Hub>,
    /// Joins the switches of stackboxes that span hosts.
    relay: Arc<crate::link::relay::Relay>,
    /// The relay's CA and server certificate, with private TLS.
    relay_tls: std::sync::RwLock<Option<Arc<crate::link::tls::RelayTls>>>,
    /// The relay's listener once the daemon serves: its address, or why it does not listen.
    relay_listener: tokio::sync::Mutex<RelayListener>,
    /// A quick tunnel's current address, which new stackboxes that span hosts get.
    tunnel_url: Mutex<Option<String>>,
    /// Each exposed stackbox's own endpoint proxy and Cloudflare quick tunnel, by stackbox ID.
    stackbox_tunnels: Mutex<std::collections::HashMap<String, StackboxTunnel>>,
    /// Serializes starting a stackbox's tunnel, so two calls never run two for one stackbox.
    exposure_gate: tokio::sync::Mutex<()>,
    /// What each host of a stackbox that spans hosts gets at create, secrets included, until
    /// its create job has handed it over. Only hashes are stored.
    spreads:
        Mutex<std::collections::HashMap<String, Vec<(String, crate::remote::protocol::Share)>>>,
    options: ManagerOptions,
    create_gate: Semaphore,
    deploy_gate: Semaphore,
    /// Serializes capture, export and import, which each move the whole VM disk.
    snapshot_gate: Semaphore,
    accepting: AtomicBool,
    vault: crate::remote::Vault,
    host_gate: Semaphore,
    /// Hosts whose plain connection check is running, so a slow one is not doubled up.
    probing: Probing,
    /// The Linux stackbox-agent the local host's multi-node guests run, where this binary is not one.
    guest_agent: std::sync::RwLock<Option<PathBuf>>,
    /// Agent binaries loaded at startup, by platform.
    artifacts: std::collections::BTreeMap<String, Arc<crate::remote::artifact::Artifact>>,
    /// This build's released agents for the other platforms, by platform.
    published: std::sync::RwLock<
        std::collections::BTreeMap<String, Arc<crate::remote::artifact::Published>>,
    >,
    /// One snapshot copy to a host at a time, by snapshot and host.
    copy_locks: Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}
#[derive(Debug)]
pub struct NotFound(pub String);
impl std::fmt::Display for NotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} not found", self.0)
    }
}
impl std::error::Error for NotFound {}
#[derive(Debug)]
pub struct Conflict(pub String);
impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Conflict {}
fn conflict(message: impl Into<String>) -> anyhow::Error {
    Conflict(message.into()).into()
}
#[derive(Debug)]
pub struct BadRequest(pub String);
impl std::fmt::Display for BadRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for BadRequest {}
fn bad_request(message: impl Into<String>) -> anyhow::Error {
    BadRequest(message.into()).into()
}
/// Refuses an `mtty` stackbox whose VM runs on a host that has not verified stackbox's kernel.
///
/// The mediated device is the guest kernel's, so the kernel that matters is the one the
/// target host's agent boots its VMs from — local, SSH or dial-in. Preparation installs it
/// and boots the verification VM there; the reply leaves `mtty_available`, `custom_kernel`
/// and `gpu_kernel` in the host's inspection, which is all this reads. The coordinator's own
/// kernel is deliberately not consulted: this machine may never have been prepared, and its
/// VMs may never be the ones that carry the device.
fn ensure_mtty_host(state: &State, host_id: &str) -> Result<()> {
    let stored = state
        .hosts
        .get(host_id)
        .ok_or_else(|| NotFound(format!("host '{host_id}'")))?;
    let Some(inspection) = stored.host.inspection.as_ref() else {
        return Err(mtty_host_error(
            host_id,
            "it has not been inspected yet".into(),
        ));
    };
    if inspection.mtty_available {
        return Ok(());
    }
    let why = match inspection.custom_kernel.as_deref() {
        Some(kernel) => {
            let types = inspection.gpu_kernel.as_ref().map(|gpu| {
                gpu.mdev_types
                    .iter()
                    .map(|mdev| mdev.name.as_str())
                    .collect::<Vec<_>>()
            });
            match types {
                Some(types) if !types.is_empty() => format!(
                    "its verification VM booted stackbox's kernel {kernel} but offered no mtty-1 mediated device type (it offered {})",
                    types.join(", ")
                ),
                Some(_) => format!(
                    "its verification VM booted stackbox's kernel {kernel} but offered no mtty-1 mediated device type"
                ),
                None => format!(
                    "its verification VM booted stackbox's kernel {kernel}, but no GPU probe was recorded for it"
                ),
            }
        }
        None => match inspection.custom_kernel_reason.as_deref() {
            Some(reason) => format!("it boots the stock microsandbox kernel ({reason})"),
            None => {
                "it boots the stock microsandbox kernel, which has no mtty mediated device".into()
            }
        },
    };
    Err(mtty_host_error(host_id, why))
}
/// Checks that `host_id` can pass `pci_devices` through to a compute VM: every address is a
/// device on the host that is `vfio_ready` (bound to `vfio-pci` in an exclusive IOMMU group).
/// stackbox never unbinds a host driver itself, so a device bound to anything else is refused.
/// A device a live stackbox already passes through on the same host is refused too, since one
/// physical device cannot sit in two VMs. A deleted stackbox releases its devices.
fn ensure_pci_host(state: &State, host_id: &str, pci_devices: &[String]) -> Result<()> {
    if pci_devices.is_empty() {
        return Ok(());
    }
    let stored = state
        .hosts
        .get(host_id)
        .ok_or_else(|| NotFound(format!("host '{host_id}'")))?;
    let Some(inspection) = stored.host.inspection.as_ref() else {
        return Err(bad_request(format!(
            "host '{host_id}' has not been inspected yet, so its PCI devices are unknown; check it under Hosts"
        )));
    };
    // The upstream msb shares the fork's version string, so only the inspection's flag tells
    // whether this host's msb can start a VM with the PCI and IOMMU flags a stackbox needs.
    if !inspection.msb_pci_capable {
        return Err(bad_request(format!(
            "host '{host_id}' msb binary does not support PCI passthrough (--pci/--iommu)"
        )));
    }
    // Only stackbox's libkrunfw kernel carries the vfio support a passed-through device needs;
    // a stock kernel host is refused before any VM boots.
    if inspection.custom_kernel.is_none() {
        let why = inspection
            .custom_kernel_reason
            .as_deref()
            .map(|reason| format!(" ({reason})"))
            .unwrap_or_default();
        return Err(bad_request(format!(
            "host '{host_id}' boots the stock microsandbox kernel{why}, which cannot pass PCI devices through; prepare that host so stackbox installs its kernel (`stackbox host prepare {host_id}`), then try again"
        )));
    }
    for bdf in pci_devices {
        let ready = inspection
            .pci_devices
            .iter()
            .any(|device| &device.bdf == bdf && device.vfio_ready);
        if !ready {
            return Err(bad_request(format!(
                "host '{host_id}' does not have vfio-ready PCI device '{bdf}'; bind it to vfio-pci on that host (its IOMMU group must be otherwise unbound or vfio-pci) and check the host again"
            )));
        }
    }
    for stackbox in state.stackboxes.values() {
        if stackbox.status == StackboxStatus::Deleted {
            continue;
        }
        let Some(plan) = stackbox.plan.as_ref() else {
            continue;
        };
        if plan.pci_devices.is_empty() || stackbox.host_of("compute-1") != Some(host_id) {
            continue;
        }
        if let Some(bdf) = pci_devices
            .iter()
            .find(|bdf| plan.pci_devices.contains(bdf))
        {
            return Err(conflict(format!(
                "PCI device '{bdf}' on host '{host_id}' is already passed through to stackbox '{}'; choose another device or delete that stackbox first",
                stackbox.id
            )));
        }
    }
    Ok(())
}
/// Why `host_id` cannot take an `mtty` stackbox yet, and what fixes it on that host.
fn mtty_host_error(host_id: &str, why: String) -> anyhow::Error {
    bad_request(format!(
        "host '{host_id}' cannot run an mtty GPU stackbox yet: {why}; prepare that host so stackbox installs its kernel and boots the verification VM with it (`stackbox host prepare {host_id}`, or prepare it under Hosts in the portal), then create the stackbox again (docs/gpu.md)"
    ))
}
/// A deploy whose host-side job this coordinator lost; it may still be running there.
#[derive(Debug)]
struct Detached(String);
impl std::fmt::Display for Detached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Detached {}
/// How long a deploy keeps trying to reach its host-side job again before giving it up.
/// How long a plain connection check of an SSH host may take before it counts as a failure.
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// Failed checks in a row before a host is called unreachable.
const FAILURES_BEFORE_UNREACHABLE: u32 = 2;

/// The hosts with a connection check running now.
#[derive(Default)]
struct Probing(std::sync::Mutex<std::collections::BTreeSet<String>>);

/// Held while one connection check of a host runs.
struct ProbeClaim<'a> {
    probing: &'a Probing,
    host: String,
}

impl Probing {
    fn claim(&self, host: &str) -> Option<ProbeClaim<'_>> {
        let mut hosts = self.0.lock().unwrap_or_else(|e| e.into_inner());
        hosts.insert(host.into()).then(|| ProbeClaim {
            probing: self,
            host: host.into(),
        })
    }
}

impl Drop for ProbeClaim<'_> {
    fn drop(&mut self) {
        let mut hosts = self.probing.0.lock().unwrap_or_else(|e| e.into_inner());
        hosts.remove(&self.host);
    }
}

const REATTACH_FOR: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 600 });
const REATTACHING: &str = "Coordinator restarted; re-attaching to the running deploy";

impl StackboxManager {
    pub async fn open(options: ManagerOptions) -> Result<Self> {
        let link = crate::remote::link::ProcessLink::current()?;
        let guest_agent = link.guest_agent.clone();
        let manager = Self::with_link(options, Arc::new(link)).await?;
        if let Some(path) = manager.write_guest_agent()? {
            let _ = guest_agent.set(path);
        }
        Ok(manager)
    }
    /// Off Linux, the local agent cannot hand its own binary to the guests of multi-node
    /// stackboxes; give it the loaded Linux agent for this architecture instead.
    fn write_guest_agent(&self) -> Result<Option<PathBuf>> {
        if cfg!(target_os = "linux") {
            return Ok(None);
        }
        let platform = format!("linux-{}", crate::model::current_arch());
        let Some(artifact) = self.0.artifacts.get(&platform) else {
            return Ok(None);
        };
        let dir = self.0.options.state_dir.join("guest");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("stackbox-agent-{platform}"));
        if std::fs::read(&path).ok().as_deref() != Some(&artifact.bytes[..]) {
            let staging = dir.join(format!(".stackbox-agent-{}", uuid::Uuid::new_v4()));
            std::fs::write(&staging, &artifact.bytes[..])?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o755))?;
            }
            std::fs::rename(&staging, &path)?;
        }
        *self
            .0
            .guest_agent
            .write()
            .map_err(|_| anyhow!("guest agent lock poisoned"))? = Some(path.clone());
        Ok(Some(path))
    }
    /// Runs the local host's agent in-process on `backend`, so tests need no VMs.
    pub async fn with_backend(options: ManagerOptions, backend: Arc<dyn Backend>) -> Result<Self> {
        let agent =
            crate::remote::agent::Agent::in_process(options.state_dir.join("agent"), backend);
        Self::with_link(
            options,
            Arc::new(crate::remote::link::InProcessLink {
                agent: Arc::new(agent),
            }),
        )
        .await
    }
    async fn with_link(
        options: ManagerOptions,
        local_link: Arc<dyn crate::remote::link::AgentLink>,
    ) -> Result<Self> {
        let mut agent_paths = Vec::new();
        if let Some(path) = &options.agent_binary {
            agent_paths.push(path.clone());
        }
        // Unit tests must not pick up developer binaries from the working tree.
        let agent_dir = std::env::var_os("STACKBOX_AGENT_DIR")
            .map(PathBuf::from)
            .or_else(|| {
                if cfg!(test) {
                    None
                } else {
                    Some(PathBuf::from("dist/agent"))
                }
            });
        if let Some(agent_dir) = agent_dir {
            agent_paths.extend(crate::remote::artifact::binaries_in(&agent_dir));
        }
        let artifacts = crate::remote::artifact::load_all(&agent_paths)?
            .into_iter()
            .map(|(platform, artifact)| (platform, Arc::new(artifact)))
            .collect();
        let store = Store::open(&options.state_dir)?;
        let vault = crate::remote::Vault::open(
            &options.state_dir,
            store.state.hosts.values().any(|h| h.credentials.is_some())
                || !store.state.buckets.is_empty()
                || !store.state.relay_keys.is_empty(),
        )?;
        for host in store.state.hosts.values() {
            // A missing/wrong key must never silently discard or replace existing credentials.
            if let Some(credentials) = &host.credentials {
                vault.unseal::<crate::remote::Credentials>(credentials, &host.aad())?;
            }
        }
        for stored in store.state.buckets.values() {
            vault.unseal::<crate::s3::BucketSecret>(&stored.secret, &stored.aad())?;
        }
        // Archives of transfers a stopped daemon left; holding the state lock, none is running.
        let _ = std::fs::remove_dir_all(options.state_dir.join("transfers"));
        let logs = logs::Logs::new(&options.state_dir)?;
        let mut store = store;
        if store.state.relay.is_none() && options.relay.is_some() {
            store.update(|state| {
                state.relay = options.relay.clone();
                Ok(())
            })?;
        }
        let relay_tls = match &store.state.relay {
            Some(settings) => relay_tls(&options.state_dir, settings)?,
            None => None,
        };
        let manager = Self(Arc::new(Inner {
            store: Mutex::new(store),
            logs: Mutex::new(logs),
            local_link,
            hub: Arc::default(),
            relay: Arc::default(),
            relay_tls: std::sync::RwLock::new(relay_tls),
            relay_listener: Default::default(),
            tunnel_url: Default::default(),
            stackbox_tunnels: Default::default(),
            exposure_gate: tokio::sync::Mutex::new(()),
            spreads: Default::default(),
            options,
            create_gate: Semaphore::new(1),
            deploy_gate: Semaphore::new(1),
            snapshot_gate: Semaphore::new(1),
            accepting: AtomicBool::new(true),
            vault,
            host_gate: Semaphore::new(2),
            probing: Default::default(),
            guest_agent: Default::default(),
            artifacts,
            published: Default::default(),
            copy_locks: Default::default(),
        }));
        let mut resumed = Vec::new();
        manager.update(|state| {
            for job in state.host_jobs.values_mut().filter(|j| j.status.active()) {
                job.status = JobStatus::Interrupted;
                job.error = Some(
                    "daemon stopped during this job; inspect the remote host before retrying"
                        .into(),
                );
                job.finished_at = Some(now());
                if let Some(stored) = state.hosts.get_mut(&job.host_id) {
                    stored.host.status = crate::remote::HostStatus::Failed;
                    stored.host.active_job = None;
                    stored.host.error = job.error.clone();
                    stored.host.updated_at = now();
                }
            }
            for job in state.jobs.values_mut().filter(|j| j.status.active()) {
                // Its steps are jobs of their own, recovered on their own.
                if job.kind == JobKind::Assemble {
                    releases::interrupt(job);
                    continue;
                }
                // A deploy runs on as its host-side job; follow it again instead of giving it up.
                if job.kind == JobKind::Deploy && job.remote_job_id.is_some() {
                    job.status = JobStatus::Running;
                    if let Some(stackbox) = state.stackboxes.get_mut(&job.stackbox_id) {
                        stackbox.step = Some(REATTACHING.into());
                        stackbox.updated_at = now();
                    }
                    resumed.push(job.clone());
                    continue;
                }
                // An expansion commits its plan only after Kolla accepted the new compute.
                // A stop between that commit and the job's own finish did all the work.
                if job.kind == JobKind::Expand {
                    let index = job
                        .target_node
                        .as_deref()
                        .and_then(|node| node.strip_prefix("compute-"))
                        .and_then(|index| index.parse::<u8>().ok());
                    if let (Some(index), Some(stackbox)) =
                        (index, state.stackboxes.get_mut(&job.stackbox_id))
                        && stackbox
                            .plan
                            .as_ref()
                            .is_some_and(|plan| plan.computes >= index)
                    {
                        job.status = JobStatus::Succeeded;
                        job.error = None;
                        job.finished_at = Some(now());
                        stackbox.active_job = None;
                        stackbox.status = StackboxStatus::Ready;
                        stackbox.error = None;
                        stackbox.step = None;
                        stackbox.updated_at = now();
                        continue;
                    }
                }
                job.status = JobStatus::Interrupted;
                job.error = Some(
                    "daemon stopped during this job; inspect the VMs and retry explicitly".into(),
                );
                job.finished_at = Some(now());
                job.end_step(true, now());
                if let Some(stackbox) = state.stackboxes.get_mut(&job.stackbox_id) {
                    stackbox.active_job = None;
                    stackbox.status = StackboxStatus::Failed;
                    stackbox.error = job.error.clone();
                    stackbox.updated_at = now();
                }
            }
            snapshots::recover_interrupted(state);
            Ok(())
        })?;
        for stackbox in manager.list()? {
            manager.authorize_uplinks(&stackbox);
        }
        manager.reconcile().await?;
        for job in resumed {
            manager.log(
                &job.stackbox_id,
                &job.id,
                job.phase,
                format!("{REATTACHING}\n"),
            )?;
            manager.spawn(job, None);
        }
        manager.abort_pending_uploads();
        Ok(manager)
    }
    /// Writes and fsyncs `state.json` under the store lock. On a multi-thread runtime worker the
    /// blocking section runs in `block_in_place`, so the worker's other tasks move to another
    /// thread instead of waiting on the disk. A current-thread runtime (where `block_in_place`
    /// panics) and plain threads run it inline as before.
    fn update<T>(&self, f: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let write = || {
            self.0
                .store
                .lock()
                .map_err(|_| anyhow!("state mutex poisoned"))?
                .update(f)
        };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
                tokio::task::block_in_place(write)
            }
            _ => write(),
        }
    }
    pub fn list(&self) -> Result<Vec<StackboxRecord>> {
        Ok(self
            .0
            .store
            .lock()
            .map_err(|_| anyhow!("state mutex poisoned"))?
            .state
            .stackboxes
            .values()
            .filter(|f| f.status != StackboxStatus::Deleted)
            .cloned()
            .collect())
    }
    pub fn get(&self, id: &str) -> Result<StackboxRecord> {
        self.0
            .store
            .lock()
            .map_err(|_| anyhow!("state mutex poisoned"))?
            .state
            .stackboxes
            .get(id)
            .cloned()
            .ok_or_else(|| NotFound(format!("stackbox '{id}'")).into())
    }
    pub fn job(&self, id: &str) -> Result<Job> {
        self.0
            .store
            .lock()
            .map_err(|_| anyhow!("state mutex poisoned"))?
            .state
            .jobs
            .get(id)
            .cloned()
            .ok_or_else(|| NotFound(format!("job '{id}'")).into())
    }
    pub fn jobs(&self) -> Result<Vec<Job>> {
        Ok(self
            .0
            .store
            .lock()
            .map_err(|_| anyhow!("state mutex poisoned"))?
            .state
            .jobs
            .values()
            .cloned()
            .collect())
    }
    pub fn logs(&self, stackbox: &str, after: u64, limit: usize) -> Result<Vec<LogEntry>> {
        self.get(stackbox)?;
        self.0
            .logs
            .lock()
            .map_err(|_| anyhow!("log mutex poisoned"))?
            .tail(stackbox, after, limit)
    }
    fn log(
        &self,
        stackbox: &str,
        job: &str,
        phase: Option<crate::kolla::Phase>,
        message: String,
    ) -> Result<()> {
        self.0
            .logs
            .lock()
            .map_err(|_| anyhow!("log mutex poisoned"))?
            .append(stackbox, job, phase, message)
    }
    pub async fn endpoints(&self, id: &str) -> Result<Endpoints> {
        let stackbox = self.get(id)?;
        if stackbox.status != StackboxStatus::Ready || stackbox.active_job.is_some() {
            return Err(conflict(
                "endpoints are available after a successful deployment",
            ));
        }
        let components = stackbox_components(&stackbox);
        let relay_exposure = if self.read(|state| state.relay_tokens.contains_key(id))? {
            Some(self.exposure_status(&stackbox)?)
        } else {
            None
        };
        let mut endpoints = self
            .backend_for(&stackbox)?
            .endpoints(id.into(), stackbox.exposure, components)
            .await?;
        endpoints.relay_exposure = relay_exposure;
        Ok(endpoints)
    }
    /// Expose a deployed stackbox's service endpoints through its own relay address, or rotate its
    /// token with `rotate`. The first exposure starts the stackbox's own Cloudflare quick tunnel,
    /// which needs no shared relay; its address comes once Cloudflare gives it (see
    /// [`RelayExposureState`]). An exposed stackbox keeps its token and tunnel otherwise.
    pub async fn set_relay_exposure(
        &self,
        id: &str,
        request: RelayExposureRequest,
    ) -> Result<RelayExposureStatus> {
        let stackbox = self.get(id)?;
        if stackbox.exposure.is_none()
            || stackbox.status != StackboxStatus::Ready
            || stackbox.active_job.is_some()
        {
            return Err(conflict(
                "relay endpoint access needs a deployed stackbox with no job running",
            ));
        }
        if let Some(host_id) = stackbox.host_id.as_deref()
            && self.host(host_id)?.kind == HostKind::Agent
        {
            return Err(conflict(
                "relay endpoint access currently supports local and SSH hosts; dial-in agent hosts are not yet supported",
            ));
        }
        self.update(|state| {
            if request.rotate || !state.relay_tokens.contains_key(id) {
                state.relay_tokens.insert(id.to_owned(), new_relay_token()?);
            }
            Ok(())
        })?;
        self.ensure_stackbox_tunnel(&stackbox).await?;
        self.exposure_status(&stackbox)
    }
    /// Give an exposed stackbox its endpoint proxy table and its quick tunnel, or update the table
    /// of the ones it has. A new token reaches a running proxy at once, without restarting
    /// cloudflared.
    async fn ensure_stackbox_tunnel(&self, stackbox: &StackboxRecord) -> Result<()> {
        let _gate = self.0.exposure_gate.lock().await;
        let token = self
            .read(|state| state.relay_tokens.get(&stackbox.id).cloned())?
            .context("the stackbox has no relay token")?;
        let exposure = stackbox
            .exposure
            .as_ref()
            .context("the stackbox is not deployed")?;
        let exposed = Exposed {
            token,
            host: exposure.host.clone(),
            port_base: exposure.port_base,
            services: public_services(&stackbox_components(stackbox)),
        };
        if let Some(tunnel) = lock_unpoisoned(&self.0.stackbox_tunnels).get(&stackbox.id) {
            tunnel.set_exposed(exposed);
            return Ok(());
        }
        let fresh = self
            .start_stackbox_tunnel(&stackbox.id, exposed.clone())
            .await?;
        lock_unpoisoned(&self.0.stackbox_tunnels).insert(stackbox.id.clone(), fresh);
        Ok(())
    }
    /// Bind a stackbox's own listener on loopback and start its quick tunnel to it.
    async fn start_stackbox_tunnel(&self, id: &str, exposed: Exposed) -> Result<StackboxTunnel> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .context("bind the stackbox's relay listener")?;
        let addr = listener.local_addr()?;
        let proxy = Arc::new(EndpointProxy::default());
        let url = Arc::new(Mutex::new(None));
        let exposed = Arc::new(Mutex::new(Some(exposed)));
        publish(&proxy, id, &url, &exposed);
        let app = crate::link::endpoint_proxy::router(proxy.clone());
        let server = tokio::spawn(async move {
            if let Err(error) = axum::serve(listener, app).await {
                eprintln!("stackbox relay listener stopped: {error}");
            }
        });
        let tunnel = self.spawn_quick_tunnel(id, addr, &proxy, &url, &exposed);
        Ok(StackboxTunnel {
            id: id.to_owned(),
            proxy,
            url,
            exposed,
            addr,
            listener: server,
            tunnel,
        })
    }
    /// The quick tunnel that carries a stackbox's listener to the internet. Its address goes to
    /// the proxy table once Cloudflare gives it.
    #[cfg(not(test))]
    fn spawn_quick_tunnel(
        &self,
        id: &str,
        addr: std::net::SocketAddr,
        proxy: &Arc<EndpointProxy>,
        url: &Arc<Mutex<Option<String>>>,
        exposed: &Arc<Mutex<Option<Exposed>>>,
    ) -> Option<crate::link::cloudflared::Tunnel> {
        let log_name = format!("cloudflared-sb-{id}.log");
        let stackbox = id.to_owned();
        let (proxy, url, exposed) = (proxy.clone(), url.clone(), exposed.clone());
        let on_url: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |new_url: String| {
            *lock_unpoisoned(&url) = Some(new_url);
            publish(&proxy, &stackbox, &url, &exposed);
        });
        Some(crate::link::cloudflared::Tunnel::start_with_log(
            &self.0.options.state_dir,
            &log_name,
            format!("http://{addr}"),
            on_url,
        ))
    }
    /// Tests run no cloudflared; they announce a stackbox's address with
    /// [`Self::announce_test_tunnel`].
    #[cfg(test)]
    fn spawn_quick_tunnel(
        &self,
        _id: &str,
        _addr: std::net::SocketAddr,
        _proxy: &Arc<EndpointProxy>,
        _url: &Arc<Mutex<Option<String>>>,
        _exposed: &Arc<Mutex<Option<Exposed>>>,
    ) -> Option<crate::link::cloudflared::Tunnel> {
        None
    }
    /// Hand a stackbox's tunnel address to its proxy, as Cloudflare would once the tunnel is up.
    #[cfg(test)]
    pub(crate) fn announce_test_tunnel(&self, id: &str, url: &str) {
        let tunnels = lock_unpoisoned(&self.0.stackbox_tunnels);
        let tunnel = tunnels.get(id).expect("the stackbox has a tunnel");
        *lock_unpoisoned(&tunnel.url) = Some(url.to_owned());
        publish(&tunnel.proxy, id, &tunnel.url, &tunnel.exposed);
    }
    /// Give each stackbox that is deployed and exposed its tunnel again, after the coordinator
    /// starts. Called by [`Self::start_relay`].
    pub async fn restore_relay_exposures(&self) {
        let Ok(stackboxes) = self.list() else { return };
        for stackbox in stackboxes {
            if stackbox.status != StackboxStatus::Ready
                || stackbox.active_job.is_some()
                || stackbox.exposure.is_none()
            {
                continue;
            }
            if !self
                .read(|state| state.relay_tokens.contains_key(&stackbox.id))
                .unwrap_or(false)
            {
                continue;
            }
            if let Err(error) = self.ensure_stackbox_tunnel(&stackbox).await {
                eprintln!("relay exposure of {}: {error:#}", stackbox.id);
            }
        }
    }
    /// Stop serving a stackbox's endpoints through the relay: its token goes, its tunnel stops,
    /// and the URLs and cookies handed out so far answer nothing.
    pub fn remove_relay_exposure(&self, id: &str) -> Result<RelayExposureStatus> {
        self.get(id)?;
        self.update(|state| {
            state.relay_tokens.remove(id);
            Ok(())
        })?;
        drop_stackbox_tunnel(&self.0.stackbox_tunnels, id);
        Ok(RelayExposureStatus {
            enabled: false,
            state: RelayExposureState::Off,
            relay_url: None,
            urls: BTreeMap::new(),
            error: None,
        })
    }
    /// A stackbox's relay exposure as its API shows it: the URLs once its tunnel has an address,
    /// `Starting` until then, and `Error` when the tunnel fails.
    fn exposure_status(&self, stackbox: &StackboxRecord) -> Result<RelayExposureStatus> {
        let Some(token) = self.read(|state| state.relay_tokens.get(&stackbox.id).cloned())? else {
            return Ok(RelayExposureStatus {
                enabled: false,
                state: RelayExposureState::Off,
                relay_url: None,
                urls: BTreeMap::new(),
                error: None,
            });
        };
        let tunnels = lock_unpoisoned(&self.0.stackbox_tunnels);
        let tunnel = tunnels.get(&stackbox.id);
        if let Some(url) = tunnel.and_then(|t| lock_unpoisoned(&t.url).clone()) {
            let urls = exposure_urls(&url, &stackbox.id, &token, &stackbox_components(stackbox));
            return Ok(RelayExposureStatus {
                enabled: true,
                state: RelayExposureState::Ready,
                relay_url: Some(url),
                urls,
                error: None,
            });
        }
        let error = tunnel
            .and_then(|t| t.tunnel.as_ref())
            .and_then(|t| t.status().error);
        Ok(match error {
            Some(error) => RelayExposureStatus {
                enabled: true,
                state: RelayExposureState::Error,
                relay_url: None,
                urls: BTreeMap::new(),
                error: Some(error),
            },
            None => RelayExposureStatus {
                enabled: true,
                state: RelayExposureState::Starting,
                relay_url: None,
                urls: BTreeMap::new(),
                error: None,
            },
        })
    }
    /// Set the faults of a multi-node stackbox VM's links (`node` is `control`, `compute-1`, ...),
    /// such as loss 1.0 to cut it off; `Impair::default()` heals it. It applies at once,
    /// whatever job the stackbox runs.
    pub async fn impair(
        &self,
        id: &str,
        node: &str,
        impair: crate::link::Impair,
    ) -> Result<StackboxRecord> {
        impair.validate().map_err(|e| bad_request(e.to_string()))?;
        let stackbox = self.get(id)?;
        if matches!(
            stackbox.status,
            StackboxStatus::Creating | StackboxStatus::Deleting | StackboxStatus::Deleted
        ) {
            return Err(conflict("faults apply to a created stackbox"));
        }
        let plan = stackbox
            .plan
            .as_ref()
            .filter(|plan| plan.multinode())
            .ok_or_else(|| conflict("only multi-node stackboxes have links to fault"))?;
        if !plan
            .nodes
            .iter()
            .any(|spec| crate::stackbox::suffix(spec.role, spec.index).as_deref() == Some(node))
        {
            return Err(NotFound(format!("VM '{node}' of stackbox '{id}'")).into());
        }
        self.node_backend(&stackbox, node)?
            .impair(id.into(), node.into(), impair)
            .await?;
        self.update(|state| {
            let stackbox = state
                .stackboxes
                .get_mut(id)
                .ok_or_else(|| NotFound(format!("stackbox '{id}'")))?;
            if impair == crate::link::Impair::default() {
                stackbox.faults.remove(node);
            } else {
                stackbox.faults.insert(node.into(), impair);
            }
            stackbox.updated_at = now();
            Ok(stackbox.clone())
        })
    }
    /// Fails unless the stackbox's VM can take a shell session. `node` picks a multi-node VM by
    /// suffix (`control`, `compute-1`); without it the shell opens on the all-in-one or control VM.
    pub fn check_terminal(&self, id: &str, node: Option<&str>) -> Result<StackboxRecord> {
        let stackbox = self.get(id)?;
        let vm = match node {
            None => stackbox
                .nodes
                .iter()
                .find(|vm| matches!(vm.role, Some(Role::AllInOne | Role::Control))),
            Some(node) => Some(
                stackbox
                    .nodes
                    .iter()
                    .find(|vm| {
                        vm.role
                            .and_then(|role| crate::stackbox::suffix(role, vm.index))
                            .as_deref()
                            == Some(node)
                    })
                    .ok_or_else(|| NotFound(format!("VM '{node}' of stackbox '{id}'")))?,
            ),
        };
        if !vm.is_some_and(|vm| vm.status == "running") {
            return Err(conflict("the shell needs the stackbox's VM to be running"));
        }
        Ok(stackbox)
    }
    /// Interactive shell in the stackbox's VM; it does not wait for or block the stackbox's jobs.
    pub async fn terminal(
        &self,
        id: &str,
        node: Option<&str>,
        size: crate::stackbox::TerminalSize,
        io: crate::stackbox::TerminalIo,
    ) -> Result<()> {
        let stackbox = self.check_terminal(id, node)?;
        if let Some(node) = node
            && stackbox
                .shares
                .iter()
                .any(|s| s.nodes.iter().any(|n| n == node))
        {
            return self
                .node_backend(&stackbox, node)?
                .terminal(id.into(), Some(node.into()), size, io)
                .await;
        }
        // A shell needs only the host's reservation, not the agent the stackbox was built
        // with, so a remote stackbox uses the host's current agent once that matches this coordinator.
        let current = stackbox.host_id.as_ref().and_then(|host_id| {
            lock_unpoisoned(&self.0.store)
                .state
                .hosts
                .get(host_id)?
                .host
                .agent
                .as_ref()
                .filter(|agent| agent.artifact.build_id == crate::BUILD_ID)
                .map(|agent| agent.artifact.sha256.clone())
        });
        let backend = match current {
            Some(digest) => self.agent_backend(
                stackbox
                    .host_id
                    .as_deref()
                    .context("stackbox has no host")?,
                Some(&digest),
                stackbox
                    .remote_generation
                    .as_deref()
                    .context("stackbox has no generation")?,
            )?,
            None => self.backend_for(&stackbox)?,
        };
        backend
            .terminal(id.into(), node.map(Into::into), size, io)
            .await
    }
    pub fn options(&self) -> &ManagerOptions {
        &self.0.options
    }
    pub fn state_dir(&self) -> &Path {
        &self.0.options.state_dir
    }
    pub fn agent_artifact(&self) -> Option<crate::remote::AgentArtifactInfo> {
        self.agent_artifacts().into_iter().next()
    }
    /// Loaded agents first, then the published ones for the remaining platforms.
    pub fn agent_artifacts(&self) -> Vec<crate::remote::AgentArtifactInfo> {
        let mut infos: Vec<_> = self
            .0
            .artifacts
            .values()
            .map(|artifact| artifact.info.clone())
            .collect();
        if let Ok(published) = self.0.published.read() {
            infos.extend(published.values().map(|agent| agent.info.clone()));
        }
        infos
    }
    /// Looks up this build's released agents in the release bucket, for every platform no
    /// loaded artifact of this build covers, and returns how many it found. A build that was never
    /// released has none. Hosts that need one download it on first use.
    pub async fn load_published_agents(&self) -> Result<usize> {
        let Some(url) = &self.0.options.agent_url else {
            return Ok(0);
        };
        let found: std::collections::BTreeMap<_, _> = crate::remote::artifact::fetch_published(url)
            .await?
            .into_iter()
            .filter(|(platform, _)| self.loaded_current(platform).is_none())
            .map(|(platform, agent)| (platform, Arc::new(agent)))
            .collect();
        let count = found.len();
        *self
            .0
            .published
            .write()
            .map_err(|_| anyhow!("agent mutex poisoned"))? = found;
        Ok(count)
    }
    /// Whether an agent of this build can be installed on a `platform` host.
    pub fn has_current_agent(&self, platform: &str) -> bool {
        self.loaded_current(platform).is_some() || self.published_agent(platform).is_some()
    }
    fn loaded_current(&self, platform: &str) -> Option<&Arc<crate::remote::artifact::Artifact>> {
        self.0
            .artifacts
            .get(platform)
            .filter(|artifact| artifact.info.build_id == crate::BUILD_ID)
    }
    fn published_agent(&self, platform: &str) -> Option<Arc<crate::remote::artifact::Published>> {
        self.0.published.read().ok()?.get(platform).cloned()
    }
    /// The agent for a `platform` host: a loaded one of this build, else this build's
    /// published one, downloaded into the state directory the first time. A loaded agent of
    /// another build is returned last, for the caller to refuse with the rebuild command.
    pub async fn artifact_for(
        &self,
        platform: &str,
    ) -> Result<Arc<crate::remote::artifact::Artifact>> {
        if let Some(artifact) = self.loaded_current(platform) {
            return Ok(artifact.clone());
        }
        if let Some(published) = self.published_agent(platform) {
            return published.get(&self.state_dir().join("agents")).await;
        }
        self.0.artifacts.get(platform).cloned().ok_or_else(|| {
            anyhow!(
                "no {platform} stackbox-agent is loaded and build {} published none; build it with scripts/build-agent.sh and restart the coordinator",
                crate::BUILD_ID
            )
        })
    }
    fn backend_for(&self, stackbox: &StackboxRecord) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(self.agent_for(stackbox)?))
    }
    fn agent_for(&self, stackbox: &StackboxRecord) -> Result<crate::remote::backend::AgentBackend> {
        let host_id = stackbox.host_id.as_deref().ok_or_else(|| {
            conflict("this stackbox predates host registration; it has no host to run on")
        })?;
        self.agent(
            host_id,
            stackbox.agent_sha256.as_deref(),
            stackbox
                .remote_generation
                .as_deref()
                .context("stackbox has no generation")?,
        )
    }
    fn agent_backend(
        &self,
        host_id: &str,
        digest: Option<&str>,
        generation: &str,
    ) -> Result<Arc<dyn Backend>> {
        Ok(Arc::new(self.agent(host_id, digest, generation)?))
    }
    /// The host's stackbox-agent, acting for one stackbox generation. A remote host runs the agent
    /// artifact `digest`; the local host runs this coordinator's own binary.
    fn agent(
        &self,
        host_id: &str,
        digest: Option<&str>,
        generation: &str,
    ) -> Result<crate::remote::backend::AgentBackend> {
        let store = self
            .0
            .store
            .lock()
            .map_err(|_| anyhow!("state mutex poisoned"))?;
        let stored = store
            .state
            .hosts
            .get(host_id)
            .ok_or_else(|| NotFound(format!("host '{host_id}'")))?;
        let link: Arc<dyn crate::remote::link::AgentLink> = match stored.host.kind {
            HostKind::Local => self.0.local_link.clone(),
            HostKind::Agent => Arc::new(crate::remote::hub::HubLink {
                hub: self.0.hub.clone(),
                host: host_id.into(),
            }),
            HostKind::Ssh => Arc::new(crate::remote::link::SshLink {
                host: stored.host.clone(),
                credentials: self.0.vault.unseal(
                    stored
                        .credentials
                        .as_ref()
                        .context("remote host has no credentials")?,
                    &stored.aad(),
                )?,
                digest: digest
                    .context("remote stackbox has no pinned agent")?
                    .into(),
            }),
        };
        Ok(crate::remote::backend::AgentBackend {
            link,
            coordinator_id: store.state.coordinator_id.clone(),
            generation: generation.into(),
        })
    }
    /// This machine's agent, which keeps the snapshots. Requires a registered local host.
    fn local_backend(&self) -> Result<Arc<dyn Backend>> {
        let local = self
            .0
            .store
            .lock()
            .map_err(|_| anyhow!("state mutex poisoned"))?
            .state
            .hosts
            .values()
            .find(|stored| stored.host.kind == HostKind::Local)
            .map(|stored| stored.host.id.clone())
            .ok_or_else(|| {
                conflict("register the local host under Hosts to keep snapshots on it")
            })?;
        self.agent_backend(&local, None, "")
    }
    /// Moves a stackbox off a public port block its host's agent holds for another coordinator.
    /// The agent refuses a collision anyway; asking first avoids a create that is bound to fail.
    async fn avoid_foreign_ports(&self, job: &Job, stackbox: &StackboxRecord) -> Result<()> {
        let taken = match self.backend_for(stackbox)?.public_ports().await {
            Ok(taken) => taken,
            Err(error) => {
                self.log(
                    &stackbox.id,
                    &job.id,
                    None,
                    format!("could not read the host's reserved ports: {error}\n"),
                )?;
                return Ok(());
            }
        };
        let Some(current) = stackbox.exposure.as_ref() else {
            return Ok(());
        };
        if !taken
            .iter()
            .any(|&t| blocks_overlap(t, current.port_base, PUBLIC_PORT_BLOCK))
        {
            return Ok(());
        }
        let host_id = stackbox.host_id.clone().context("stackbox has no host")?;
        let moved = self.update(|state| {
            let probe = state
                .hosts
                .get(&host_id)
                .is_some_and(|h| h.host.kind == HostKind::Local);
            let exposure = allocate_ports(
                state,
                current.host.clone(),
                current.bind,
                &host_id,
                probe,
                &taken,
            )?;
            state
                .stackboxes
                .get_mut(&stackbox.id)
                .context("stackbox missing")?
                .exposure = Some(exposure.clone());
            Ok(exposure)
        })?;
        self.log(
            &stackbox.id,
            &job.id,
            None,
            format!(
                "public ports {}.. are held on host {host_id} by another coordinator; using {}..\n",
                current.port_base, moved.port_base
            ),
        )?;
        Ok(())
    }

    /// Whether a stackbox can be created on `host_id`: its memory budget, the agent the stackbox
    /// pins there, the address its ports bind and whether it is this machine.
    fn admit_host(
        &self,
        state: &State,
        host_id: &str,
        multinode: bool,
    ) -> Result<(u64, Option<String>, IpAddr, bool)> {
        let host = &state
            .hosts
            .get(host_id)
            .ok_or_else(|| NotFound(format!("host '{host_id}'")))?
            .host;
        if !matches!(host.status, crate::remote::HostStatus::Ready) || host.active_job.is_some() {
            return Err(conflict(format!(
                "host '{host_id}' must finish preparation before creating stackboxes"
            )));
        }
        let inspection = host
            .inspection
            .as_ref()
            .context("ready host has no inspection")?;
        // A multi-node stackbox's guests run a Linux stackbox-agent for their links. Linux agents
        // give their own; this machine gives the one loaded at startup.
        if multinode {
            let ready = if host.kind == HostKind::Local {
                cfg!(target_os = "linux")
                    || std::env::var_os("STACKBOX_GUEST_AGENT").is_some()
                    || self.0.guest_agent.read().is_ok_and(|g| g.is_some())
            } else {
                inspection.os == "linux"
            };
            if !ready {
                return Err(conflict(if host.kind == HostKind::Local {
                    format!(
                        "multi-node stackboxes need a linux-{} stackbox-agent for their guests; build it with `task agent-build` and restart the coordinator",
                        crate::model::current_arch()
                    )
                } else {
                    "multi-node stackboxes run on Linux hosts and this machine's local host only"
                        .to_string()
                }));
            }
        }
        Ok(match host.kind {
            HostKind::Local => (
                self.0.options.memory_budget_mib,
                None,
                self.0.options.public_bind,
                true,
            ),
            HostKind::Agent => {
                if !self.0.hub.connected(host_id) {
                    return Err(conflict(format!(
                        "the agent of host '{host_id}' is not connected; run `stackbox agent connect` there"
                    )));
                }
                (
                    inspection.memory_total_mib * 80 / 100,
                    None,
                    IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                    false,
                )
            }
            HostKind::Ssh => {
                let agent = host.agent.as_ref().ok_or_else(|| {
                    conflict(format!(
                        "install the Stackbox execution agent on host '{host_id}' first"
                    ))
                })?;
                if !agent.artifact.supports_single_vm {
                    return Err(conflict(
                        "install the updated Stackbox execution agent to create single-VM stackboxes",
                    ));
                }
                if agent.artifact.build_id != crate::BUILD_ID {
                    return Err(conflict(format!(
                        "the agent installed on {host_id} was built from {} but this coordinator is {}; rebuild it with `task agent-build` and install the agent again",
                        agent.artifact.build_id,
                        crate::BUILD_ID
                    )));
                }
                (
                    inspection.memory_total_mib * 80 / 100,
                    Some(agent.artifact.sha256.clone()),
                    IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                    false,
                )
            }
        })
    }
    /// What each host of a stackbox that spans hosts runs, with a new uplink token per host and
    /// the key Kolla reaches the computes with. `control_host` comes first.
    fn spread(
        &self,
        id: &str,
        control_host: &str,
        plan: &Plan,
        placed: &std::collections::BTreeMap<String, Vec<String>>,
        relay: Option<(&crate::link::relay::RelaySettings, &str)>,
    ) -> Result<Vec<(String, crate::remote::protocol::Share)>> {
        // Runs under the state lock, so the settings come from the caller's state.
        let (settings, relay) = relay.context("no relay is configured")?;
        // A relay behind a proxy shows a public certificate; switches then trust public CAs.
        let ca = match settings.mode {
            crate::link::relay::RelayTlsMode::Private => self
                .0
                .relay_tls
                .read()
                .map_err(|_| anyhow!("relay lock poisoned"))?
                .as_ref()
                .context("no relay CA")?
                .ca_pem
                .clone(),
            _ => String::new(),
        };
        let (private, public) = new_ssh_key()?;
        let segments: Vec<String> = crate::stackbox::NETWORKS
            .iter()
            .map(|(_, network, _)| format!("{id}/{network}"))
            .collect();
        let elsewhere: Vec<&String> = placed.values().flatten().collect();
        let mut hosts = vec![(
            control_host.to_owned(),
            plan.nodes
                .iter()
                .filter_map(|spec| crate::stackbox::suffix(spec.role, spec.index))
                .filter(|suffix| !elsewhere.contains(&suffix))
                .collect::<Vec<_>>(),
        )];
        hosts.extend(
            placed
                .iter()
                .map(|(host, nodes)| (host.clone(), nodes.clone())),
        );
        hosts
            .into_iter()
            .map(|(host, nodes)| {
                let share = crate::remote::protocol::Share {
                    uplink: crate::link::UplinkConfig {
                        url: crate::link::relay::uplink_url(relay, id, &host)?,
                        ca: ca.clone(),
                        token: crate::link::new_token()?,
                        key: crate::link::seal::new_key()?,
                        segments: segments.clone(),
                    },
                    ssh_private_key: (host == control_host).then(|| private.clone()),
                    ssh_public_key: public.clone(),
                    nodes,
                };
                share.validate(id, plan)?;
                Ok((host, share))
            })
            .collect()
    }
    /// The next plan after one more compute VM, keeping every existing VM's spec.
    fn expand_plan(&self, plan: &Plan) -> Result<Plan> {
        let expanded = layout(&PlanRequest {
            components: plan.components.clone(),
            computes: plan.computes + 1,
            compute: plan.compute,
            // The computes join the stackbox's own release.
            release: plan.release.clone(),
            layout: None,
            gpu: plan.gpu.clone(),
            // compute-1 already exists on a stackbox with devices, so an expansion adds none.
            pci_devices: plan.pci_devices.clone(),
        })?;
        if serde_json::to_value(&expanded.nodes[..plan.nodes.len()])?
            != serde_json::to_value(&plan.nodes)?
            || expanded.computes != plan.computes + 1
        {
            bail!(
                "this stackbox's existing VM layout cannot be expanded; create a new stackbox instead"
            );
        }
        Ok(expanded)
    }
    /// A new uplink for one host of a stackbox that is gaining a compute on another host.
    fn next_uplink(
        &self,
        state: &State,
        id: &str,
        host: &str,
    ) -> Result<crate::link::UplinkConfig> {
        let settings = state
            .relay
            .as_ref()
            .context("stackboxes that span hosts need the relay; set it up under Hosts")?;
        let tunnel = lock_unpoisoned(&self.0.tunnel_url).clone();
        let url = effective_url(settings, tunnel.as_deref())
            .context("the relay's quick tunnel has no address yet; see Hosts and try again")?;
        let ca = match settings.mode {
            crate::link::relay::RelayTlsMode::Private => self
                .0
                .relay_tls
                .read()
                .map_err(|_| anyhow!("relay lock poisoned"))?
                .as_ref()
                .context("no relay CA")?
                .ca_pem
                .clone(),
            _ => String::new(),
        };
        Ok(crate::link::UplinkConfig {
            url: crate::link::relay::uplink_url(&url, id, host)?,
            ca,
            token: crate::link::new_token()?,
            key: crate::link::seal::new_key()?,
            segments: crate::stackbox::NETWORKS
                .iter()
                .map(|(_, network, _)| format!("{id}/{network}"))
                .collect(),
        })
    }
    /// Close a deleted stackbox's uplinks and drop their keys.
    fn forget_uplinks(&self, id: &str) -> Result<()> {
        self.0.relay.forget(id);
        drop_stackbox_tunnel(&self.0.stackbox_tunnels, id);
        self.update(|state| {
            state.relay_keys.remove(id);
            state.pending_shares.remove(id);
            state.relay_tokens.remove(id);
            Ok(())
        })?;
        Ok(())
    }
    /// Let the switches of a stackbox that spans hosts join its relay.
    fn authorize_uplinks(&self, stackbox: &StackboxRecord) {
        if stackbox.status == StackboxStatus::Deleted {
            self.0.relay.forget(&stackbox.id);
            return;
        }
        let Some((host, hash)) = stackbox
            .host_id
            .as_ref()
            .zip(stackbox.uplink_sha256.as_ref())
        else {
            return;
        };
        let keys = self
            .read(|state| state.relay_keys.get(&stackbox.id).cloned())
            .ok()
            .flatten()
            .unwrap_or_default();
        let hosts = std::iter::once((host.as_str(), hash.as_str())).chain(
            stackbox
                .shares
                .iter()
                .map(|share| (share.host_id.as_str(), share.uplink_sha256.as_str())),
        );
        for (host, hash) in hosts {
            match keys.get(host).context("no uplink key").and_then(|sealed| {
                self.0
                    .vault
                    .unseal::<String>(sealed, &uplink_key_aad(&stackbox.id, host))
            }) {
                Ok(key) => self.0.relay.authorize(&stackbox.id, host, hash, &key),
                Err(error) => eprintln!("relay: stackbox {} on {host}: {error:#}", stackbox.id),
            }
        }
    }
    /// The agents of the other hosts of a stackbox that spans hosts, with their shares.
    fn share_backends(
        &self,
        stackbox: &StackboxRecord,
    ) -> Result<Vec<(HostShare, Arc<dyn Backend>)>> {
        let generation = stackbox
            .remote_generation
            .as_deref()
            .context("stackbox has no generation")?;
        stackbox
            .shares
            .iter()
            .map(|share| {
                Ok((
                    share.clone(),
                    self.agent_backend(&share.host_id, share.agent_sha256.as_deref(), generation)?,
                ))
            })
            .collect()
    }
    /// The agent of the host that runs the stackbox's VM `node`.
    fn node_backend(&self, stackbox: &StackboxRecord, node: &str) -> Result<Arc<dyn Backend>> {
        match stackbox
            .shares
            .iter()
            .find(|s| s.nodes.iter().any(|n| n == node))
        {
            Some(share) => self.agent_backend(
                &share.host_id,
                share.agent_sha256.as_deref(),
                stackbox
                    .remote_generation
                    .as_deref()
                    .context("stackbox has no generation")?,
            ),
            None => self.backend_for(stackbox),
        }
    }
    /// The stackbox's VMs as all its hosts see them.
    async fn scan_stackbox(
        &self,
        stackbox: &StackboxRecord,
    ) -> Result<Vec<crate::stackbox::StackboxNode>> {
        let mut nodes = self
            .backend_for(stackbox)?
            .scan()
            .await?
            .remove(&stackbox.id)
            .unwrap_or_default();
        for (_, backend) in self.share_backends(stackbox)? {
            nodes.extend(
                backend
                    .scan()
                    .await?
                    .remove(&stackbox.id)
                    .unwrap_or_default(),
            );
        }
        if !stackbox.shares.is_empty() {
            nodes.sort_by(|a, b| a.name.cmp(&b.name));
        }
        Ok(nodes)
    }
    /// Create every host's part of a stackbox that spans hosts, each with its own share.
    async fn create_spanning(
        &self,
        job: &Job,
        stackbox: &StackboxRecord,
    ) -> Result<Vec<crate::stackbox::StackboxNode>> {
        let spread = self
            .0
            .spreads
            .lock()
            .map_err(|_| anyhow!("spread mutex poisoned"))?
            .remove(&stackbox.id)
            .context("this create lost its hosts' shares when the coordinator restarted; delete the stackbox and create it again")?;
        let plan = stackbox.plan.clone().context("stackbox has no plan")?;
        let exposure = stackbox
            .exposure
            .clone()
            .context("stackbox has no exposure")?;
        let generation = stackbox
            .remote_generation
            .as_deref()
            .context("stackbox has no generation")?;
        let creates = spread.into_iter().map(|(host, share)| {
            let (plan, exposure) = (plan.clone(), exposure.clone());
            async move {
                let digest = if Some(host.as_str()) == stackbox.host_id.as_deref() {
                    stackbox.agent_sha256.clone()
                } else {
                    stackbox
                        .shares
                        .iter()
                        .find(|s| s.host_id == host)
                        .and_then(|s| s.agent_sha256.clone())
                };
                self.log(
                    &stackbox.id,
                    &job.id,
                    None,
                    format!("creating {} on host {host}\n", share.nodes.join(", ")),
                )?;
                self.agent_backend(&host, digest.as_deref(), generation)?
                    .create_share(stackbox.id.clone(), plan, exposure, share)
                    .await
                    .with_context(|| format!("create the VMs on host {host}"))
            }
        });
        let mut nodes: Vec<_> = futures::future::try_join_all(creates)
            .await?
            .into_iter()
            .flatten()
            .collect();
        nodes.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(nodes)
    }
    /// The relay URL new stackboxes that span hosts get, once there is one.
    pub fn relay_url(&self) -> Option<String> {
        // A poisoned lock is read through, not reported as no relay: a stackbox created then would
        // skip the relay it needs. Both guarded values stay consistent when a holder panics:
        // the store publishes a change only after it is saved, and the tunnel is one assignment.
        let tunnel = lock_unpoisoned(&self.0.tunnel_url).clone();
        effective_url(&self.relay_settings()?, tunnel.as_deref())
    }
    pub fn relay_settings(&self) -> Option<crate::link::relay::RelaySettings> {
        self.0
            .store
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .state
            .relay
            .clone()
    }
    /// Listen for the switches of stackboxes that span hosts, replacing an earlier listener. A
    /// failure is reported in [`Self::relay_status`] and leaves the rest of the daemon up.
    pub async fn start_relay(&self) {
        // The stackboxes' own tunnels do not depend on the shared relay, so they come back first.
        self.restore_relay_exposures().await;
        let mut listener = self.0.relay_listener.lock().await;
        if let Some(task) = listener.task.take() {
            task.abort();
            // The socket closes only once the task has ended, so the address can be bound again.
            let _ = task.await;
        }
        listener.tunnel = None;
        *lock_unpoisoned(&self.0.tunnel_url) = None;
        listener.addr = None;
        listener.error = None;
        listener.serving = true;
        let Some(settings) = self.relay_settings() else {
            return;
        };
        let tls = self
            .0
            .relay_tls
            .read()
            .ok()
            .and_then(|tls| tls.as_ref().map(|tls| tls.server.clone()));
        let bind = settings.bind();
        match crate::link::relay::listen(self.0.relay.clone(), bind, tls).await {
            Ok((addr, task)) => {
                println!(
                    "relay listening on {}{addr} for {}",
                    if settings.mode.proxied() {
                        "http://"
                    } else {
                        "https://"
                    },
                    settings.url
                );
                listener.addr = Some(addr);
                listener.task = Some(task);
                if settings.mode.tunnel() {
                    let manager = Arc::downgrade(&self.0);
                    let on_url: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |url| {
                        let Some(inner) = manager.upgrade() else {
                            return;
                        };
                        let manager = StackboxManager(inner);
                        *lock_unpoisoned(&manager.0.tunnel_url) = Some(url.clone());
                        tokio::spawn(async move { manager.relink(&url).await });
                    });
                    listener.tunnel = Some(crate::link::cloudflared::Tunnel::start(
                        &self.0.options.state_dir,
                        format!("http://{addr}"),
                        on_url,
                    ));
                }
            }
            Err(error) => {
                eprintln!("relay: {error:#}");
                listener.error = Some(format!("{error:#}"));
            }
        }
    }
    pub async fn relay_status(&self) -> Result<RelayStatus> {
        let listener = self.0.relay_listener.lock().await;
        let ca_sha256 = self
            .0
            .relay_tls
            .read()
            .map_err(|_| anyhow!("relay lock poisoned"))?
            .as_ref()
            .map(|tls| crate::link::token_hash(&tls.ca_pem));
        let settings = self.relay_settings();
        let tunnel_url = lock_unpoisoned(&self.0.tunnel_url).clone();
        Ok(RelayStatus {
            url: settings
                .as_ref()
                .and_then(|s| effective_url(s, tunnel_url.as_deref())),
            tunnel: listener.tunnel.as_ref().map(|t| t.status()),
            bind: settings.as_ref().map(|s| s.bind().to_string()),
            settings,
            listening: listener.addr.map(|addr| addr.to_string()),
            error: listener.error.clone(),
            ca_sha256,
            spanning_stackboxes: self.spanning_stackboxes()?,
        })
    }
    /// Stackboxes that span hosts, whose switches hold the relay's URL and CA.
    fn spanning_stackboxes(&self) -> Result<Vec<String>> {
        Ok(self
            .list()?
            .into_iter()
            .filter(|f| f.status != StackboxStatus::Deleted && !f.shares.is_empty())
            .map(|f| f.id)
            .collect())
    }
    /// Change where stackboxes that span hosts join, or turn it off with `None`. The switches of
    /// existing such stackboxes keep the old URL and CA, so while any lives only the listen
    /// address may change.
    pub async fn set_relay(
        &self,
        settings: Option<crate::link::relay::RelaySettings>,
    ) -> Result<RelayStatus> {
        if let Some(settings) = &settings {
            settings
                .validate()
                .map_err(|e| bad_request(e.to_string()))?;
        }
        let current = self.relay_settings();
        let same_link = |a: &Option<crate::link::relay::RelaySettings>,
                         b: &Option<crate::link::relay::RelaySettings>| {
            a.as_ref().map(|s| (&s.url, s.mode)) == b.as_ref().map(|s| (&s.url, s.mode))
        };
        let spanning = self.spanning_stackboxes()?;
        if !spanning.is_empty() && !same_link(&current, &settings) {
            return Err(conflict(format!(
                "stackboxes that span hosts use the current relay URL and CA; delete them first: {}",
                spanning.join(", ")
            )));
        }
        let tls = match &settings {
            Some(settings) => relay_tls(&self.0.options.state_dir, settings)?,
            None => None,
        };
        self.update(|state| {
            state.relay = settings.clone();
            Ok(())
        })?;
        *self
            .0
            .relay_tls
            .write()
            .map_err(|_| anyhow!("relay lock poisoned"))? = tls;
        let (serving, running) = {
            let listener = self.0.relay_listener.lock().await;
            (
                listener.serving,
                listener.addr.is_some() && listener.error.is_none(),
            )
        };
        // Saving the settings already in place keeps the listener and its tunnel, so a quick
        // tunnel keeps its address. A listener that failed to start is tried again.
        if serving && !(running && current == settings) {
            self.start_relay().await;
        }
        self.relay_status().await
    }
    fn read<T>(&self, f: impl FnOnce(&State) -> T) -> Result<T> {
        Ok(f(&self
            .0
            .store
            .lock()
            .map_err(|_| anyhow!("state mutex poisoned"))?
            .state))
    }
    /// Check for a new cloudflared now and restart the tunnel on one.
    pub async fn update_cloudflared(&self) -> Result<RelayStatus> {
        {
            let listener = self.0.relay_listener.lock().await;
            let tunnel = listener
                .tunnel
                .as_ref()
                .ok_or_else(|| conflict("the relay runs no tunnel"))?;
            tunnel.update(&self.0.options.state_dir).await?;
        }
        self.relay_status().await
    }
    /// Point the switches of every stackbox that spans hosts at the relay's new address, as a
    /// quick tunnel gets one each start. Each keeps its token and CA.
    pub async fn relink(&self, url: &str) {
        self.relink_hosts(url, false).await
    }
    /// Retry [`Self::relink`] for the hosts whose switch is not on the relay, as one that
    /// was unreachable when a quick tunnel got its address. The reconciler calls it.
    pub async fn relink_missing(&self) {
        let url = lock_unpoisoned(&self.0.tunnel_url).clone();
        if let Some(url) = url {
            self.relink_hosts(&url, true).await
        }
    }
    async fn relink_hosts(&self, url: &str, missing_only: bool) {
        let Ok(stackboxes) = self.list() else { return };
        for stackbox in stackboxes
            .into_iter()
            .filter(|f| f.status != StackboxStatus::Deleted && !f.shares.is_empty())
        {
            let connected = self.0.relay.connected(&stackbox.id);
            for host in stackbox.hosts() {
                if missing_only && connected.iter().any(|c| c == host) {
                    continue;
                }
                let result = async {
                    let backend = if Some(host) == stackbox.host_id.as_deref() {
                        self.backend_for(&stackbox)?
                    } else {
                        self.node_backend(
                            &stackbox,
                            stackbox
                                .shares
                                .iter()
                                .find(|s| s.host_id == host)
                                .and_then(|s| s.nodes.first())
                                .context("share has no VM")?,
                        )?
                    };
                    backend
                        .relink(
                            stackbox.id.clone(),
                            crate::link::relay::uplink_url(url, &stackbox.id, host)?,
                        )
                        .await
                }
                .await;
                match result {
                    Ok(()) => eprintln!("relay: {} on {host} now joins {url}", stackbox.id),
                    Err(error) => eprintln!(
                        "relay: cannot move {} on {host} to {url}: {error:#}",
                        stackbox.id
                    ),
                }
            }
        }
    }
    pub fn relay(&self) -> Arc<crate::link::relay::Relay> {
        self.0.relay.clone()
    }
    /// Create a stackbox directly from a registered S3 bucket archive that carries a metadata
    /// file. The metadata determines the plan, architecture and GPU requirements up front;
    /// the restore job has the target host download the archive via presigned URL and boot it.
    pub async fn create_from_bucket(&self, mut request: CreateRequest) -> Result<Job> {
        request.validate()?;
        let (bucket_id, key) = match (request.bucket.take(), request.key.take()) {
            (Some(bucket), Some(key)) => (bucket, key),
            _ => return Err(bad_request("bucket and key are required")),
        };
        let (bucket, client) = self.s3_client(&bucket_id)?;
        let metadata = buckets::read_metadata(&client.interactive(), &key)
            .await
            .map_err(|e| bad_request(format!("cannot read archive metadata: {e:#}")))?
            .ok_or_else(|| {
                bad_request(format!(
                    "{key} has no metadata file; only archives with metadata can start a stackbox directly from a bucket"
                ))
            })?;
        let plan = snapshots::plan_from_metadata(&metadata)?;
        let snapshot_id = self.update(|state| {
            self.ensure_accepting()?;
            let id = snapshots::bucket_snapshot_id(state, &metadata, &bucket_id, &key);
            if !state.snapshots.contains_key(&id) {
                state.snapshots.insert(
                    id.clone(),
                    SnapshotRecord {
                        id: id.clone(),
                        status: SnapshotStatus::Ready,
                        arch: metadata.arch.clone(),
                        platform: metadata.platform.clone(),
                        host_id: None,
                        source_stackbox: metadata.source_stackbox.clone(),
                        plan: plan.clone(),
                        deployed: metadata.deployed,
                        source_exposure: Exposure {
                            host: "localhost".into(),
                            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
                            port_base: 0,
                        },
                        note: metadata.note.clone(),
                        reference: None,
                        nodes: Vec::new(),
                        template: metadata.role,
                        node: metadata.node.clone(),
                        legacy_compute_template: false,
                        release: metadata.release.clone(),
                        size_bytes: Some(metadata.size_bytes),
                        archive: Some(SnapshotArchive {
                            path: format!("s3://{}/{key}", bucket.name),
                            size_bytes: metadata.size_bytes,
                            exported_at: metadata.exported_at,
                            bucket: Some(bucket_id.clone()),
                            key: Some(key.clone()),
                            sha256: Some(metadata.sha256.clone()),
                        }),
                        transfer: None,
                        copies: Vec::new(),
                        error: None,
                        created_at: metadata.created_at,
                        updated_at: now(),
                    },
                );
            }
            Ok(id)
        })?;
        request.snapshot_id = Some(snapshot_id.clone());
        match self.create(request) {
            Ok(job) => Ok(job),
            Err(error) => {
                // Do not leave behind an unloaded bucket stub if create() rejected the request.
                let _ = self.update(|state| {
                    if state
                        .snapshots
                        .get(&snapshot_id)
                        .is_some_and(|s| s.reference.is_none() && s.copies.is_empty())
                    {
                        state.snapshots.remove(&snapshot_id);
                    }
                    Ok(())
                });
                Err(error)
            }
        }
    }

    pub fn create(&self, request: CreateRequest) -> Result<Job> {
        let mut plan = request.validate()?;
        let id = request.id.clone();
        let tunnel_url = lock_unpoisoned(&self.0.tunnel_url).clone();
        let job = self.update(|state| {
            self.ensure_accepting()?;
            if state
                .stackboxes
                .get(&id)
                .is_some_and(|f| f.status != StackboxStatus::Deleted)
            {
                return Err(conflict(format!("stackbox '{id}' already exists")));
            }
            let host_id = request.host_id.clone().ok_or_else(|| {
                bad_request("choose a host for the stackbox; register the local host or a server under Hosts first")
            })?;
            if let Some(snapshot_id) = &request.snapshot_id {
                let snapshot = snapshots::restorable(state, snapshot_id, &host_id)?;
                plan = snapshot.plan.clone();
                if !request.pci_devices.is_empty() {
                    if plan.computes == 0 {
                        return Err(bad_request(format!(
                            "PCI passthrough needs compute-1, and snapshot '{snapshot_id}' holds no compute VM (it is an all-in-one or control-only snapshot); restore a multi-node snapshot instead"
                        )));
                    }
                    plan.pci_devices = crate::model::normalize_pci_devices(&request.pci_devices)
                        .map_err(|e| bad_request(e.to_string()))?;
                }
    // A host other than the original's gets a copy when the restore starts, which
    // needs the original unless the host has a copy or the snapshot has a bucket archive.
    let has_bucket_archive = snapshot.archive.as_ref().is_some_and(|a| {
        a.bucket.as_ref().is_some_and(|b| state.buckets.contains_key(b))
            && a.key.is_some()
            && a.sha256.is_some()
    });
    let origin = transfers::origin_host(state, snapshot);
    if origin.as_deref() != Some(host_id.as_str()) {
        transfers::copyable(snapshot)?;
        if origin.is_none()
            && !has_bucket_archive
            && !snapshot.copies.iter().any(|c| c.host_id == host_id)
        {
            return Err(transfers::origin_missing(snapshot));
        }
    }
            }
            // Computes placed on the control VM's host need no share of their own.
            let mut placed: std::collections::BTreeMap<String, Vec<String>> = Default::default();
            for (node, host) in &request.placement {
                if *host != host_id {
                    placed.entry(host.clone()).or_default().push(node.clone());
                }
            }
            let (budget, agent_sha256, bind, local) = self.admit_host(state, &host_id, plan.multinode())?;
            let mut hosts = vec![(host_id.clone(), budget, agent_sha256.clone())];
            // The mtty device is the guest kernel's, so every host that runs a compute must
            // have booted stackbox's kernel in its verification VM. Preparation installs that
            // kernel on local, SSH and dial-in hosts alike; each host's stored inspection is
            // the evidence, and no host is judged by this coordinator's own kernel.
            if plan
                .gpu
                .as_ref()
                .is_some_and(|gpu| gpu.mode == GpuMode::Mtty)
            {
                let mut compute_hosts: Vec<&str> = placed.keys().map(String::as_str).collect();
                if placed.values().map(Vec::len).sum::<usize>() < usize::from(plan.computes) {
                    compute_hosts.push(host_id.as_str());
                }
                for host in compute_hosts {
                    ensure_mtty_host(state, host)?;
                }
            }
            // Passed-through devices belong to compute-1, on whichever host runs it.
            if !plan.pci_devices.is_empty() {
                let compute_host = request
                    .placement
                    .get("compute-1")
                    .map_or(host_id.as_str(), String::as_str);
                ensure_pci_host(state, compute_host, &plan.pci_devices)?;
            }
            let mut relay_url = None;
            if !placed.is_empty() {
                let relay = state.relay.as_ref().ok_or_else(|| {
                    conflict("stackboxes that span hosts need the relay; set it up under Hosts")
                })?;
                let url = effective_url(relay, tunnel_url.as_deref()).ok_or_else(|| {
                    conflict("the relay's quick tunnel has no address yet; see Hosts and try again")
                })?;
                crate::link::relay::uplink_url(&url, &id, &host_id)
                    .map_err(|e| bad_request(e.to_string()))?;
                relay_url = Some(url);
                for host in placed.keys() {
                    let (budget, sha, _, _) = self.admit_host(state, host, true)?;
                    hosts.push((host.clone(), budget, sha));
                }
            }
            let spread = (!placed.is_empty())
                .then(|| {
                    self.spread(&id, &host_id, &plan, &placed, state.relay.as_ref().zip(relay_url.as_deref()))
                })
                .transpose()?;
            let shares: Vec<HostShare> = spread
                .iter()
                .flatten()
                .skip(1)
                .zip(&hosts[1..])
                .map(|((host, share), (_, _, sha))| HostShare {
                    host_id: host.clone(),
                    agent_sha256: sha.clone(),
                    nodes: share.nodes.clone(),
                    uplink_sha256: crate::link::token_hash(&share.uplink.token),
                })
                .collect();
            let uplink_sha256 = spread
                .as_ref()
                .map(|spread| crate::link::token_hash(&spread[0].1.uplink.token));
            for (host, budget, _) in &hosts {
                let reserved: u64 = state
                    .stackboxes
                    .values()
                    .filter(|f| f.status != StackboxStatus::Deleted)
                    .map(|f| f.memory_on(host))
                    .sum();
                let requested = if shares.is_empty() {
                    plan.memory_mib
                } else {
                    crate::model::memory_on(&plan, Some(&host_id), &shares, host)
                };
                if reserved.saturating_add(requested) > *budget {
                    return Err(conflict(format!(
                        "memory budget of host '{host}' exceeded: {reserved} MiB reserved + {requested} MiB requested > {budget} MiB"
                    )));
                }
            }
            let exposure = allocate_ports(state, request.external_host, bind, &host_id, local, &[])?;
            let remote_generation = Some(uuid::Uuid::new_v4().to_string());
            let mut job = new_job(&id, if request.snapshot_id.is_some() { JobKind::Restore } else { JobKind::Create });
            job.snapshot_id = request.snapshot_id.clone();
            state.stackboxes.insert(
                id.clone(),
                StackboxRecord {
                    id: id.clone(),
                    host_id: Some(host_id),
                    agent_sha256,
                    remote_generation,
                    observation_error: None,
                    last_seen_at: None,
                    status: StackboxStatus::Creating,
                    plan: Some(plan),
                    exposure: Some(exposure),
                    owner: request.owner,
                    expires_at: request.expires_at,
                    nodes: vec![],
                    phase: None,
                    step: None,
                    error: None,
                    active_job: Some(job.id.clone()),
                    created_at: now(),
                    updated_at: now(),
                    snapshot_id: request.snapshot_id,
                    resume: None,
                    faults: Default::default(),
                    gpu_loads: Default::default(),
                    shares,
                    uplink_sha256,
                },
            );
            state.jobs.insert(job.id.clone(), job.clone());
            if let Some(spread) = &spread {
                let mut keys = std::collections::BTreeMap::new();
                for (host, share) in spread {
                    keys.insert(host.clone(), self.0.vault.seal(&share.uplink.key, &uplink_key_aad(&id, host))?);
                }
                state.relay_keys.insert(id.clone(), keys);
            }
            if let Some(spread) = spread {
                self.0.spreads.lock().map_err(|_| anyhow!("spread mutex poisoned"))?.insert(id.clone(), spread);
            }
            Ok(job)
        })?;
        if let Ok(stackbox) = self.get(&id) {
            self.authorize_uplinks(&stackbox);
        }
        self.spawn(job.clone(), None);
        Ok(job)
    }
    pub fn deploy(&self, id: &str, request: DeployRequest) -> Result<Job> {
        let job = self.update(|state| {
            self.ensure_accepting()?;
            let stackbox = state
                .stackboxes
                .get_mut(id)
                .ok_or_else(|| NotFound(format!("stackbox '{id}'")))?;
            ensure_idle(stackbox)?;
            if stackbox
                .host_id
                .as_ref()
                .and_then(|id| state.hosts.get(id))
                .is_some_and(|h| h.host.active_job.is_some())
            {
                return Err(conflict("host preparation is running"));
            }
            if !matches!(
                stackbox.status,
                StackboxStatus::Created | StackboxStatus::Ready | StackboxStatus::Failed
            ) {
                return Err(conflict("stackbox must be created before deploying"));
            }
            let layout = stackbox.plan.as_ref().map(|plan| crate::stackbox::layout(&plan.nodes));
            if !matches!(layout, Some(Ok(_))) {
                return Err(conflict("legacy multi-node stackboxes cannot be deployed; keep or delete this stackbox and create a new stackbox"));
            }
            // A stackbox restored from a control template has its Kolla configuration already;
            // a full deploy would verify Nova on computes it does not have. A stackbox created
            // clean as a control VM alone still has to install OpenStack on it.
            if stackbox.snapshot_id.is_some()
                && stackbox
                    .plan
                    .as_ref()
                    .is_some_and(|plan| plan.multinode() && plan.computes == 0)
            {
                return Err(conflict("this stackbox has no compute VM yet; add one instead of deploying it again"));
            }
            let expected = stackbox.plan.as_ref().map_or(1, |plan| plan.nodes.len());
            if stackbox.nodes.len() != expected || stackbox.nodes.iter().any(|n| n.status != "running") {
                return Err(conflict(format!(
                    "all {expected} stackbox nodes must be running before deploying"
                )));
            }
            // A remote stackbox keeps the agent it was created with. Move it to the host's current
            // agent once that agent matches this coordinator, so reinstalling the agent also
            // repairs existing stackboxes.
            let mut repinned = None;
            if let Some(host_id) = stackbox.host_id.clone()
                && let Some(stored) = state.hosts.get(&host_id)
                && let Some(agent) = &stored.host.agent
                && stackbox.agent_sha256.as_deref() != Some(agent.artifact.sha256.as_str())
            {
                if agent.artifact.build_id != crate::BUILD_ID {
                    return Err(conflict(format!(
                        "the agent installed on {host_id} was built from {} but this coordinator is {}; reinstall it from Hosts first",
                        agent.artifact.build_id, crate::BUILD_ID
                    )));
                }
                repinned = Some(agent.artifact.sha256.clone());
                stackbox.agent_sha256 = repinned.clone();
            }
            let mut job = new_job(id, JobKind::Deploy);
            job.phase = Some(request.from);
            stackbox.status = StackboxStatus::Deploying;
            stackbox.active_job = Some(job.id.clone());
            stackbox.error = None;
            stackbox.phase = Some(request.from);
            stackbox.updated_at = now();
            state.jobs.insert(job.id.clone(), job.clone());
            Ok((job, repinned))
        })?;
        let (job, repinned) = job;
        if let Some(digest) = repinned {
            self.log(
                &job.stackbox_id,
                &job.id,
                None,
                format!(
                    "agent: using the host's current agent {}
",
                    &digest[..12]
                ),
            )?;
        }
        self.spawn(job.clone(), Some(request));
        Ok(job)
    }
    /// Add the next compute VM to a deployed multi-node stackbox. The VM runs on `host_id`, or
    /// on the stackbox's primary host when it is omitted. A remote host joins the stackbox's link
    /// segments through the coordinator's relay.
    pub fn add_compute(&self, id: &str, request: AddComputeRequest) -> Result<Job> {
        let tunnel_url = lock_unpoisoned(&self.0.tunnel_url).clone();
        let job = self.update(|state| {
            self.ensure_accepting()?;
            let stackbox = state
                .stackboxes
                .get(id)
                .ok_or_else(|| NotFound(format!("stackbox '{id}'")))?;
            ensure_idle(stackbox)?;
            let plan = stackbox
                .plan
                .as_ref()
                .ok_or_else(|| conflict("stackbox has no plan to expand"))?
                .clone();
            if !plan.multinode() {
                return Err(conflict(
                    "an all-in-one stackbox has no control VM to add a compute to; create a multi-node stackbox instead",
                ));
            }
            if plan.computes >= crate::stackbox::MAX_COMPUTES {
                return Err(conflict(format!(
                    "a stackbox has at most {} compute VMs",
                    crate::stackbox::MAX_COMPUTES
                )));
            }
            let previous = state
                .jobs
                .values()
                .filter(|job| {
                    job.stackbox_id == id
                        && job.kind == JobKind::Expand
                        && matches!(job.status, JobStatus::Failed | JobStatus::Interrupted)
                })
                .max_by_key(|job| job.created_at)
                .cloned();
            // A failed expansion leaves its new VM running on the host, and the inventory then
            // differs from the plan, which marks the stackbox broken. Both mean the same attempt can
            // go on from where it stopped.
            let resuming = matches!(stackbox.status, StackboxStatus::Failed | StackboxStatus::Broken)
                && previous.is_some();
            // Devices go to compute-1 only, so they can be asked for only while the stackbox has
            // no compute. A retried expansion keeps the devices its first attempt stored.
            let requested_pci = match &request.pci_devices {
                devices if devices.is_empty() => Vec::new(),
                devices => crate::model::normalize_pci_devices(devices)
                    .map_err(|e| bad_request(e.to_string()))?,
            };
            if !requested_pci.is_empty() {
                if plan.computes != 0 {
                    return Err(bad_request(
                        "PCI passthrough goes to compute-1 only, and this stackbox already has its compute-1; add the devices when the stackbox has no compute yet",
                    ));
                }
                if (resuming || !plan.pci_devices.is_empty()) && plan.pci_devices != requested_pci {
                    return Err(bad_request(format!(
                        "this stackbox's compute-1 passes {} through; retry it with the same devices or none",
                        plan.pci_devices.join(", ")
                    )));
                }
            }
            let (target_host, target_node) = if resuming {
                let previous = previous.as_ref().ok_or_else(|| {
                    conflict(
                        "this stackbox failed before a compute was added; deploy it or delete it first",
                    )
                })?;
                // The VM may already exist, booted the way the failed attempt chose.
                if previous.snapshot_id != request.from_snapshot {
                    return Err(conflict(match &previous.snapshot_id {
                        Some(snapshot) => format!(
                            "retry the failed expansion from compute template '{snapshot}', as it started"
                        ),
                        None => "retry the failed expansion as a clean install, as it started".into(),
                    }));
                }
                (
                    previous
                        .target_host
                        .clone()
                        .context("the failed expansion has no host")?,
                    previous
                        .target_node
                        .clone()
                        .context("the failed expansion has no VM")?,
                )
            } else {
                if stackbox.status != StackboxStatus::Ready {
                    return Err(conflict(
                        "deploy the stackbox before adding a compute VM to it",
                    ));
                }
                if stackbox.nodes.len() != plan.nodes.len()
                    || stackbox.nodes.iter().any(|node| node.status != "running")
                {
                    return Err(conflict(
                        "all of the stackbox's VMs must be running before adding a compute",
                    ));
                }
                let host = request
                    .host_id
                    .clone()
                    .or_else(|| stackbox.host_id.clone())
                    .context("choose a host for the new compute")?;
                validate_id(&host).map_err(|error| bad_request(error.to_string()))?;
                (host, format!("compute-{}", plan.computes + 1))
            };
            let expected = format!("compute-{}", plan.computes + 1);
            if target_node != expected {
                return Err(conflict(format!(
                    "the next compute is {expected}, not {target_node}; delete the stackbox or finish its deployment first"
                )));
            }
            // The new compute boots its own host's kernel, so that host's inspection decides
            // whether it can bind the stackbox plan's mtty device.
            if plan
                .gpu
                .as_ref()
                .is_some_and(|gpu| gpu.mode == GpuMode::Mtty)
            {
                ensure_mtty_host(state, &target_host)?;
            }
            // The devices go on the stackbox's plan, so the expansion and the coordinator's device
            // ownership (see `ensure_pci_host`) both see them.
            let pci_devices = if requested_pci.is_empty() {
                plan.pci_devices.clone()
            } else {
                if plan.pci_devices.is_empty() {
                    ensure_pci_host(state, &target_host, &requested_pci)?;
                }
                requested_pci.clone()
            };
            let mut plan = plan;
            plan.pci_devices = pci_devices.clone();
            let new_plan = self
                .expand_plan(&plan)
                .map_err(|error| conflict(error.to_string()))?;
            let new_spec = new_plan
                .nodes
                .last()
                .context("the expanded plan has no new compute")?;
            let primary = stackbox
                .host_id
                .clone()
                .ok_or_else(|| conflict("stackbox has no primary host"))?;
            // Each VM pulls Kolla images of its own architecture, so a compute may run on a host
            // of another architecture than the control VM's, as long as the stackbox's release
            // publishes images for it.
            match transfers::host_arch(state, &target_host) {
                Some(target) => {
                    let release = plan
                        .release
                        .as_deref()
                        .unwrap_or(crate::kolla::OPENSTACK_RELEASE);
                    if !crate::kolla::releases::available_on(release, &target) {
                        return Err(conflict(format!(
                            "host '{target_host}' is {target}, but OpenStack {release} publishes Kolla images only for {}; add the compute on another host",
                            crate::kolla::releases::arches(release).join("/")
                        )));
                    }
                }
                None if target_host != primary => {
                    return Err(conflict(format!(
                        "host '{target_host}' has not been checked yet, so its CPU architecture is unknown; check it from Hosts first"
                    )));
                }
                None => {}
            }
            let (budget, _, _, _) = self.admit_host(state, &target_host, true)?;
            if let Some(snapshot) = &request.from_snapshot {
                // A host other than the local one gets a copy when the expansion starts.
                transfers::copyable(snapshots::compute_template(state, snapshot, stackbox, &target_host)?)?;
            }
            let reserved: u64 = state
                .stackboxes
                .values()
                .filter(|other| other.status != StackboxStatus::Deleted)
                .map(|other| other.memory_on(&target_host))
                .sum();
            let added = u64::from(new_spec.memory_mib);
            if reserved.saturating_add(added) > budget {
                return Err(conflict(format!(
                    "memory budget of host '{target_host}' exceeded: {reserved} MiB reserved + {added} MiB requested > {budget} MiB"
                )));
            }
            if target_host != primary {
                let relay = state
                    .relay
                    .as_ref()
                    .context("a compute on another host needs the relay; set it up under Hosts")?;
                effective_url(relay, tunnel_url.as_deref()).context(
                    "the relay's quick tunnel has no address yet; see Hosts and try again",
                )?;
            }
            // Move the stackbox to the hosts' current agents when they match this build, as
            // deploy does, so an upgraded host can run the expansion protocol.
            let mut repin_primary = None;
            if let Some(agent) = stackbox
                .host_id
                .as_ref()
                .and_then(|host| state.hosts.get(host))
                .and_then(|host| host.host.agent.as_ref())
            {
                if agent.artifact.build_id != crate::BUILD_ID {
                    return Err(conflict(format!(
                        "the agent installed on {} was built from {} but this coordinator is {}; reinstall it from Hosts first",
                        stackbox.host_id.as_deref().unwrap_or_default(),
                        agent.artifact.build_id,
                        crate::BUILD_ID
                    )));
                }
                if stackbox.agent_sha256.as_deref() != Some(agent.artifact.sha256.as_str()) {
                    repin_primary = Some(agent.artifact.sha256.clone());
                }
            }
            let mut repin_shares = Vec::new();
            for share in &stackbox.shares {
                if let Some(agent) = state
                    .hosts
                    .get(&share.host_id)
                    .and_then(|host| host.host.agent.as_ref())
                {
                    if agent.artifact.build_id != crate::BUILD_ID {
                        return Err(conflict(format!(
                            "the agent installed on {} was built from {} but this coordinator is {}; reinstall it from Hosts first",
                            share.host_id, agent.artifact.build_id, crate::BUILD_ID
                        )));
                    }
                    if share.agent_sha256.as_deref() != Some(agent.artifact.sha256.as_str()) {
                        repin_shares.push((share.host_id.clone(), agent.artifact.sha256.clone()));
                    }
                }
            }
            let mut job = new_job(id, JobKind::Expand);
            job.snapshot_id = request.from_snapshot.clone();
            job.target_host = Some(target_host);
            job.target_node = Some(target_node);
            job.phase = Some(crate::kolla::Phase::Prepare);
            let stackbox = state.stackboxes.get_mut(id).context("stackbox disappeared")?;
            if let Some(sha256) = repin_primary {
                stackbox.agent_sha256 = Some(sha256);
            }
            for (host, sha256) in repin_shares {
                if let Some(share) = stackbox.shares.iter_mut().find(|share| share.host_id == host) {
                    share.agent_sha256 = Some(sha256);
                }
            }
            stackbox.status = StackboxStatus::Deploying;
            if let Some(stored) = stackbox.plan.as_mut() {
                stored.pci_devices = pci_devices.clone();
            }
            stackbox.active_job = Some(job.id.clone());
            stackbox.phase = Some(crate::kolla::Phase::Prepare);
            stackbox.step = Some(format!("{} 추가", job.target_node.as_deref().unwrap_or("compute")));
            stackbox.error = None;
            stackbox.updated_at = now();
            state.jobs.insert(job.id.clone(), job.clone());
            Ok(job)
        })?;
        self.spawn(job.clone(), None);
        Ok(job)
    }

    /// Re-check a stackbox whose VM started from disk (or was restarted) without deploying again.
    pub fn settle(&self, id: &str) -> Result<Job> {
        let job = self.update(|state| {
            self.ensure_accepting()?;
            let stackbox = state
                .stackboxes
                .get_mut(id)
                .ok_or_else(|| NotFound(format!("stackbox '{id}'")))?;
            ensure_idle(stackbox)?;
            if stackbox
                .host_id
                .as_ref()
                .and_then(|id| state.hosts.get(id))
                .is_some_and(|h| h.host.active_job.is_some())
            {
                return Err(conflict("host preparation is running"));
            }
            // Only a stackbox that was deployed has services to wait for.
            if !matches!(
                stackbox.status,
                StackboxStatus::Ready | StackboxStatus::Created | StackboxStatus::Broken | StackboxStatus::Settling
            ) {
                return Err(conflict(
                    "stackbox must be deployed (or restored from a deployed snapshot) to check its services",
                ));
            }
            let deployed = state.jobs.values().any(|j| {
                j.stackbox_id == id
                    && j.kind == JobKind::Deploy
                    && j.status == JobStatus::Succeeded
            }) || stackbox
                .snapshot_id
                .as_ref()
                .and_then(|snapshot| state.snapshots.get(snapshot))
                .is_some_and(|snapshot| snapshot.deployed);
            if !deployed {
                return Err(conflict(
                    "stackbox has no successful deployment; deploy it before checking its services",
                ));
            }
            if stackbox
                .plan
                .as_ref()
                .is_none_or(|plan| plan.nodes.len() != 1)
            {
                return Err(conflict("stackboxes imported from older versions cannot be checked"));
            }
            if stackbox.nodes.len() != 1 || stackbox.nodes[0].status != "running" {
                return Err(conflict("the stackbox's VM must be running to check its services"));
            }
            let mut job = new_job(id, JobKind::Settle);
            job.phase = Some(crate::kolla::Phase::Verify);
            stackbox.status = StackboxStatus::Settling;
            stackbox.active_job = Some(job.id.clone());
            stackbox.error = None;
            stackbox.phase = Some(crate::kolla::Phase::Verify);
            stackbox.updated_at = now();
            state.jobs.insert(job.id.clone(), job.clone());
            Ok(job)
        })?;
        self.spawn(job.clone(), None);
        Ok(job)
    }
    pub fn delete(&self, id: &str) -> Result<Job> {
        self.delete_stackbox(id, false, false)
    }
    /// Removes the stackbox's record without asking its host, for a host that is gone or
    /// unreachable. A VM it left on the host stays until the host is purged.
    pub fn forget(&self, id: &str) -> Result<Job> {
        self.delete_stackbox(id, false, true)
    }

    /// `own_host_job` lets a purge delete the stackboxes of the host whose job it already holds.
    pub(crate) fn delete_stackbox(
        &self,
        id: &str,
        own_host_job: bool,
        forget: bool,
    ) -> Result<Job> {
        let job = self.update(|state| {
            self.ensure_accepting()?;
            let stackbox = state
                .stackboxes
                .get_mut(id)
                .ok_or_else(|| NotFound(format!("stackbox '{id}'")))?;
            ensure_idle(stackbox)?;
            if !own_host_job
                && stackbox
                    .host_id
                    .as_ref()
                    .and_then(|id| state.hosts.get(id))
                    .is_some_and(|h| h.host.active_job.is_some())
            {
                return Err(conflict("host preparation is running"));
            }
            if stackbox.status == StackboxStatus::Deleted {
                return Err(conflict("stackbox is already deleted"));
            }
            let mut job = new_job(id, JobKind::Delete);
            job.forget = forget;
            stackbox.status = StackboxStatus::Deleting;
            stackbox.active_job = Some(job.id.clone());
            stackbox.error = None;
            stackbox.updated_at = now();
            state.jobs.insert(job.id.clone(), job.clone());
            Ok(job)
        })?;
        self.spawn(job.clone(), None);
        Ok(job)
    }
    fn ensure_accepting(&self) -> Result<()> {
        if !self.0.accepting.load(Ordering::SeqCst) {
            bail!(Conflict("daemon is shutting down".into()));
        }
        Ok(())
    }
    fn spawn(&self, job: Job, request: Option<DeployRequest>) {
        let manager = self.clone();
        tokio::spawn(async move {
            // Catch task panics too, so the durable job never remains Running indefinitely.
            use futures::FutureExt;
            let result = std::panic::AssertUnwindSafe(manager.execute(&job, request))
                .catch_unwind()
                .await
                .unwrap_or_else(|_| Err(anyhow!("job panicked")));
            // Refresh partial VM results even if creation or deletion failed. A forgotten
            // stackbox's host is not asked; it may be the reason the stackbox is being forgotten.
            if !job.forget
                && let Ok(stackbox) = manager.get(&job.stackbox_id)
                && let Ok(nodes) = manager.scan_stackbox(&stackbox).await
                && let Err(error) = manager.update(|state| {
                    state
                        .stackboxes
                        .get_mut(&job.stackbox_id)
                        .context("stackbox missing")?
                        .nodes = nodes;
                    Ok(())
                })
            {
                eprintln!("cannot refresh job inventory: {error:#}");
            }
            if let Err(error) = manager.finish(&job, result) {
                eprintln!("cannot persist completion of {}: {error:#}", job.id);
            }
        });
    }
    async fn execute(&self, job: &Job, request: Option<DeployRequest>) -> Result<()> {
        let _permit = match job.kind {
            JobKind::Create | JobKind::Restore => Some(self.0.create_gate.acquire().await?),
            JobKind::Deploy | JobKind::Expand => Some(self.0.deploy_gate.acquire().await?),
            JobKind::Snapshot => Some(self.0.snapshot_gate.acquire().await?),
            JobKind::Settle => Some(self.0.deploy_gate.acquire().await?),
            JobKind::Delete | JobKind::Assemble => None,
        };
        self.update(|state| {
            let j = state.jobs.get_mut(&job.id).context("job missing")?;
            j.status = JobStatus::Running;
            j.started_at.get_or_insert_with(now);
            Ok(())
        })?;
        if job.remote_job_id.is_none() {
            self.log(
                &job.stackbox_id,
                &job.id,
                None,
                format!("{:?} started", job.kind),
            )?;
        }
        let stackbox = self.get(&job.stackbox_id)?;
        match job.kind {
            JobKind::Create => {
                // An SSH host's inspection may be old by now; look at the host again first.
                if let Some(host_id) = &stackbox.host_id
                    && self.refresh_ssh_inspection(host_id, 300).await?
                {
                    self.log(&stackbox.id, &job.id, None, format!("re-inspected host {host_id} over SSH\n"))?;
                }
                self.avoid_foreign_ports(job, &stackbox).await?;
                let stackbox = self.get(&job.stackbox_id)?;
                let nodes = if stackbox.shares.is_empty() {
                    self.backend_for(&stackbox)?
                        .create(
                            stackbox.id.clone(),
                            stackbox.plan.context("stackbox has no plan")?,
                            stackbox.exposure.context("stackbox has no exposure")?,
                        )
                        .await?
                } else {
                    self.create_spanning(job, &stackbox).await?
                };
                self.update(|state| {
                    state
                        .stackboxes
                        .get_mut(&job.stackbox_id)
                        .context("stackbox missing")?
                        .nodes = nodes;
                    Ok(())
                })?;
            }
            JobKind::Deploy => {
                let from = request.unwrap_or_default().from;
                // A followed host-side job got past preparing the other hosts already.
                if from <= crate::kolla::Phase::Prepare && job.remote_job_id.is_none() {
                    for (share, backend) in self.share_backends(&stackbox)? {
                        self.log(&stackbox.id, &job.id, None, format!("preparing {} on host {}\n", share.nodes.join(", "), share.host_id))?;
                        backend
                            .prepare(
                                stackbox.id.clone(),
                                stackbox_components(&stackbox),
                                stackbox_release(&stackbox),
                                String::new(),
                            )
                            .await
                            .with_context(|| format!("prepare the VMs on host {}", share.host_id))?;
                    }
                }
                self.deploy_job(job, &stackbox, from).await?
            }
            JobKind::Delete if job.forget => {
                self.forget_uplinks(&stackbox.id)?;
                self.log(
                &stackbox.id,
                &job.id,
                None,
                format!(
                    "removing this stackbox's record only; a VM it left on host {} stays until the host is purged\n",
                    stackbox.hosts().join(", ")
                ),
            )?
            }
            // A stackbox from before host registration has no agent to remove its VM; drop the record.
            JobKind::Delete if stackbox.host_id.is_none() => self.log(
                &stackbox.id,
                &job.id,
                None,
                "this stackbox has no host; removing its record only (delete any leftover VM with msb)\n"
                    .into(),
            )?,
            JobKind::Delete => {
                // Each host removes its part; the stackbox is gone once every host has.
                let mut failed = Vec::new();
                if let Err(error) = self.backend_for(&stackbox)?.delete(stackbox.id.clone()).await {
                    failed.push(format!("{}: {error:#}", stackbox.host_id.as_deref().unwrap_or_default()));
                }
                for (share, backend) in self.share_backends(&stackbox)? {
                    if let Err(error) = backend.delete(stackbox.id.clone()).await {
                        failed.push(format!("{}: {error:#}", share.host_id));
                    }
                }
                if !failed.is_empty() {
                    bail!("{}", failed.join("; "));
                }
                self.forget_uplinks(&stackbox.id)?;
            }
            JobKind::Expand => self.expand_job(job, &stackbox).await?,
            JobKind::Settle => {
                let components = stackbox_components(&stackbox);
                let backend = self.backend_for(&stackbox)?;
                // A restore from a control template may have stopped before its copy forgot
                // the source stackbox's computes; doing it again changes nothing once it has.
                let template = stackbox
                    .snapshot_id
                    .as_ref()
                    .and_then(|id| self.snapshot(id).ok())
                    .and_then(|snapshot| snapshot.template);
                if template == Some(crate::model::TemplateRole::Control)
                    && stackbox.plan.as_ref().is_some_and(|plan| plan.computes == 0)
                {
                    backend
                        .forget_computes(
                            stackbox.id.clone(),
                            components.clone(),
                            self.event_sink(job, None),
                        )
                        .await?;
                }
                let (gpu, compute_hosts) = stackbox
                    .plan
                    .as_ref()
                    .map_or((None, Vec::new()), |plan| {
                        (plan.gpu.clone(), plan.compute_hosts())
                    });
                backend
                    .settle(
                        stackbox.id,
                        None,
                        components,
                        gpu,
                        compute_hosts,
                        self.event_sink(job, None),
                    )
                    .await?;
            }
            JobKind::Snapshot => self.freeze_job(job, stackbox).await?,
            JobKind::Restore => self.restore_job(job, stackbox).await?,
            JobKind::Assemble => bail!("an assemble job runs its steps as jobs of their own"),
        }
        Ok(())
    }
    /// Add one compute VM to a deployed stackbox, then deploy it with Kolla. The stackbox's plan is
    /// committed only after Kolla accepts the new compute, so a failure leaves the previous
    /// plan and the same expansion can be retried.
    async fn expand_job(&self, job: &Job, stackbox: &StackboxRecord) -> Result<()> {
        let id = stackbox.id.clone();
        let old_plan = stackbox.plan.clone().context("stackbox has no plan")?;
        let plan = self.expand_plan(&old_plan)?;
        let target_host = job.target_host.clone().context("expansion has no host")?;
        let target_node = job.target_node.clone().context("expansion has no VM")?;
        let index: u8 = target_node
            .strip_prefix("compute-")
            .and_then(|index| index.parse().ok())
            .context("expansion VM is not a compute")?;
        let primary = stackbox
            .host_id
            .clone()
            .context("stackbox has no primary host")?;
        let generation = stackbox
            .remote_generation
            .clone()
            .context("stackbox has no generation")?;
        let exposure = stackbox
            .exposure
            .clone()
            .context("stackbox has no exposure")?;
        let components = stackbox_components(stackbox);
        // The host checked when the expansion was accepted may have been prepared again
        // since; the new compute still boots that host's own kernel, not this coordinator's.
        if old_plan
            .gpu
            .as_ref()
            .is_some_and(|gpu| gpu.mode == GpuMode::Mtty)
        {
            self.read(|state| ensure_mtty_host(state, &target_host))??;
        }
        // A compute template is checked again: it may have changed since the job was accepted.
        let source = match &job.snapshot_id {
            Some(snapshot) => {
                self.read(|state| {
                    snapshots::compute_template(state, snapshot, stackbox, &target_host).map(|_| ())
                })??;
                // The template boots on the new compute's host, which may need a copy first.
                Some(
                    self.ensure_snapshot_on_host(
                        snapshot,
                        &target_host,
                        Some(self.event_sink(job, None)),
                    )
                    .await?,
                )
            }
            None => None,
        };
        let from_template = source.is_some();
        if let Some(snapshot) = &job.snapshot_id {
            self.log(
                &id,
                &job.id,
                Some(crate::kolla::Phase::Prepare),
                format!("booting {target_node} from compute template {snapshot}\n"),
            )?;
        }
        let primary_backend = self.backend_for(stackbox)?;
        let mut shares = stackbox.shares.clone();
        let target_share = shares
            .iter()
            .find(|share| share.host_id == target_host)
            .cloned();
        let keys = if target_host != primary {
            Some(primary_backend.ssh_keys(id.clone()).await?)
        } else {
            None
        };
        if target_host != primary && target_share.is_none() {
            // A new remote host: create its one-node share and start its switch on the relay.
            let public_key = keys
                .as_ref()
                .context("a remote compute needs the control VM's SSH key")?
                .0
                .clone();
            let pending = self.read(|state| {
                state
                    .pending_shares
                    .get(&id)
                    .and_then(|hosts| hosts.get(&target_host))
                    .cloned()
            })?;
            let share = match pending {
                Some(sealed) => self
                    .0
                    .vault
                    .unseal(&sealed, &expansion_share_aad(&id, &target_host))?,
                None => {
                    let share = crate::remote::protocol::Share {
                        nodes: vec![target_node.clone()],
                        uplink: self.read(|state| self.next_uplink(state, &id, &target_host))??,
                        ssh_public_key: public_key,
                        ssh_private_key: None,
                    };
                    let sealed = self
                        .0
                        .vault
                        .seal(&share, &expansion_share_aad(&id, &target_host))?;
                    self.update(|state| {
                        state
                            .pending_shares
                            .entry(id.clone())
                            .or_default()
                            .insert(target_host.clone(), sealed);
                        Ok(())
                    })?;
                    share
                }
            };
            let uplink = share.uplink.clone();
            let (_, agent_sha256, _, _) =
                self.read(|state| self.admit_host(state, &target_host, true))??;
            let backend = self.agent_backend(&target_host, agent_sha256.as_deref(), &generation)?;
            self.log(
                &id,
                &job.id,
                Some(crate::kolla::Phase::Prepare),
                format!("creating {target_node} on host {target_host}\n"),
            )?;
            let nodes = match &source {
                Some(source) => {
                    backend
                        .create_share_from(
                            id.clone(),
                            plan.clone(),
                            exposure.clone(),
                            share,
                            source.clone(),
                        )
                        .await?
                }
                None => {
                    backend
                        .create_share(id.clone(), plan.clone(), exposure.clone(), share)
                        .await?
                }
            };
            self.log(
                &id,
                &job.id,
                Some(crate::kolla::Phase::Prepare),
                format!(
                    "created {} on host {target_host}\n",
                    nodes
                        .iter()
                        .map(|node| node.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )?;
            let record = HostShare {
                host_id: target_host.clone(),
                agent_sha256,
                nodes: vec![target_node.clone()],
                uplink_sha256: crate::link::token_hash(&uplink.token),
            };
            self.update(|state| {
                let sealed = self
                    .0
                    .vault
                    .seal(&uplink.key, &uplink_key_aad(&id, &target_host))?;
                state
                    .relay_keys
                    .entry(id.clone())
                    .or_default()
                    .insert(target_host.clone(), sealed);
                if let Some(hosts) = state.pending_shares.get_mut(&id) {
                    hosts.remove(&target_host);
                }
                let stackbox = state.stackboxes.get_mut(&id).context("stackbox missing")?;
                stackbox.shares.push(record);
                stackbox.updated_at = now();
                Ok(())
            })?;
            shares.push(
                self.get(&id)?
                    .shares
                    .last()
                    .cloned()
                    .context("new share disappeared")?,
            );
            backend
                .prepare(
                    id.clone(),
                    components.clone(),
                    stackbox_release(stackbox),
                    keys.as_ref().context("no control key")?.0.clone(),
                )
                .await?;
        } else if target_host != primary {
            // A compute on a host the stackbox already uses: its uplink and key stay as they are.
            let share = target_share.context("the target host's share disappeared")?;
            let mut nodes = share.nodes.clone();
            if !nodes.iter().any(|node| node == &target_node) {
                nodes.push(target_node.clone());
            }
            let backend =
                self.agent_backend(&target_host, share.agent_sha256.as_deref(), &generation)?;
            self.log(
                &id,
                &job.id,
                Some(crate::kolla::Phase::Prepare),
                format!("creating {target_node} on host {target_host}\n"),
            )?;
            backend
                .expand(
                    id.clone(),
                    plan.clone(),
                    nodes.clone(),
                    vec![target_node.clone()],
                    None,
                    source.clone(),
                )
                .await?;
            self.update(|state| {
                let stackbox = state.stackboxes.get_mut(&id).context("stackbox missing")?;
                let share = stackbox
                    .shares
                    .iter_mut()
                    .find(|share| share.host_id == target_host)
                    .context("the target host's share disappeared")?;
                share.nodes = nodes.clone();
                stackbox.updated_at = now();
                Ok(())
            })?;
            if let Some(share) = shares.iter_mut().find(|share| share.host_id == target_host) {
                share.nodes = nodes;
            }
            backend
                .prepare(
                    id.clone(),
                    components.clone(),
                    stackbox_release(stackbox),
                    keys.as_ref().context("no control key")?.0.clone(),
                )
                .await?;
        }
        // The control VM's host joins the relay when the stackbox gains its first remote compute,
        // or repairs an earlier attempt that did not record its uplink.
        let primary_uplink = if target_host != primary && stackbox.uplink_sha256.is_none() {
            Some(self.read(|state| self.next_uplink(state, &id, &primary))??)
        } else {
            None
        };
        let remote: std::collections::BTreeSet<String> = shares
            .iter()
            .flat_map(|share| share.nodes.iter().cloned())
            .collect();
        let primary_nodes: Vec<String> = plan
            .nodes
            .iter()
            .filter_map(|spec| crate::stackbox::suffix(spec.role, spec.index))
            .filter(|suffix| !remote.contains(suffix))
            .collect();
        let add = if target_host == primary {
            vec![target_node.clone()]
        } else {
            Vec::new()
        };
        self.log(
            &id,
            &job.id,
            Some(crate::kolla::Phase::Prepare),
            format!(
                "updating the stackbox plan on host {primary}{}\n",
                if primary_uplink.is_some() {
                    " and joining the relay"
                } else {
                    ""
                }
            ),
        )?;
        primary_backend
            .expand(
                id.clone(),
                plan.clone(),
                primary_nodes.clone(),
                add,
                primary_uplink.clone(),
                // Only a compute added on the control VM's host boots there.
                source.filter(|_| target_host == primary),
            )
            .await?;
        if let Some(uplink) = primary_uplink {
            let token = crate::link::token_hash(&uplink.token);
            let sealed = self
                .0
                .vault
                .seal(&uplink.key, &uplink_key_aad(&id, &primary))?;
            self.update(|state| {
                let stackbox = state.stackboxes.get_mut(&id).context("stackbox missing")?;
                stackbox.uplink_sha256 = Some(token);
                state
                    .relay_keys
                    .entry(id.clone())
                    .or_default()
                    .insert(primary.clone(), sealed);
                stackbox.updated_at = now();
                Ok(())
            })?;
        }
        // Other hosts keep their reservation's plan in step with the stackbox's layout.
        for share in &shares {
            if share.host_id == target_host {
                continue;
            }
            let backend =
                self.agent_backend(&share.host_id, share.agent_sha256.as_deref(), &generation)?;
            backend
                .expand(
                    id.clone(),
                    plan.clone(),
                    share.nodes.clone(),
                    Vec::new(),
                    None,
                    None,
                )
                .await?;
        }
        self.authorize_uplinks(&self.get(&id)?);
        self.log(
            &id,
            &job.id,
            Some(crate::kolla::Phase::Deploy),
            if from_template {
                format!("reconfiguring {target_node} with Kolla, limited to that VM\n")
            } else {
                format!("deploying {target_node} with Kolla, limited to that VM\n")
            },
        )?;
        primary_backend
            .deploy_compute(
                id.clone(),
                plan.clone(),
                index,
                primary_nodes,
                components,
                from_template,
                self.event_sink(job, None),
            )
            .await?;
        self.update(|state| {
            state.pending_shares.remove(&id);
            let stackbox = state.stackboxes.get_mut(&id).context("stackbox missing")?;
            stackbox.plan = Some(plan);
            stackbox.shares = shares;
            stackbox.updated_at = now();
            Ok(())
        })?;
        Ok(())
    }

    /// Runs a deploy as a host-side job, which outlives this coordinator and its connection
    /// to the host. A lost connection, or a restart for a job recorded with its host-side
    /// id, follows that job again from the frames already recorded.
    async fn deploy_job(
        &self,
        job: &Job,
        stackbox: &StackboxRecord,
        from: crate::kolla::Phase,
    ) -> Result<()> {
        use crate::remote::protocol::AgentError;
        let backend = self.agent_for(stackbox)?;
        let mut attach = job.remote_job_id.is_some();
        // The host's agent never reads the release catalog, so the coordinator resolves the
        // kolla-ansible ref here and sends it with the deploy (2025.1 lives on
        // `unmaintained/`, not `stable/`). A job followed from its recorded id keeps the ref
        // it was created with.
        let reference = if attach {
            None
        } else {
            Some(crate::kolla::releases::reference(&stackbox_release(stackbox)).await?)
        };
        let remote = match &job.remote_job_id {
            Some(remote) => remote.clone(),
            None => {
                let remote = uuid::Uuid::new_v4().to_string();
                // Recorded before the host hears of it, so a restart knows what to follow.
                self.update(|state| {
                    state
                        .jobs
                        .get_mut(&job.id)
                        .context("job missing")?
                        .remote_job_id = Some(remote.clone());
                    Ok(())
                })?;
                remote
            }
        };
        let frames = Arc::new(AtomicU64::new(job.remote_frames));
        let sink = self.event_sink(job, Some(frames.clone()));
        let mut request_failed = None;
        let mut lost: Option<Instant> = None;
        let mut delay = Duration::from_secs(1);
        let outcome = loop {
            let before = frames.load(Ordering::SeqCst);
            let outcome = if attach {
                backend.attach(remote.clone(), before, sink.clone()).await
            } else {
                backend
                    .deploy_job(
                        stackbox.id.clone(),
                        from,
                        remote.clone(),
                        reference.clone(),
                        sink.clone(),
                    )
                    .await
            };
            let error = match outcome {
                Ok(()) => break Ok(()),
                // The deploy request may never have arrived; say why it was sent again.
                Err(error) if error.is::<AgentError>() => {
                    break Err(match request_failed {
                        Some(cause) if frames.load(Ordering::SeqCst) == 0 => {
                            anyhow!("{error:#} (the deploy request failed: {cause})")
                        }
                        _ => error,
                    });
                }
                Err(error) => error,
            };
            if !attach {
                request_failed = Some(format!("{error:#}"));
            }
            attach = true;
            if lost.is_none() || frames.load(Ordering::SeqCst) != before {
                self.log(
                    &job.stackbox_id,
                    &job.id,
                    self.job(&job.id)?.phase,
                    format!("lost the connection to the host's deploy ({error:#}); re-attaching\n"),
                )?;
                lost = Some(Instant::now());
                delay = Duration::from_secs(1);
            }
            if lost.is_some_and(|since| since.elapsed() >= REATTACH_FOR) {
                break Err(Detached(format!(
                    "cannot reach the host's deploy job {remote} ({error:#}); it may still be running on the host, so check the stackbox there before retrying"
                ))
                .into());
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(30));
        };
        // Output since the last save counts too, so the finished job tells it all.
        let saved = self.update(|state| {
            state
                .jobs
                .get_mut(&job.id)
                .context("job missing")?
                .remote_frames = frames.load(Ordering::SeqCst);
            Ok(())
        });
        outcome.and(saved)
    }
    /// Records deployment phases on the stackbox and job, and output in the stackbox log. With
    /// `frames`, it also counts the host-side job's frames applied, saved with the job.
    fn event_sink(&self, job: &Job, frames: Option<Arc<AtomicU64>>) -> EventSink {
        let manager = self.clone();
        let job = job.clone();
        let saved = Mutex::new(Instant::now());
        Arc::new(move |event| {
            let count = frames
                .as_ref()
                .map(|frames| frames.fetch_add(1, Ordering::SeqCst) + 1);
            let save = |state: &mut State| {
                if let Some(count) = count {
                    state
                        .jobs
                        .get_mut(&job.id)
                        .context("job missing")?
                        .remote_frames = count;
                }
                Ok::<_, anyhow::Error>(())
            };
            let phase = match event {
                DeployEvent::Step(step) => {
                    manager.update(|state| {
                        let stackbox = state
                            .stackboxes
                            .get_mut(&job.stackbox_id)
                            .context("stackbox missing")?;
                        stackbox.step = Some(step.clone());
                        stackbox.updated_at = now();
                        save(state)
                    })?;
                    manager.log(&job.stackbox_id, &job.id, None, format!("step: {step}"))?;
                    return Ok(());
                }
                DeployEvent::Progress(progress) => {
                    let text = format!("{}/{} {}", progress.index, progress.total, progress.step);
                    manager.update(|state| {
                        let stackbox = state
                            .stackboxes
                            .get_mut(&job.stackbox_id)
                            .context("stackbox missing")?;
                        stackbox.step = Some(text.clone());
                        stackbox.updated_at = now();
                        state
                            .jobs
                            .get_mut(&job.id)
                            .context("job missing")?
                            .start_step(progress.step, progress.index, progress.total, now());
                        save(state)
                    })?;
                    manager.log(&job.stackbox_id, &job.id, None, format!("step {text}"))?;
                    return Ok(());
                }
                DeployEvent::Phase(phase) => {
                    manager.update(|state| {
                        let stackbox = state
                            .stackboxes
                            .get_mut(&job.stackbox_id)
                            .context("stackbox missing")?;
                        stackbox.phase = Some(phase);
                        stackbox.step = None;
                        stackbox.updated_at = now();
                        state.jobs.get_mut(&job.id).context("job missing")?.phase = Some(phase);
                        save(state)
                    })?;
                    manager.log(
                        &job.stackbox_id,
                        &job.id,
                        Some(phase),
                        format!("phase {phase}"),
                    )?;
                    return Ok(());
                }
                DeployEvent::Transfer(_) => return Ok(()),
                DeployEvent::Output(message) => {
                    let phase = manager.job(&job.id)?.phase;
                    (phase, message)
                }
            };
            manager.log(&job.stackbox_id, &job.id, phase.0, phase.1)?;
            // Output is too frequent to save each count; a restart within this window
            // records those lines again.
            let mut saved = saved.lock().map_err(|_| anyhow!("sink mutex poisoned"))?;
            if count.is_some() && saved.elapsed() >= Duration::from_secs(2) {
                manager.update(save)?;
                *saved = Instant::now();
            }
            Ok(())
        })
    }
    fn finish(&self, job: &Job, result: Result<()>) -> Result<()> {
        let detached = result.as_ref().is_err_and(|e| e.is::<Detached>());
        let error = result.err().map(|e| format!("{e:#}"));
        // A terminal state must still be persisted if writing the final log fails.
        let log_result = self.log(
            &job.stackbox_id,
            &job.id,
            self.job(&job.id)?.phase,
            error.clone().unwrap_or_else(|| "job succeeded".into()),
        );
        self.update(|state| {
            let current = state.jobs.get_mut(&job.id).context("job missing")?;
            current.status = if detached {
                JobStatus::Interrupted
            } else if error.is_some() {
                JobStatus::Failed
            } else {
                JobStatus::Succeeded
            };
            current.error = error.clone();
            current.finished_at = Some(now());
            current.end_step(error.is_some(), now());
            // A stackbox restored from a deployed snapshot is ready as soon as its services answer.
            let deployed = job
                .snapshot_id
                .as_ref()
                .and_then(|id| state.snapshots.get(id))
                .is_some_and(|s| s.deployed);
            let stackbox = state
                .stackboxes
                .get_mut(&job.stackbox_id)
                .context("stackbox missing")?;
            stackbox.status = match (job.kind, error.is_some()) {
                // Freezing leaves the stackbox as it was, ready, created or failed; the job and the
                // snapshot report a failure of the capture itself.
                (JobKind::Snapshot, _) => stackbox.resume.take().unwrap_or(if deployed {
                    StackboxStatus::Ready
                } else {
                    StackboxStatus::Created
                }),
                (JobKind::Assemble, _) => stackbox.status,
                // A check that fails leaves the VM as it was; the user can run it again.
                (JobKind::Settle, true) => StackboxStatus::Created,
                (JobKind::Settle, false) => StackboxStatus::Ready,
                (_, true) => StackboxStatus::Failed,
                (JobKind::Create, false) => StackboxStatus::Created,
                (JobKind::Deploy | JobKind::Expand, false) => StackboxStatus::Ready,
                (JobKind::Delete, false) => StackboxStatus::Deleted,
                (JobKind::Restore, false) if deployed => StackboxStatus::Ready,
                (JobKind::Restore, false) => StackboxStatus::Created,
            };
            stackbox.error = error;
            stackbox.active_job = None;
            // The step describes work in flight; once the job ends it is stale.
            stackbox.step = None;
            stackbox.updated_at = now();
            if stackbox.status == StackboxStatus::Deleted {
                stackbox.nodes.clear();
            }
            Ok(())
        })?;
        log_result
    }
    pub async fn wait(&self, id: &str) -> Result<Job> {
        loop {
            let job = self.job(id)?;
            if !job.status.active() {
                return Ok(job);
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
    pub async fn shutdown(&self) -> Result<()> {
        // Serialize admission with create/deploy/delete's state transaction.
        {
            let _lock = self
                .0
                .store
                .lock()
                .map_err(|_| anyhow!("state mutex poisoned"))?;
            self.0.accepting.store(false, Ordering::SeqCst);
        }
        loop {
            // A deploy runs on as its host-side job, and the next start re-attaches to it.
            if self
                .jobs()?
                .iter()
                // An assemble job only waits for its steps; the next start interrupts it.
                .all(|j| {
                    !j.status.active() || matches!(j.kind, JobKind::Deploy | JobKind::Assemble)
                })
                && self.host_jobs()?.iter().all(|j| !j.status.active())
                && self.snapshots()?.iter().all(|s| !snapshots::busy(s.status))
            {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    }
    pub fn is_accepting(&self) -> bool {
        self.0.accepting.load(Ordering::SeqCst)
    }
    pub async fn reconcile(&self) -> Result<()> {
        use futures::StreamExt;
        /// One attempt to reach a host: its inventory scan, or a plain connection check.
        enum Attempt {
            Scan(Result<std::collections::BTreeMap<String, Vec<crate::stackbox::StackboxNode>>>),
            /// `None` when another check of the host is still running.
            Connect(Option<Result<()>>),
        }
        enum Target {
            Scan(String, Option<String>),
            Connect(String),
        }
        let (revision, targets) = {
            let store = self
                .0
                .store
                .lock()
                .map_err(|_| anyhow!("state mutex poisoned"))?;
            // Each host is scanned through its own agent, with a stackbox's pinned agent on remote hosts.
            let scans: std::collections::BTreeMap<String, Option<String>> = store
                .state
                .stackboxes
                .values()
                .filter(|f| f.status != StackboxStatus::Deleted)
                .flat_map(|f| {
                    f.host_id
                        .clone()
                        .map(|host| (host, f.agent_sha256.clone()))
                        .into_iter()
                        .chain(
                            f.shares
                                .iter()
                                .map(|share| (share.host_id.clone(), share.agent_sha256.clone())),
                        )
                })
                .collect();
            // An SSH host that runs no stackbox gets a plain connection check, unless a job is on it.
            let connects = store.state.hosts.values().filter(|h| {
                h.host.kind == HostKind::Ssh
                    && h.host.active_job.is_none()
                    && !scans.contains_key(&h.host.id)
            });
            let targets: Vec<Target> = scans
                .iter()
                .map(|(id, digest)| Target::Scan(id.clone(), digest.clone()))
                .chain(connects.map(|h| Target::Connect(h.host.id.clone())))
                .collect();
            (store.revision, targets)
        };
        let observations = futures::stream::iter(targets.into_iter().map(|target| async move {
            match target {
                Target::Scan(id, digest) => {
                    let result = match self.agent_backend(&id, digest.as_deref(), "") {
                        Ok(backend) => backend.scan().await,
                        Err(error) => Err(error),
                    };
                    (id, Attempt::Scan(result))
                }
                Target::Connect(id) => {
                    let result = self.probe_ssh_host(&id).await;
                    (id, Attempt::Connect(result))
                }
            }
        }))
        .buffer_unordered(4)
        .collect::<Vec<_>>()
        .await;
        let mut store = self
            .0
            .store
            .lock()
            .map_err(|_| anyhow!("state mutex poisoned"))?;
        // The reachability of a host is evidence about the host, so it is kept even when the
        // state changed during the attempts. The inventory is only applied to the state it saw.
        let stale = store.revision != revision;
        store.update(|state| {
            for (host_id, attempt) in observations {
                let (outcome, scan) = match attempt {
                    Attempt::Scan(Ok(observed)) => (Ok(()), Some(Ok(observed))),
                    Attempt::Scan(Err(error)) => (Err(error.to_string()), Some(Err(error))),
                    Attempt::Connect(Some(Ok(()))) => (Ok(()), None),
                    Attempt::Connect(Some(Err(error))) => (Err(error.to_string()), None),
                    Attempt::Connect(None) => continue,
                };
                record_reachability(state, &host_id, outcome);
                if stale {
                    continue;
                }
                match scan {
                    Some(Ok(observed)) => apply_inventory(state, observed, &host_id),
                    Some(Err(error)) => {
                        for stackbox in state.stackboxes.values_mut().filter(|f| {
                            f.hosts().contains(&host_id.as_str())
                                && f.status != StackboxStatus::Deleted
                        }) {
                            stackbox.observation_error =
                                Some(format!("host inventory unavailable: {error}"));
                        }
                    }
                    None => {}
                }
            }
            Ok(())
        })
    }
    /// A plain SSH connection check of a host (handshake and authentication, no command),
    /// bounded by [`PROBE_TIMEOUT`]. `None` when another check of the host is still running.
    async fn probe_ssh_host(&self, host_id: &str) -> Option<Result<()>> {
        let _claim = self.0.probing.claim(host_id)?;
        let connect = async {
            let stored = self.stored_host(host_id)?;
            let credentials = self.0.vault.unseal(
                stored
                    .credentials
                    .as_ref()
                    .context("remote host has no credentials")?,
                &stored.aad(),
            )?;
            crate::remote::ssh::Session::connect(&stored.host, credentials)
                .await
                .map(drop)
        };
        Some(
            tokio::time::timeout(PROBE_TIMEOUT, connect)
                .await
                .unwrap_or_else(|_| {
                    Err(anyhow!("no SSH answer within {}s", PROBE_TIMEOUT.as_secs()))
                }),
        )
    }
}

/// Record one attempt to reach a host. One failure leaves it reachable; the second in a row
/// does not.
fn record_reachability(state: &mut State, host_id: &str, outcome: std::result::Result<(), String>) {
    let Some(stored) = state.hosts.get_mut(host_id) else {
        return;
    };
    let at = now();
    let reach = stored
        .host
        .reachability
        .get_or_insert_with(Default::default);
    reach.checked_at = at;
    match outcome {
        Ok(()) => {
            reach.reachable = true;
            reach.last_ok_at = Some(at);
            reach.error = None;
            reach.consecutive_failures = 0;
        }
        Err(error) => {
            reach.consecutive_failures = reach.consecutive_failures.saturating_add(1);
            reach.error = Some(error);
            if reach.consecutive_failures >= FAILURES_BEFORE_UNREACHABLE {
                reach.reachable = false;
            }
        }
    }
}
/// A host's agent reports only the stackboxes this coordinator reserved there.
fn apply_inventory(
    state: &mut State,
    mut observed: std::collections::BTreeMap<String, Vec<crate::stackbox::StackboxNode>>,
    host_id: &str,
) {
    for stackbox in state
        .stackboxes
        .values_mut()
        .filter(|f| f.hosts().contains(&host_id))
    {
        if stackbox.active_job.is_some() {
            // A job owns the stackbox's status, phase and VMs. The host's answer still says whether
            // the stackbox's host is reachable, so it is recorded.
            observed.remove(&stackbox.id);
            stackbox.observation_error = None;
            stackbox.last_seen_at = Some(now());
            continue;
        }
        let mut nodes = observed.remove(&stackbox.id).unwrap_or_default();
        if !stackbox.shares.is_empty() {
            // This host reports only its own VMs; the others keep what their hosts reported.
            let elsewhere = stackbox.nodes.iter().filter(|node| {
                node.role
                    .and_then(|role| crate::stackbox::suffix(role, node.index))
                    .and_then(|suffix| stackbox.host_of(&suffix))
                    != Some(host_id)
            });
            nodes.extend(elsewhere.cloned().collect::<Vec<_>>());
            nodes.sort_by(|a, b| a.name.cmp(&b.name));
        }
        if stackbox.status == StackboxStatus::Deleted && nodes.is_empty() {
            continue;
        }
        let expected: Vec<(Role, Option<u8>)> = stackbox
            .plan
            .as_ref()
            .map(|p| p.nodes.iter().map(|n| (n.role, n.index)).collect())
            .unwrap_or_else(|| {
                if nodes.iter().any(|node| node.role == Some(Role::AllInOne)) {
                    return vec![(Role::AllInOne, None)];
                }
                // Imported legacy stackboxes have no recorded plan. Preserve their
                // known role layout, including optional control/compute nodes.
                let mut roles = vec![
                    Role::Deployer,
                    Role::Lb,
                    Role::Infra,
                    Role::Keystone,
                    Role::Glance,
                ];
                for role in [Role::Control, Role::Compute] {
                    if nodes.iter().any(|node| node.role == Some(role)) {
                        roles.push(role);
                    }
                }
                roles.into_iter().map(|role| (role, None)).collect()
            });
        let intact = nodes.len() == expected.len()
            && expected.iter().all(|(role, index)| {
                nodes.iter().any(|n| {
                    crate::stackbox::is_node_name(&stackbox.id, *role, *index, &n.name)
                        && n.status == "running"
                })
            });
        if !intact || stackbox.status == StackboxStatus::Deleted {
            stackbox.status = StackboxStatus::Broken;
            stackbox.error = Some("VM inventory differs from the expected running nodes".into());
        } else if stackbox.status == StackboxStatus::Broken {
            stackbox.status = StackboxStatus::Created;
            stackbox.error = None;
        }
        stackbox.observation_error = None;
        stackbox.last_seen_at = Some(now());
        stackbox.nodes = nodes;
        stackbox.updated_at = now();
    }
}

fn ensure_idle(stackbox: &StackboxRecord) -> Result<()> {
    if stackbox.active_job.is_some() {
        Err(conflict("stackbox already has an active job"))
    } else {
        Ok(())
    }
}
fn new_job(stackbox: &str, kind: JobKind) -> Job {
    Job {
        id: uuid::Uuid::new_v4().to_string(),
        stackbox_id: stackbox.into(),
        kind,
        status: JobStatus::Queued,
        phase: None,
        error: None,
        created_at: now(),
        started_at: None,
        finished_at: None,
        snapshot_id: None,
        forget: false,
        remote_job_id: None,
        remote_frames: 0,
        target_host: None,
        target_node: None,
        steps: Vec::new(),
        assembly: Vec::new(),
    }
}
/// The release the stackbox installs; plans recorded before it was kept read as this build's own.
fn stackbox_release(stackbox: &StackboxRecord) -> String {
    stackbox
        .plan
        .as_ref()
        .and_then(|plan| plan.release.clone())
        .unwrap_or_else(|| crate::kolla::OPENSTACK_RELEASE.to_owned())
}

/// A relay token: 32 random bytes, hex-encoded.
fn new_relay_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| anyhow!("no randomness: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn stackbox_components(stackbox: &StackboxRecord) -> Vec<String> {
    stackbox.plan.as_ref().map_or_else(
        || {
            crate::model::BASE_COMPONENTS
                .iter()
                .map(|c| (*c).into())
                .collect()
        },
        |plan| plan.components.clone(),
    )
}
/// Whether two `block`-wide port ranges around `a` and `b` share any port.
fn blocks_overlap(a: u16, b: u16, block: u16) -> bool {
    a.abs_diff(b) < block
}

/// `probe` checks the block against this machine's sockets too, for stackboxes published here.
fn allocate_ports(
    state: &State,
    host: String,
    bind: IpAddr,
    host_id: &str,
    probe: bool,
    taken: &[u16],
) -> Result<Exposure> {
    let block = PUBLIC_PORT_BLOCK;
    for base in (15000u16..24000).step_by(usize::from(block)) {
        // Compare blocks, not just bases, so a widened block cannot overlap an older stackbox's ports.
        if taken.iter().any(|&t| blocks_overlap(t, base, block)) {
            continue;
        }
        if state.stackboxes.values().any(|f| {
            f.status != StackboxStatus::Deleted
                && f.host_id.as_deref() == Some(host_id)
                && f.exposure
                    .as_ref()
                    .is_some_and(|e| blocks_overlap(e.port_base, base, block))
        }) {
            continue;
        }
        // Check host sockets as well as durable reservations; actual binding remains the SDK's job.
        if !probe || (base..base + block).all(|p| TcpListener::bind((bind, p)).is_ok()) {
            return Ok(Exposure {
                host,
                bind,
                port_base: base,
            });
        }
    }
    Err(conflict("no free public TCP port blocks"))
}

#[derive(Default)]
struct RelayListener {
    /// Whether the daemon serves, so settings changes restart the listener.
    serving: bool,
    addr: Option<std::net::SocketAddr>,
    task: Option<tokio::task::JoinHandle<()>>,
    /// cloudflared, for a relay behind a tunnel this coordinator runs.
    tunnel: Option<crate::link::cloudflared::Tunnel>,
    error: Option<String>,
}

fn uplink_key_aad(stackbox: &str, host: &str) -> String {
    format!("stackbox-uplink-key:{stackbox}:{host}")
}
fn expansion_share_aad(stackbox: &str, host: &str) -> String {
    format!("stackbox-expansion-share:{stackbox}:{host}")
}

/// A stackbox's own relay exposure: the proxy serving it, its tunnel's address once Cloudflare
/// gives one, and the cloudflared that carries it. Dropping it closes the listener and stops
/// cloudflared, so a deleted or unexposed stackbox leaves nothing running.
struct StackboxTunnel {
    id: String,
    /// Serves the stackbox's endpoints, and only them, behind the tunnel's address.
    proxy: Arc<EndpointProxy>,
    /// The tunnel's address, `https://<slug>.trycloudflare.com`, once Cloudflare gave it.
    url: Arc<Mutex<Option<String>>>,
    /// The stackbox's token, host, ports and services as the proxy serves them.
    exposed: Arc<Mutex<Option<Exposed>>>,
    /// The loopback listener cloudflared points at. Only the tests read it back.
    #[cfg_attr(not(test), allow(dead_code))]
    addr: std::net::SocketAddr,
    listener: tokio::task::JoinHandle<()>,
    /// `None` only in tests, which run no cloudflared.
    tunnel: Option<crate::link::cloudflared::Tunnel>,
}

impl StackboxTunnel {
    fn set_exposed(&self, exposed: Exposed) {
        *lock_unpoisoned(&self.exposed) = Some(exposed);
        publish(&self.proxy, &self.id, &self.url, &self.exposed);
    }
}

impl Drop for StackboxTunnel {
    fn drop(&mut self) {
        // The cloudflared is stopped when `tunnel` drops after this.
        self.listener.abort();
    }
}

/// Hand a stackbox's proxy its current address and exposure.
fn publish(
    proxy: &EndpointProxy,
    id: &str,
    url: &Mutex<Option<String>>,
    exposed: &Mutex<Option<Exposed>>,
) {
    let url = lock_unpoisoned(url).clone();
    let stackboxes = lock_unpoisoned(exposed)
        .clone()
        .map(|exposed| (id.to_owned(), exposed))
        .into_iter()
        .collect();
    proxy.replace(url, stackboxes);
}

/// Stop a stackbox's tunnel, if it has one. The drop happens after the lock is released.
fn drop_stackbox_tunnel(
    tunnels: &Mutex<std::collections::HashMap<String, StackboxTunnel>>,
    id: &str,
) {
    let removed = lock_unpoisoned(tunnels).remove(id);
    drop(removed);
}

/// Locks a value that a panicking holder may have poisoned. Both guarded values stay
/// consistent when a holder panics (see [`StackboxManager::relay_url`]), so reads and writes
/// go through here instead of dropping the write or the read on poison.
fn lock_unpoisoned<T>(lock: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The relay URL other hosts reach: the settings', or a quick tunnel's current address.
fn effective_url(
    settings: &crate::link::relay::RelaySettings,
    tunnel: Option<&str>,
) -> Option<String> {
    match settings.mode {
        crate::link::relay::RelayTlsMode::QuickTunnel => tunnel.map(str::to_owned),
        _ => Some(settings.url.clone()),
    }
}

/// The relay as the portal shows it.
#[derive(Clone, Debug, serde::Serialize, utoipa::ToSchema)]
pub struct RelayStatus {
    pub settings: Option<crate::link::relay::RelaySettings>,
    /// The URL new stackboxes that span hosts get: the settings', or a quick tunnel's address.
    pub url: Option<String>,
    /// cloudflared, when the coordinator runs the tunnel.
    pub tunnel: Option<crate::link::cloudflared::TunnelStatus>,
    /// Where it listens, with defaults applied.
    pub bind: Option<String>,
    /// The address it listens on, once the daemon serves.
    pub listening: Option<String>,
    /// Why it does not listen.
    pub error: Option<String>,
    /// SHA-256 of the private CA's PEM, with private TLS.
    pub ca_sha256: Option<String>,
    /// Stackboxes that span hosts; while any lives, the URL and mode stay.
    pub spanning_stackboxes: Vec<String>,
}

/// The relay's CA and server certificate for `settings`, with private TLS.
fn relay_tls(
    state_dir: &Path,
    settings: &crate::link::relay::RelaySettings,
) -> Result<Option<Arc<crate::link::tls::RelayTls>>> {
    Ok(match settings.mode {
        crate::link::relay::RelayTlsMode::Private => {
            let host = crate::link::tls::url_host(&settings.url)?;
            Some(Arc::new(crate::link::tls::RelayTls::open(
                state_dir, &host,
            )?))
        }
        _ => None,
    })
}

/// A new ed25519 key pair in OpenSSH format: (private, public).
fn new_ssh_key() -> Result<(String, String)> {
    use russh::keys::ssh_key::{LineEnding, PrivateKey, private::Ed25519Keypair};
    let mut seed = zeroize::Zeroizing::new([0u8; 32]);
    getrandom::getrandom(&mut seed[..]).map_err(|e| anyhow!("no randomness: {e}"))?;
    let key = PrivateKey::from(Ed25519Keypair::from_seed(&seed));
    let private = key.to_openssh(LineEnding::LF)?.to_string();
    let mut public = key.public_key().to_openssh()?;
    public.push_str(" stackbox-kolla");
    Ok((private, public))
}

#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
mod poison_tests {
    use super::*;
    use crate::link::relay::{RelaySettings, RelayTlsMode};

    /// Poisons a mutex the way a holder that panics does.
    fn poison<T>(lock: &Mutex<T>) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = lock.lock().unwrap();
            panic!("poison the lock");
        }));
        assert!(lock.is_poisoned());
    }

    async fn manager(dir: &std::path::Path) -> StackboxManager {
        StackboxManager::with_backend(
            ManagerOptions {
                state_dir: dir.into(),
                memory_budget_mib: 50_000,
                agent_binary: None,
                agent_url: None,
                public_bind: "127.0.0.1".parse().unwrap(),
                relay: None,
                libkrunfw_dir: None,
                kernel_release_url: None,
            },
            Arc::new(super::tests::Fake::default()),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn relay_url_still_reads_the_settings_after_the_state_lock_is_poisoned() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path()).await;
        manager
            .update(|state| {
                state.relay = Some(RelaySettings {
                    url: "https://relay.example".into(),
                    mode: RelayTlsMode::Proxy,
                    bind: None,
                });
                Ok(())
            })
            .unwrap();
        poison(&manager.0.store);
        assert_eq!(
            manager.relay_url().as_deref(),
            Some("https://relay.example")
        );
    }

    #[tokio::test]
    async fn relay_url_still_reads_the_quick_tunnel_after_its_lock_is_poisoned() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path()).await;
        manager
            .update(|state| {
                state.relay = Some(RelaySettings {
                    url: String::new(),
                    mode: RelayTlsMode::QuickTunnel,
                    bind: None,
                });
                Ok(())
            })
            .unwrap();
        *manager.0.tunnel_url.lock().unwrap() = Some("https://quick.trycloudflare.com".into());
        poison(&manager.0.tunnel_url);
        assert_eq!(
            manager.relay_url().as_deref(),
            Some("https://quick.trycloudflare.com")
        );
    }

    #[tokio::test]
    async fn a_tunnel_write_after_its_lock_is_poisoned_still_reaches_relay_url() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager(dir.path()).await;
        // A proxy relay runs no tunnel, but starting it still clears the quick tunnel's address.
        manager
            .update(|state| {
                state.relay = Some(RelaySettings {
                    url: String::new(),
                    mode: RelayTlsMode::Proxy,
                    bind: Some("127.0.0.1:0".parse().unwrap()),
                });
                Ok(())
            })
            .unwrap();
        *manager.0.tunnel_url.lock().unwrap() = Some("https://old.trycloudflare.com".into());
        poison(&manager.0.tunnel_url);
        manager.start_relay().await;
        manager
            .update(|state| {
                if let Some(relay) = state.relay.as_mut() {
                    relay.mode = RelayTlsMode::QuickTunnel;
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(manager.relay_url(), None);
    }
}
