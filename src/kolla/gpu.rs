//! The GPU scripts: provider advertising, PCI seeding, compute setup and the GPU/PCI verification checks.

use super::config::{self, GuestPciDevice};
use super::valid_compute_hostname;

/// The child resource providers a `simulated` GPU stackbox advertises, one per fake GPU of each
/// of `hosts`: the name, parent and inventory a vGPU deployment's Nova gives its own, so a
/// flavor that names the standard class and a custom trait schedules here.
///
/// Nothing else writes them. Nova's libvirt driver has no mediated-device type configured,
/// so `_update_provider_tree_for_vgpu` returns before touching a compute's tree, and its
/// PCI healing only rewrites providers carrying its own trait. The flip side is that stackbox
/// has to write them again whenever the tree could have changed: after a deploy, when a
/// compute joins, and after a restore. The writes are idempotent, and the inventory of an
/// existing provider is updated in place, so a re-run keeps whatever is allocated.
///
/// Empty for `mtty`, whose providers Nova builds from the mediated device it finds.
pub(super) fn gpu_advertise_script(
    gpu: Option<&crate::model::GpuConfig>,
    hosts: &[String],
) -> String {
    let Some(gpu) = gpu.filter(|gpu| gpu.mode == crate::model::GpuMode::Simulated) else {
        return String::new();
    };
    let class = gpu.resource_class();
    let traits = gpu.traits().join(",");
    let cards = gpu.device_totals();
    // `<host>:<provider>=<total>,<provider>=<total>`: one argument per compute, so the
    // Python side reads names and counts without a second format.
    let specs = hosts
        .iter()
        .map(|host| {
            let providers = cards
                .iter()
                .enumerate()
                .map(|(device, total)| {
                    format!(
                        "{}={total}",
                        crate::model::GpuConfig::provider_name(host, device as u32)
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            format!("{host}:{providers}")
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        r#"step "GPU(simulated) Placement 리소스 프로바이더 광고 ({class}×{count}, 가짜 장치 {devices}개)"
placement=$($os endpoint list --service placement --interface internal -f value -c URL -c url | awk 'NR == 1 {{print $1}}')
[ -n "$placement" ] || {{ echo "no placement endpoint" >&2; exit 1; }}
token=$($os token issue -f value -c id)
python3 - {class} "{traits}" "$placement" "$token" {specs} <<'PY'
import json
import sys
import time
import urllib.error
import urllib.request

resource_class, trait_list, placement, token = sys.argv[1:5]
traits = [trait for trait in trait_list.split(",") if trait]
# The child provider name and its inventory total, per compute host.
wanted = []
for spec in sys.argv[5:]:
    host, providers = spec.split(":", 1)
    wanted.append((host, [card.split("=") for card in providers.split(",")]))


def request(method, path, body=None, allow=()):
    """One Placement request: its parsed body and the answer's Location header."""
    payload = None if body is None else json.dumps(body).encode()
    headers = {{
        "X-Auth-Token": token,
        "OpenStack-API-Version": "placement 1.14",
    }}
    # A bodyless request (a trait PUT) carries no content type either.
    if payload is not None:
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(
        placement.rstrip("/") + path,
        data=payload,
        method=method,
        headers=headers,
    )
    try:
        answer = urllib.request.urlopen(request, timeout=60)
    except urllib.error.HTTPError as error:
        if error.code in allow:
            return None, None
        sys.exit(
            "%s %s: %s %s"
            % (method, path, error.code, error.read().decode().strip())
        )
    except urllib.error.URLError as error:
        # A refused connection or an unreachable endpoint: name the request that failed
        # instead of ending the step with a traceback.
        sys.exit("%s %s: %s" % (method, path, error.reason))
    except TimeoutError:
        sys.exit("%s %s: no answer within 60 seconds" % (method, path))
    body = answer.read()
    return (json.loads(body) if body else {{}}), answer.headers.get("Location")


def call(method, path, body=None, allow=()):
    """One Placement request's body; a refusal ends the step with its own message."""
    return request(method, path, body, allow)[0]


def named(name):
    """The uuid of the provider called `name`, if Placement has it."""
    for provider in call("GET", "/resource_providers?name=" + name)[
        "resource_providers"
    ]:
        return provider["uuid"]
    return None


# nova-compute reports a compute's resource provider when it first runs; the child providers
# hang off it, so wait for every compute of the stackbox.
providers = {{}}
for _ in range(60):
    providers = {{
        provider["name"]: provider["uuid"]
        for provider in call("GET", "/resource_providers")["resource_providers"]
    }}
    if all(host in providers for host, _ in wanted):
        break
    time.sleep(5)
# A resource provider accepts a trait only when the trait table holds it, and Nova
# registers just the traits its own providers carry. `PUT /traits/<name>` creates a
# missing one (201) and accepts an existing one (204), so this is safe on every run.
for trait in traits:
    call("PUT", "/traits/" + trait)

for host, cards in wanted:
    for name, total in cards:
        total = int(total)
        uuid = providers.get(name)
        if uuid is None:
            created, location = request(
                "POST",
                "/resource_providers",
                {{"name": name, "parent_provider_uuid": providers[host]}},
                allow=(409,),
            )
            if created is None:
                # A provider of that name exists already, which this run did not list.
                uuid = named(name)
                if uuid is None:
                    sys.exit("resource provider %s exists but cannot be read" % name)
            else:
                # From microversion 1.20 on Placement answers a create with the provider;
                # 1.14, which `parent_provider_uuid` needs here no more than 1.20 does,
                # answers 201 with an empty body and the new provider's URL in Location.
                uuid = created.get("uuid")
                if not uuid and location:
                    uuid = location.rstrip("/").rsplit("/", 1)[-1]
                if not uuid:
                    uuid = named(name)
                if not uuid:
                    sys.exit("%s: created, but Placement named no uuid" % name)
                print("%s: created as a child of %s" % (name, host), flush=True)
            providers[name] = uuid
        # Placement takes an inventory and a trait list only with the provider's generation,
        # which every write bumps.
        generation = call("GET", "/resource_providers/" + uuid)["generation"]
        call(
            "PUT",
            "/resource_providers/" + uuid + "/inventories",
            {{
                "inventories": {{
                    resource_class: {{
                        "total": total,
                        "reserved": 0,
                        "min_unit": 1,
                        "max_unit": total,
                        "step_size": 1,
                        "allocation_ratio": 1.0,
                    }}
                }},
                "resource_provider_generation": generation,
            }},
        )
        generation = call("GET", "/resource_providers/" + uuid)["generation"]
        call(
            "PUT",
            "/resource_providers/" + uuid + "/traits",
            {{"traits": traits, "resource_provider_generation": generation}},
        )
        print(
            "%s: %s=%d, traits %s"
            % (name, resource_class, total, ",".join(traits) or "none"),
            flush=True,
        )
print(
    "advertised %d GPU provider(s) on %d compute(s)"
    % (sum(len(cards) for _, cards in wanted), len(wanted))
)
PY
"#,
        count = gpu.count,
        devices = cards.len(),
    )
}

/// The Python program [`gpu_pci_seed_script`] runs on the control VM. Arguments: the device
/// count per compute, then the compute host names. The database password is read from Kolla's
/// passwords file and reaches the MariaDB client only as `MYSQL_PWD` in the environment of
/// `docker exec`, so no argument line, log or message carries it.
const GPU_PCI_SEED_PROGRAM: &str = r#"import os
import re
import subprocess
import sys
import time
import uuid

devices = int(sys.argv[1])
hosts = sys.argv[2:]
VENDOR, PRODUCT, FIRST_BUS = "10de", "20b0", 0x84
for host in hosts:
    if not re.fullmatch(r"[a-zA-Z0-9._-]+", host):
        sys.exit("unexpected compute host name")

def read_database_password(path):
    text = open(path).read()
    try:
        import yaml
    except ImportError:
        yaml = None
    if yaml is not None:
        doc = yaml.safe_load(text)
        if isinstance(doc, dict) and doc.get("database_password") is not None:
            value = str(doc["database_password"])
            if value:
                return value
    match = re.search(r"^database_password:[ \t]*(.*)$", text, re.M)
    if not match:
        return None
    raw = match.group(1).strip()
    if not raw:
        return None
    if raw[0] in ("'", '"'):
        quote = raw[0]
        i, out = 1, []
        while i < len(raw):
            ch = raw[i]
            if quote == "'" and ch == "'":
                if i + 1 < len(raw) and raw[i + 1] == "'":
                    out.append("'")
                    i += 2
                    continue
                return "".join(out) or None
            if quote == '"' and ch == "\\" and i + 1 < len(raw):
                out.append(raw[i + 1])
                i += 2
                continue
            if quote == '"' and ch == '"':
                return "".join(out) or None
            out.append(ch)
            i += 1
        return None
    return re.split(r"[ \t]+#", raw, maxsplit=1)[0].strip() or None


password = read_database_password("/etc/kolla/passwords.yml")
if not password:
    sys.exit("database_password is not set in /etc/kolla/passwords.yml")
# `docker exec -e MYSQL_PWD` (no value) takes it from this environment: it stays off every argv.
env = dict(os.environ, MYSQL_PWD=password)
CLIENT = (
    "if command -v mariadb >/dev/null 2>&1; then exec mariadb -uroot -D nova -N -B; "
    "else exec mysql -uroot -D nova -N -B; fi"
)


def sql(statement):
    """The client's standard output for `statement`; a failure carries the client's stderr."""
    try:
        done = subprocess.run(
            ["docker", "exec", "-i", "-e", "MYSQL_PWD", "mariadb", "sh", "-c", CLIENT],
            input=statement,
            env=env,
            capture_output=True,
            text=True,
            timeout=60,
        )
    except subprocess.TimeoutExpired:
        raise RuntimeError("mariadb query timed out after 60s")
    if done.returncode != 0:
        raise RuntimeError(done.stderr.strip() or "exit %d" % done.returncode)
    return done.stdout


def compute_node_id(host):
    out = sql(
        "SELECT id FROM compute_nodes WHERE deleted = 0 AND (hypervisor_hostname = '%s' "
        "OR host = '%s') ORDER BY (hypervisor_hostname = '%s') DESC, id ASC LIMIT 1;\n"
        % (host, host, host)
    ).strip()
    return int(out) if out else None


# nova-compute registers its compute node when it first runs: wait for every compute.
ids = {}
last_error = ""
for attempt in range(60):
    for host in hosts:
        if host in ids:
            continue
        try:
            found = compute_node_id(host)
        except RuntimeError as error:
            last_error = str(error)
            continue
        if found is not None:
            ids[host] = found
    if len(ids) == len(hosts):
        break
    time.sleep(5)
missing = [host for host in hosts if host not in ids]
if missing:
    sys.exit(
        "no nova.compute_nodes row for: %s%s"
        % (", ".join(missing), " (" + last_error + ")" if last_error else "")
    )

UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
for host in hosts:
    cid = int(ids[host])
    rows, addresses = [], []
    for device in range(devices):
        bus = FIRST_BUS + device
        address = "0000:%02x:00.0" % bus
        dev_id = "pci_0000_%02x_00_0" % bus
        row_uuid = str(uuid.uuid5(uuid.NAMESPACE_URL, "stackbox-pci:%s:%s" % (host, address)))
        if not (
            re.fullmatch(r"0000:[0-9a-f]{2}:00\.0", address)
            and re.fullmatch(r"pci_0000_[0-9a-f]{2}_00_0", dev_id)
            and UUID.fullmatch(row_uuid)
        ):
            sys.exit("unexpected PCI device %d" % device)
        addresses.append(address)
        # An active row is updated in place; a row nova-compute soft-deleted on restart
        # (deleted = id) no longer collides with the unique key, so a fresh one is inserted.
        # An allocated device (instance_uuid set) keeps its status.
        rows.append(
            "INSERT INTO pci_devices (created_at, updated_at, deleted_at, deleted, uuid, "
            "compute_node_id, address, vendor_id, product_id, dev_type, dev_id, label, status, "
            "request_id, extra_info, instance_uuid, numa_node, parent_addr) VALUES "
            "(UTC_TIMESTAMP(), UTC_TIMESTAMP(), NULL, 0, '%s', %d, '%s', '%s', '%s', 'type-PF', "
            "'%s', 'label_%s_%s', 'available', NULL, '{}', NULL, 0, NULL) "
            "ON DUPLICATE KEY UPDATE updated_at = UTC_TIMESTAMP(), vendor_id = VALUES(vendor_id), "
            "product_id = VALUES(product_id), dev_type = VALUES(dev_type), "
            "dev_id = VALUES(dev_id), label = VALUES(label), "
            "status = IF(instance_uuid IS NULL, 'available', status), "
            "extra_info = IF(extra_info IS NULL OR extra_info = '', '{}', extra_info), "
            "numa_node = COALESCE(numa_node, 0);"
            % (row_uuid, cid, address, VENDOR, PRODUCT, dev_id, VENDOR, PRODUCT)
        )
    try:
        sql("\n".join(rows) + "\n")
        counted = sql(
            "SELECT COUNT(*) FROM pci_devices WHERE compute_node_id = %d AND deleted = 0 "
            "AND address IN (%s);\n" % (cid, ", ".join("'%s'" % a for a in addresses))
        ).strip()
    except RuntimeError as error:
        sys.exit("nova.pci_devices seed failed for %s: %s" % (host, error))
    if counted != str(devices):
        sys.exit("%s: %s of %d seeded PCI devices are active" % (host, counted or "0", devices))
    print("%s: %d PCI device(s) seeded (compute node %d)" % (host, devices, cid), flush=True)
"#;

/// Seeds `nova.pci_devices` of a `simulated` GPU stackbox: one synthetic NVIDIA physical
/// function (`10de:20b0`, `type-PF`) per fake GPU of each of `hosts`, at the PCI address the
/// fake GPU's resource provider is named for, so a tool that reads Nova's PCI table finds the
/// cards a vGPU host would list.
///
/// The writes are idempotent (one `INSERT ... ON DUPLICATE KEY UPDATE` per device) and are
/// made again after a deploy, when a compute joins and after a restore. `nova-compute`
/// soft-deletes its PCI rows when it restarts, which frees the unique key, so the next run
/// inserts fresh active rows; a device that holds an instance keeps its status.
///
/// Empty for `mtty` and for a stackbox without a GPU.
pub(super) fn gpu_pci_seed_script(
    gpu: Option<&crate::model::GpuConfig>,
    hosts: &[String],
) -> String {
    let Some(gpu) = gpu.filter(|gpu| gpu.mode == crate::model::GpuMode::Simulated) else {
        return String::new();
    };
    if hosts.is_empty() {
        return String::new();
    }
    let devices = gpu.device_count();
    let hosts = hosts
        .iter()
        .map(|host| crate::util::sh_quote(host))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "step \"GPU(simulated) nova.pci_devices 가짜 NVIDIA PF 시드 (장치 {devices}개)\"\npython3 - {devices} {hosts} <<'PY'\n{GPU_PCI_SEED_PROGRAM}PY\n"
    )
}

/// Installs the fake `nvidia-smi` and its static metadata on the compute VMs of a `simulated`
/// GPU stackbox, from the control VM, so a tool on a compute host sees the cards its
/// Nova PCI table lists. The compute that is the control VM itself is installed locally.
/// A compute with a real NVIDIA device keeps its own tool (see
/// [`crate::gpu::compute_host_install_script`]).
///
/// Empty for `mtty` and for a stackbox without a GPU.
pub(super) fn gpu_host_install_script(
    gpu: Option<&crate::model::GpuConfig>,
    hosts: &[String],
) -> String {
    let Some(gpu) = gpu.filter(|gpu| gpu.mode == crate::model::GpuMode::Simulated) else {
        return String::new();
    };
    if hosts.is_empty() {
        return String::new();
    }
    let mut script = String::from("step \"GPU(simulated) compute VM에 nvidia-smi 설치\"\n");
    for host in hosts {
        if !valid_compute_hostname(host) {
            script.push_str("echo \"unexpected compute hostname\" >&2\nexit 1\n");
            continue;
        }
        let install = crate::gpu::compute_host_install_script(host, gpu);
        script.push_str(&format!(
            "if [ \"$(hostname -s)\" = '{host}' ]; then\nbash -s <<'STACKBOX_GPU_HOST_INSTALL'\n{install}STACKBOX_GPU_HOST_INSTALL\nelse\nssh -o BatchMode=yes -o ConnectTimeout=10 {host} 'bash -s' <<'STACKBOX_GPU_HOST_INSTALL'\n{install}STACKBOX_GPU_HOST_INSTALL\nfi\n"
        ));
    }
    script
}

/// The Nova-side GPU steps that follow the providers' advertisement: the PCI table seed and
/// the compute VMs' `nvidia-smi`.
pub(super) fn gpu_compute_setup_script(
    gpu: Option<&crate::model::GpuConfig>,
    hosts: &[String],
) -> String {
    gpu_pci_seed_script(gpu, hosts) + &gpu_host_install_script(gpu, hosts)
}

/// A GPU stackbox's own verification: Placement carries the mode's resource class on the child
/// provider of every fake GPU, then a flavor of the mode boots an instance and the
/// instance's allocation names that class on one of those providers. A flavor asking for one
/// unit more than any provider holds is refused with `NoValidHost`, which proves the
/// inventory is what the scheduler reads. `mtty` additionally proves libvirt attached the
/// mediated device to the instance's domain and, on a release whose Nova needed stackbox's
/// backport, that the running nova-compute carries it; the guest-side `lspci` check is left
/// to the end-to-end test, which reads the console log.
pub(super) fn gpu_verify_script(
    gpu: &crate::model::GpuConfig,
    computes: usize,
    release: &str,
) -> String {
    let class = gpu.resource_class();
    let flavor = gpu.flavor();
    let count = gpu.count;
    let mode = gpu.mode_name();
    let mut trait_properties = String::new();
    for trait_name in gpu.traits() {
        trait_properties.push_str(&format!(" --property trait:{trait_name}=required"));
    }
    let properties = format!("--property resources:{class}=1{trait_properties}");
    let hosts: Vec<String> = (1..=computes)
        .map(|index| format!("stackbox-compute-{index}"))
        .collect();
    let joined = hosts.join(" ");
    let inventory = match gpu.mode {
        crate::model::GpuMode::Simulated => simulated_inventory_check(gpu, &hosts),
        crate::model::GpuMode::Mtty => mtty_inventory_check(gpu, &joined),
    };
    let overflow = match gpu.mode {
        // One unit more than any single provider holds: the unsuffixed group of a flavor
        // takes its virtual GPUs from one provider, so this cannot be scheduled anywhere.
        crate::model::GpuMode::Simulated => format!(
            r#"
step "GPU(simulated) 재고를 넘는 요청이 NoValidHost로 거절되는지 확인 ({class}×{over})"
over='stackbox.vgpu-full'
$os flavor show "$over" >/dev/null 2>&1 || $os flavor create --ram 512 --disk 1 --vcpus 1 "$over" >/dev/null
$os flavor set "$over" --property resources:{class}={over}{trait_properties} >/dev/null
full="stackbox-gpu-full-$(cut -c1-8 /proc/sys/kernel/random/uuid)"
# The API accepts the request and the scheduler refuses it, so the answer is the instance's
# fault, not this command's exit status.
$os server create --flavor "$over" --image cirros-stackbox --network "$net_id" "$full" --wait >/dev/null 2>&1 || true
full_id=$($os server list --name "$full" -f value -c ID | awk 'NR == 1 {{print $1}}')
[ -n "$full_id" ] || {{ echo "the oversubscribed instance was not created" >&2; exit 1; }}
[ "$($os server show "$full_id" -f value -c status)" = ERROR ] || {{ echo "a {class} request larger than the inventory was scheduled" >&2; exit 1; }}
$os server show "$full_id" -f value -c fault | grep "No valid host" >/dev/null || {{ echo "the oversubscribed instance failed for another reason" >&2; $os server show "$full_id" -f value -c fault >&2; exit 1; }}
$os server delete "$full_id" >/dev/null
echo "a {class} request of {over} was refused with NoValidHost"
"#,
            over = count + 1,
        ),
        crate::model::GpuMode::Mtty => String::new(),
    };
    let mtty_check = match gpu.mode {
        crate::model::GpuMode::Mtty => format!(
            r#"bound=''
for host in {joined}; do
  # grep reads the whole XML: with -q it would leave at its first match, and the ssh still
  # writing the other domains' XML would end 255, which `pipefail` fails the check with.
  if ssh -o BatchMode=yes -o ConnectTimeout=10 "$host" "docker exec nova_libvirt sh -c 'for d in \$(virsh list --name); do virsh dumpxml \"\$d\"; done'" 2>/dev/null | grep "type='mdev'" >/dev/null; then
    bound=$host
    break
  fi
done
[ -n "$bound" ] || {{ echo "no libvirt domain on {joined} has an mdev hostdev" >&2; exit 1; }}
echo "mtty mdev is bound to the instance's libvirt domain on $bound"
"#
        ),
        crate::model::GpuMode::Simulated => String::new(),
    };
    // Releases before 2026.2 get `mtty` support from the patched files stackbox mounts into
    // nova_compute; a container that started without them has different bytes here.
    let backport = match (gpu.mode, config::nova_mtty_mounts(release)) {
        (crate::model::GpuMode::Mtty, Some(mounts)) => {
            let copies: Vec<&str> = mounts.iter().map(|(host, _)| host.as_str()).collect();
            let targets: Vec<&str> = mounts
                .iter()
                .map(|(_, container)| container.as_str())
                .collect();
            format!(
                r#"
step "GPU(mtty) nova-compute의 Nova mtty 백포트 확인 ({release})"
for host in {joined}; do
  ssh -o BatchMode=yes -o ConnectTimeout=10 "$host" \
    "a=\$(docker exec nova_compute sha256sum {targets} | cut -d' ' -f1) && b=\$(sha256sum {copies} | cut -d' ' -f1) && [ -n \"\$a\" ] && [ \"\$a\" = \"\$b\" ]" \
    2>&1 || {{ echo "$host: nova-compute is not running with stackbox's Nova mtty backport files ({release}); see docker logs nova_compute" >&2; exit 1; }}
done
echo "mtty backport files are in place on {joined}"
"#,
                targets = targets.join(" "),
                copies = copies.join(" "),
            )
        }
        _ => String::new(),
    };
    format!(
        r#"{backport}{inventory}
step "GPU({mode}) flavor {flavor} 인스턴스와 할당 확인 ({class})"
$os flavor show {flavor} >/dev/null 2>&1 || $os flavor create --ram 512 --disk 1 --vcpus 1 {properties} {flavor} >/dev/null
# A flavor that already existed may carry other or missing properties; set ours again so
# the instance is scheduled on the class this script just checked.
$os flavor set {flavor} {properties} >/dev/null
name="stackbox-gpu-$(cut -c1-8 /proc/sys/kernel/random/uuid)"
net_id=''; subnet_id=''; router_id=''; server_id=''; full_id=''
extra_cleanup() {{
  if [ -n "$server_id" ]; then $os server delete "$server_id" >/dev/null 2>&1 || true; fi
  if [ -n "$full_id" ]; then $os server delete "$full_id" >/dev/null 2>&1 || true; fi
  if [ -n "$router_id" ]; then
    if [ -n "$subnet_id" ]; then $os router remove subnet "$router_id" "$subnet_id" >/dev/null 2>&1 || true; fi
    $os router delete "$router_id" >/dev/null 2>&1 || true
  fi
  if [ -n "$net_id" ]; then $os network delete "$net_id" >/dev/null 2>&1 || true; fi
}}
net_id=$($os network create "$name" -f value -c id)
subnet_id=$($os subnet create --network "$net_id" --subnet-range 10.197.0.0/24 "$name" -f value -c id)
router_id=$($os router create --external-gateway public "$name" -f value -c id)
$os router add subnet "$router_id" "$subnet_id" >/dev/null
# CirrOS does not apply Nova vendor data, so the verification instance gets the same
# installer a user would pass as user-data. It prints the first XML document to the
# console, which the check below reads.
user_data="$work/stackbox-gpu-user-data.sh"
cat > "$user_data" <<'STACKBOX_GPU_USER_DATA_EOF'
{installer}
STACKBOX_GPU_USER_DATA_EOF
server_id=$($os server create --flavor {flavor} --image cirros-stackbox --network "$net_id" --user-data "$user_data" "$name" -f value -c id)
status=''
for _ in $(seq 90); do
  status=$($os server show "$server_id" -f value -c status)
  case "$status" in
    ACTIVE) break ;;
    ERROR) echo "GPU instance entered ERROR" >&2; $os server show "$server_id" -f value -c fault >&2; exit 1 ;;
  esac
  sleep 10
done
[ "$status" = ACTIVE ] || {{ echo "GPU instance status: ${{status:-missing}}" >&2; exit 1; }}
python3 - {class} "$placement" "$token" "$server_id" "$work/gpu-providers" <<'PY'
import json
import os
import sys
import urllib.request

resource_class, placement, token, consumer, provider_list = sys.argv[1:6]


def get(path):
    request = urllib.request.Request(
        placement.rstrip("/") + path,
        headers={{
            "X-Auth-Token": token,
            "OpenStack-API-Version": "placement 1.14",
        }},
    )
    return json.load(urllib.request.urlopen(request, timeout=30))


# The providers this stackbox advertised. An mdev stackbox leaves the file empty, and then any
# provider holding the class is the one Nova built.
watched = set()
if os.path.exists(provider_list):
    with open(provider_list) as handle:
        watched = {{line.split()[1] for line in handle if line.strip()}}
for uuid, body in get("/allocations/" + consumer)["allocations"].items():
    if body["resources"].get(resource_class, 0) >= 1:
        if watched and uuid not in watched:
            sys.exit(
                "%s is allocated on %s, which this stackbox did not advertise"
                % (resource_class, uuid)
            )
        print(
            "%s allocated to the instance on %s"
            % (resource_class, "a child GPU provider" if watched else uuid)
        )
        break
else:
    sys.exit("the instance holds no %s allocation" % resource_class)
PY
{overflow}{mtty_check}
step "GPU({mode}) 게스트의 가짜 nvidia-smi 콘솔 출력 확인"
console_ok=''
for _ in $(seq 60); do
  console=$($os console log show "$server_id" 2>/dev/null || true)
  case "$console" in *"<nvidia_smi_log>"*) console_ok=1; break ;; esac
  sleep 2
done
[ -n "$console_ok" ] || {{ echo "the GPU instance's console has no nvidia-smi -q -x output; its user-data did not install the fake tool" >&2; exit 1; }}
echo "the instance's fake nvidia-smi printed its XML to the console"
extra_cleanup
server_id=''; full_id=''; router_id=''; net_id=''
echo "GPU OK: {mode} flavor {flavor} booted an instance with {class}"
"#,
        installer = crate::gpu::user_data_installer(),
    )
}

