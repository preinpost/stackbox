use super::pci::{CandidateFacts, candidate};
use super::{GpuKernel, HostInspection, HostPciCandidate, HostPciDevice};
use anyhow::{Context, Result, anyhow, ensure};
use std::collections::BTreeMap;

/// What the cleanup script reports for each item it looked at.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct CleanupOutcome {
    pub removed: Vec<String>,
    /// Left in place on purpose, such as an msb the operator installed or one still running sandboxes.
    pub kept: Vec<String>,
    /// Should have been removed but was not.
    pub failed: Vec<String>,
}

/// Reads the script's `STACKBOX-CLEANUP <status> <item>` lines. Other output is ignored.
pub fn parse_cleanup_output(output: &str) -> CleanupOutcome {
    let mut outcome = CleanupOutcome::default();
    for line in output.lines() {
        let Some(rest) = line.strip_prefix("STACKBOX-CLEANUP ") else {
            continue;
        };
        let (status, item) = rest.split_once(' ').unwrap_or((rest, ""));
        let item = item.to_owned();
        match status {
            "removed" => outcome.removed.push(item),
            "kept" => outcome.kept.push(item),
            "failed" => outcome.failed.push(item),
            _ => {}
        }
    }
    outcome
}

/// What the verification VM reported about the GPU stack; [`GpuKernel::for_kernel`] names
/// the kernel afterwards. A probe that printed nothing is an error, not a stock kernel: a
/// boot whose kernel has no mtty device still prints its zero markers.
pub(crate) fn parse_gpu_kernel(output: &str) -> Result<GpuKernel> {
    let flag = |value: Option<&str>, what: &str| -> Result<bool> {
        match value {
            Some("1") => Ok(true),
            Some("0") => Ok(false),
            other => anyhow::bail!("invalid GPU probe value for {what}: {other:?}"),
        }
    };
    let mut gpu = GpuKernel::default();
    let mut probed = false;
    for line in output.lines() {
        let Some(fields) = line.strip_prefix("STACKBOX-GPU ") else {
            continue;
        };
        let mut parts = fields.split_whitespace();
        match parts.next() {
            Some("vfio") => {
                gpu.vfio = flag(parts.next(), "vfio")?;
                probed = true;
            }
            Some("mdev") => gpu.vfio_mdev = flag(parts.next(), "mdev")?,
            Some("mtty") => gpu.mtty_registered = flag(parts.next(), "mtty")?,
            Some("release") => gpu.kernel_release = parts.next().unwrap_or_default().to_string(),
            Some("type") => {
                let name = parts
                    .next()
                    .context("a GPU probe type line without a name")?;
                let available_instances = parts
                    .next()
                    .unwrap_or("0")
                    .parse()
                    .context("a GPU probe type line with an invalid instance count")?;
                gpu.mdev_types.push(super::MdevType {
                    name: name.to_string(),
                    available_instances,
                });
            }
            other => anyhow::bail!("unknown GPU probe line for {other:?}: {line}"),
        }
    }
    ensure!(
        probed,
        "the verification VM booted but its GPU probe did not run: {}",
        output.trim()
    );
    Ok(gpu)
}

/// Whether a verification boot saw the mtty device type. A missing marker means the probe
/// never ran, which is different from a boot whose kernel has no such device.
pub(crate) fn parse_mdev(output: &str) -> Result<bool> {
    ensure!(
        output.contains("STACKBOX-MDEV 0") || output.contains("STACKBOX-MDEV 1"),
        "the verification VM booted but its mdev probe did not run: {}",
        output.trim()
    );
    Ok(output.contains("STACKBOX-MDEV 1"))
}

/// The `STACKBOX\tpci_device\t<bdf>,<vendor>,<product>,<class>,<group>,<driver>,<exclusive>,<ready>`
/// lines of an inspection. A malformed line is skipped rather than failing the whole inspection.
pub(crate) fn parse_pci_devices(output: &str) -> Vec<HostPciDevice> {
    output
        .lines()
        .filter_map(|line| line.strip_prefix("STACKBOX\tpci_device\t"))
        .filter_map(parse_pci_device)
        .collect()
}

/// Lowercase hex of exactly `len` digits, or nothing.
fn hex_field(text: &str, len: usize) -> Option<String> {
    (text.len() == len && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| text.to_ascii_lowercase())
}

/// The IOMMU group field: empty for none, else a number.
fn group_field(text: &str) -> Option<Option<u32>> {
    match text {
        "" => Some(None),
        group => group.parse::<u32>().ok().map(Some),
    }
}

/// The `STACKBOX\tpci_candidate\t<bdf>,<vendor>,<product>,<class>,<group>,<driver>,<exclusive>,
/// <access>,<protected>,<warning>` lines of an inspection: every PCI device but bridges. A
/// malformed line is skipped.
pub(crate) fn parse_pci_candidates(output: &str) -> Vec<HostPciCandidate> {
    output
        .lines()
        .filter_map(|line| line.strip_prefix("STACKBOX\tpci_candidate\t"))
        .filter_map(parse_pci_candidate)
        .collect()
}