/// The PCI half of the verification: a `stackbox.pci` flavor per `[pci] alias` (the first is
/// `stackbox.pci`, the rest `stackbox.pci-2`, ...), one instance of `stackbox.pci` that must reach ACTIVE, and
/// its libvirt domain on `host` must carry a `type='pci'` hostdev. The instance is deleted; the
/// flavors stay for the user.
pub(super) fn pci_verify_script(host: &str, devices: &[GuestPciDevice]) -> String {
    let mut flavors = String::new();
    for alias in config::pci_aliases(devices) {
        let flavor = format!("stackbox.{}", alias.name.trim_start_matches("stackbox-"));
        flavors.push_str(&format!(
            r#"step "PCI passthrough 플레이버 {flavor} (alias {name})"
$os flavor show {flavor} >/dev/null 2>&1 || $os flavor create --ram 512 --disk 1 --vcpus 1 {flavor} >/dev/null
$os flavor set {flavor} --property "pci_passthrough:alias={name}:1" >/dev/null
"#,
            name = alias.name,
        ));
    }
    format!(
        r#"{flavors}
step "PCI passthrough 검증 인스턴스 (stackbox.pci)와 libvirt hostdev 확인 ({host})"
pci_net=''; pci_subnet=''; pci_router=''; pci_server=''
pci_cleanup() {{
  if [ -n "$pci_server" ]; then $os server delete --wait "$pci_server" >/dev/null 2>&1 || true; fi
  if [ -n "$pci_router" ]; then
    if [ -n "$pci_subnet" ]; then $os router remove subnet "$pci_router" "$pci_subnet" >/dev/null 2>&1 || true; fi
    $os router delete "$pci_router" >/dev/null 2>&1 || true
  fi
  if [ -n "$pci_net" ]; then $os network delete "$pci_net" >/dev/null 2>&1 || true; fi
}}
trap 'pci_cleanup; cleanup' EXIT
pci_name="stackbox-pci-verify-$(cut -c1-8 /proc/sys/kernel/random/uuid)"
pci_net=$($os network create "$pci_name" -f value -c id)
pci_subnet=$($os subnet create --network "$pci_net" --subnet-range 10.196.0.0/24 "$pci_name" -f value -c id)
pci_router=$($os router create --external-gateway public "$pci_name" -f value -c id)
$os router add subnet "$pci_router" "$pci_subnet" >/dev/null
pci_server=$($os server create --flavor stackbox.pci --image cirros-stackbox --network "$pci_net" "$pci_name" -f value -c id)
status=''
for _ in $(seq 90); do
  status=$($os server show "$pci_server" -f value -c status)
  case "$status" in
    ACTIVE) break ;;
    ERROR) echo "PCI instance entered ERROR" >&2; $os server show "$pci_server" -f value -c fault >&2; exit 1 ;;
  esac
  sleep 10
done
[ "$status" = ACTIVE ] || {{ echo "PCI instance status: ${{status:-missing}}" >&2; exit 1; }}
inst=$($os server show "$pci_server" -f value -c OS-EXT-SRV-ATTR:instance_name)
pci_host={host}
# The whole XML is read into a variable before it is matched: no reader leaves a pipe early.
xml=$(ssh -o BatchMode=yes -o ConnectTimeout=10 "$pci_host" "docker exec nova_libvirt virsh dumpxml $inst" 2>/dev/null) || {{ echo "cannot read libvirt domain $inst on $pci_host" >&2; exit 1; }}
case "$xml" in
  *"<hostdev mode='subsystem' type='pci'"*) ;;
  *) echo "libvirt domain $inst on $pci_host has no PCI hostdev" >&2; exit 1 ;;
esac
echo "PCI hostdev is bound to the instance's libvirt domain on $pci_host"
$os server delete --wait "$pci_server" >/dev/null
pci_server=''
echo "stackbox.pci flavor kept for use"
"#
    )
}

/// The child-provider half of [`gpu_verify_script`] for a `simulated` stackbox: every fake GPU of
/// every compute is a child of that compute's own provider, carrying exactly the inventory
/// and the traits the plan asked for, and no compute's root provider carries the class (Nova
/// replaces that inventory every sync, so a stackbox that wrote there would lose it).
pub(super) fn simulated_inventory_check(gpu: &crate::model::GpuConfig, hosts: &[String]) -> String {
    let class = gpu.resource_class();
    let traits = gpu.traits().join(",");
    let cards = gpu.device_totals();
    let specs = hosts
        .iter()
        .map(|host| {
            let providers = cards
                .iter()
                .enumerate()
                .map(|(device, total)| {
                    format!(
                        "{}={total}",
                        crate::model::GpuConfig::provider_name(host, device as u32)
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            format!("{host}:{providers}")
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        r#"step "GPU(simulated) 자식 리소스 프로바이더 확인 ({class}×{count}, 가짜 장치 {devices}개)"
placement=$($os endpoint list --service placement --interface internal -f value -c URL -c url | awk 'NR == 1 {{print $1}}')
[ -n "$placement" ] || {{ echo "no placement endpoint" >&2; exit 1; }}
token=$($os token issue -f value -c id)
python3 - {class} "{traits}" "$work/gpu-providers" "$placement" "$token" {specs} <<'PY'
import json
import sys
import urllib.request

resource_class, trait_list, out, placement, token = sys.argv[1:6]
traits = {{trait for trait in trait_list.split(",") if trait}}
# The child provider name and its inventory total, per compute host.
wanted = []
for spec in sys.argv[6:]:
    host, providers = spec.split(":", 1)
    wanted.append((host, [card.split("=") for card in providers.split(",")]))


def get(path):
    request = urllib.request.Request(
        placement.rstrip("/") + path,
        headers={{
            "X-Auth-Token": token,
            "OpenStack-API-Version": "placement 1.14",
        }},
    )
    return json.load(urllib.request.urlopen(request, timeout=30))


providers = {{
    provider["name"]: provider
    for provider in get("/resource_providers")["resource_providers"]
}}
lines = []
for host, cards in wanted:
    root = providers.get(host)
    if root is None:
        sys.exit("no resource provider for %s: nova-compute did not report" % host)
    if resource_class in get(
        "/resource_providers/" + root["uuid"] + "/inventories"
    )["inventories"]:
        sys.exit(
            "%s carries %s on its root provider, which Nova rewrites"
            % (host, resource_class)
        )
    for name, total in cards:
        total = int(total)
        provider = providers.get(name)
        if provider is None:
            sys.exit("no resource provider %s" % name)
        if provider.get("parent_provider_uuid") != root["uuid"]:
            sys.exit("%s is not a child of %s" % (name, host))
        inventory = get(
            "/resource_providers/" + provider["uuid"] + "/inventories"
        )["inventories"]
        held = inventory.get(resource_class, {{}}).get("total")
        if held != total:
            sys.exit("%s holds %s=%s, expected %d" % (name, resource_class, held, total))
        # Placement answers a provider's trait list as strings on every microversion.
        present = set(
            get("/resource_providers/" + provider["uuid"] + "/traits")["traits"]
        )
        missing = sorted(traits - present)
        if missing:
            sys.exit("%s lacks trait(s) %s" % (name, ", ".join(missing)))
        lines.append((name, provider["uuid"]))
with open(out, "w") as handle:
    handle.write("\n".join("%s %s" % line for line in lines) + "\n")
print(
    "%s on %d child provider(s) of %d compute(s): %s"
    % (
        resource_class,
        len(lines),
        len(wanted),
        ", ".join(
            "%s=%d" % (card.rsplit("_pci_", 1)[-1], int(total))
            for _, cards in wanted
            for card, total in cards
        ),
    )
)
PY
"#,
        count = gpu.count,
        devices = cards.len(),
    )
}

/// The provider half of [`gpu_verify_script`] for `mtty`: Nova built these from the mediated
/// device it found, so the check only asks that every compute reports the class somewhere in
/// its tree, at least the requested amount.
pub(super) fn mtty_inventory_check(gpu: &crate::model::GpuConfig, hosts: &str) -> String {
    let class = gpu.resource_class();
    let count = gpu.count;
    let expected = hosts.replace(' ', ",");
    format!(
        r#"step "GPU(mtty) Placement 인벤토리 확인 ({class}×{count})"
placement=$($os endpoint list --service placement --interface internal -f value -c URL -c url | awk 'NR == 1 {{print $1}}')
[ -n "$placement" ] || {{ echo "no placement endpoint" >&2; exit 1; }}
token=$($os token issue -f value -c id)
python3 - {class} {count} {expected} "$placement" "$token" <<'PY'
import json
import sys
import urllib.request

resource_class, count, expected, placement, token = sys.argv[1:6]
count = int(count)
expected = set(expected.split(","))

def get(path):
    request = urllib.request.Request(
        placement.rstrip("/") + path,
        headers={{
            "X-Auth-Token": token,
            "OpenStack-API-Version": "placement 1.4",
        }},
    )
    return json.load(urllib.request.urlopen(request, timeout=30))

found = {{}}
for provider in get("/resource_providers")["resource_providers"]:
    # A compute's inventory is on its own provider; an mdev type Nova discovers gets a
    # child provider named after it (<host>_<type>), which reports the same compute.
    host = provider["name"].split("_", 1)[0]
    if host not in expected:
        continue
    inventories = get(
        "/resource_providers/" + provider["uuid"] + "/inventories"
    )["inventories"]
    if resource_class in inventories and inventories[resource_class]["total"] >= count:
        found[host] = found.get(host, 0) + inventories[resource_class]["total"]
if set(found) != expected:
    sys.exit(
        "GPU inventory %s is missing on %s"
        % (resource_class, ", ".join(sorted(expected - set(found))))
    )
# The class total a compute offers, not the units this check asked for: the kernel's mdev
# type carries 24 whether the stackbox requested 1 or 24.
totals = sorted(set(found.values()))
if len(totals) == 1:
    counted = "%d each" % totals[0]
else:
    counted = ", ".join("%s=%d" % (host, found[host]) for host in sorted(found))
print(
    "%s inventory on %d compute resource(s): %s"
    % (resource_class, len(found), counted)
)
PY
"#
    )
}