fn parse_pci_candidate(value: &str) -> Option<HostPciCandidate> {
    let fields: Vec<&str> = value.split(',').collect();
    let [
        bdf,
        vendor,
        product,
        class,
        group,
        driver,
        exclusive,
        access,
        protected,
        warning,
    ] = fields[..]
    else {
        return None;
    };
    // The reasons are names the host script writes. A protection it wrote in another form
    // still protects the device, so it reads as `unknown` rather than as no protection.
    let name = |text: &str| {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
            .then(|| text.to_owned())
    };
    let protected_reason = match protected {
        "" => None,
        other => Some(name(other).unwrap_or_else(|| "unknown".to_owned())),
    };
    Some(candidate(CandidateFacts {
        bdf: crate::model::normalize_pci_bdf(bdf).ok()?,
        vendor_id: hex_field(vendor, 4)?,
        product_id: hex_field(product, 4)?,
        class: hex_field(class, 6)?,
        iommu_group: group_field(group)?,
        driver: (!driver.is_empty()).then(|| driver.to_owned()),
        group_exclusive: exclusive == "1",
        group_accessible: access == "1",
        protected_reason,
        warning: name(warning),
    }))
}

fn parse_pci_device(value: &str) -> Option<HostPciDevice> {
    let fields: Vec<&str> = value.split(',').collect();
    let [bdf, vendor, product, class, group, driver, exclusive, ready] = fields[..] else {
        return None;
    };
    let hex = |text: &str, len: usize| hex_field(text, len);
    let iommu_group = group_field(group)?;
    Some(HostPciDevice {
        bdf: crate::model::normalize_pci_bdf(bdf).ok()?,
        vendor_id: hex(vendor, 4)?,
        product_id: hex(product, 4)?,
        class: hex(class, 6)?,
        iommu_group,
        driver: (!driver.is_empty()).then(|| driver.to_owned()),
        group_exclusive: exclusive == "1",
        vfio_ready: ready == "1" && driver == "vfio-pci" && exclusive == "1",
    })
}

pub(super) fn parse_inspection(output: &str) -> Result<HostInspection> {
    let mut values = BTreeMap::new();
    for line in output.lines() {
        if let Some(fields) = line.strip_prefix("STACKBOX\t")
            && let Some((key, value)) = fields.split_once('\t')
        {
            values.insert(key, value);
        }
    }
    let field = |key| {
        values
            .get(key)
            .copied()
            .ok_or_else(|| anyhow!("incomplete host inspection response"))
    };
    let os = match field("os")? {
        "Linux" => "linux",
        "Darwin" => "macos",
        _ => "unsupported",
    }
    .to_string();
    let arch = match field("arch")? {
        "aarch64" | "arm64" => "aarch64",
        "x86_64" => "x86_64",
        _ => "unsupported",
    }
    .to_string();
    let version = field("msb")?
        .split_whitespace()
        .last()
        .filter(|v| {
            !v.is_empty() && v.len() < 32 && v.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        })
        .map(str::to_owned);
    let integer = |key| -> Result<u64> {
        field(key)?
            .parse()
            .map_err(|_| anyhow!("invalid resource values in host inspection"))
    };
    let custom_kernel = values
        .get("libkrunfw")
        .copied()
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let pci_devices = parse_pci_devices(output);
    let pci_candidates = parse_pci_candidates(output);
    // The installed helper's protocol, whatever it is; only the current one makes it available.
    let pci_bind_helper_version = values
        .get("pci_bind_helper_version")
        .and_then(|text| text.parse::<u32>().ok());
    let pci_bind_helper_available = super::pci::helper_matches(pci_bind_helper_version);
    let vfio_device = values.get("vfio").copied() == Some("1");
    let msb_pci_capable = values.get("msb_pci").copied() == Some("1");
    Ok(HostInspection {
        compatible: os == "linux" && matches!(arch.as_str(), "aarch64" | "x86_64"),
        os,
        arch,
        kvm_available: field("kvm")? == "1",
        sudo_available: field("sudo")? == "1",
        memory_total_mib: integer("memory_total")?,
        memory_available_mib: integer("memory_available")?,
        disk_available_mib: integer("disk_available")?,
        msb_compatible: version.as_deref() == Some(super::MSB_VERSION),
        msb_version: version,
        docker_available: field("docker")? == "1",
        golden_image_available: field("golden")? == "1",
        // A kernel the host's agent boots from, installed by preparation or named by
        // STACKBOX_LIBKRUNFW_PATH; absent when the stock one boots.
        msb_pci_capable,
        pci_passthrough_available: crate::remote::pci_passthrough_ready(
            custom_kernel.is_some(),
            msb_pci_capable,
            vfio_device,
            &pci_devices,
        ),
        pci_devices,
        pci_candidates,
        pci_bind_helper_available,
        pci_bind_helper_version,
        custom_kernel,
        // An installed kernel the host cannot use, such as one built for another msb.
        custom_kernel_reason: values
            .get("libkrunfw_note")
            .copied()
            .filter(|value| !value.is_empty())
            .map(str::to_owned),
        mtty_available: false,
        gpu_kernel: None,
        vm_boot_verified: false,
        checked_at: crate::model::now(),
    })
}
