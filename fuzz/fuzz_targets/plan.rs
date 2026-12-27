//! Fuzzes `stackbox::model` planning and validation invariants.

#![no_main]

use arbitrary::{Arbitrary, Unstructured};
use libfuzzer_sys::fuzz_target;
use stackbox::model::{
    GpuConfig, GpuMode, MAX_GPU_COUNT, MAX_GPU_DEVICES, Plan, PlanRequest, StackboxLayout,
    layout as model_layout, normalize_pci_bdf, normalize_pci_devices, plan, resolve_components,
    validate_id, validate_snapshot_id,
};
use std::collections::BTreeSet;

#[derive(Debug, Arbitrary)]
struct PlanInput {
    names: Vec<Vec<u8>>,
    devices: Vec<Vec<u8>>,
    request_json: Vec<u8>,
    gpu_json: Vec<u8>,
}

fn check_bdf(bdf: &str) {
    if let Ok(normalized) = normalize_pci_bdf(bdf) {
        assert_eq!(normalized.len(), 12);
        let bytes = normalized.as_bytes();
        assert_eq!(bytes[4], b':');
        assert_eq!(bytes[7], b':');
        assert_eq!(bytes[10], b'.');
        for (i, byte) in bytes.iter().enumerate() {
            if !matches!(i, 4 | 7 | 10) {
                assert!(
                    byte.is_ascii_digit() || (b'a'..=b'f').contains(byte),
                    "normalized BDF is lowercase hex"
                );
            }
        }
        let device = u8::from_str_radix(&normalized[8..10], 16).unwrap();
        let function = u8::from_str_radix(&normalized[11..12], 16).unwrap();
        assert!(device <= 0x1f && function <= 7);
        assert_eq!(
            normalize_pci_bdf(&normalized).expect("normalization is idempotent"),
            normalized
        );
    }
}

fn check_id(id: &str) {
    let id_ok = validate_id(id).is_ok();
    assert_eq!(
        id_ok,
        validate_snapshot_id(id).is_ok(),
        "snapshot ids share the stackbox id rules"
    );
    if id_ok {
        assert!(!id.is_empty() && id.len() <= 48);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        );
        assert!(!id.starts_with('-') && !id.ends_with('-'));
    }
}

fn check_devices(devices: &[String]) {
    let normalized = normalize_pci_devices(devices);
    if let Ok(output) = &normalized {
        assert_eq!(output.len(), devices.len());
        let mut expected = Vec::with_capacity(devices.len());
        let mut seen = BTreeSet::new();
        for device in devices {
            let bdf = normalize_pci_bdf(device).expect("accepted list has valid members");
            assert!(seen.insert(bdf.clone()), "accepted list has no duplicate");
            expected.push(bdf);
        }
        assert_eq!(output, &expected);
        assert_eq!(
            normalize_pci_devices(output).expect("normalized list stays valid"),
            *output
        );
    }
    for device in devices {
        if let Ok(normalized) = normalize_pci_bdf(device) {
            assert!(normalize_pci_devices(&[normalized.clone(), normalized.clone()]).is_err());
            assert!(
                normalize_pci_devices(&[normalized.clone(), normalized.to_ascii_uppercase()])
                    .is_err()
            );
            assert!(
                normalize_pci_devices(&[format!(" {normalized} "), normalized.clone()]).is_err()
            );
            break;
        }
    }
}

fn check_custom_name(value: &str) {
    assert!(value.len() <= 255);
    assert!(value.starts_with("CUSTOM_"));
    let rest = &value["CUSTOM_".len()..];
    assert!(!rest.is_empty());
    assert!(
        rest.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    );
}

fn check_gpu(gpu: &GpuConfig, release: &str, components: &[String]) {
    let result = gpu.validate(release, components);
    if result.is_err() {
        return;
    }
    assert!((1..=MAX_GPU_COUNT).contains(&gpu.count));
    assert!(components.iter().any(|c| c == "nova"));
    match gpu.mode {
        GpuMode::Mtty => {
            assert!(gpu.traits.is_none());
            assert!(gpu.devices.is_none());
            assert!(
                gpu.resource_class
                    .as_deref()
                    .is_none_or(|class| class == "VGPU")
            );
        }
        GpuMode::Simulated => {
            let devices = gpu.device_count();
            assert!((1..=MAX_GPU_DEVICES).contains(&devices));
            assert!(devices <= gpu.count);
            let totals = gpu.device_totals();
            assert_eq!(totals.len() as u32, devices);
            assert_eq!(totals.iter().sum::<u32>(), gpu.count);
            assert!(totals.iter().all(|&total| total >= 1));
            for trait_name in gpu.traits() {
                check_custom_name(&trait_name);
            }
            if let Some(class) = &gpu.resource_class
                && !matches!(class.as_str(), "VGPU" | "PGPU")
            {
                check_custom_name(class);
            }
        }
    }
}

fn check_plan(planned: &Plan) {
    assert!(planned.computes <= stackbox::stackbox::MAX_COMPUTES);
    assert_eq!(
        planned.nodes.len(),
        if planned.computes > 0 {
            usize::from(planned.computes) + 1
        } else {
            1
        }
    );
    assert_eq!(
        stackbox::stackbox::layout(&planned.nodes).expect("planned nodes form a valid layout"),
        planned.computes
    );
    let mut unique = planned.components.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), planned.components.len());
    assert!(planned.components.iter().any(|c| c == "keystone"));
    assert!(planned.components.iter().any(|c| c == "glance"));
    if planned.computes > 0 {
        assert!(planned.components.iter().any(|c| c == "nova"));
    }
    let memory: u64 = planned
        .nodes
        .iter()
        .map(|node| u64::from(node.memory_mib))
        .sum();
    assert_eq!(planned.memory_mib, memory);
    let disk: u64 = planned
        .nodes
        .iter()
        .map(|node| u64::from(node.disk_mib) + 2 * u64::from(node.container_disk_mib.unwrap_or(0)))
        .sum();
    assert_eq!(planned.disk_mib, disk);
    assert_eq!(
        normalize_pci_devices(&planned.pci_devices).expect("planned devices stay valid"),
        planned.pci_devices
    );
}

fn check_request(request: &PlanRequest) {
    let resolved = resolve_components(&request.components, request.release_or_default());
    let mut components: Vec<String> = match resolved {
        Ok(resolved) => {
            let ids: Vec<&str> = resolved.iter().map(|component| component.id).collect();
            let mut unique = ids.clone();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), ids.len());
            assert!(ids.contains(&"keystone"));
            assert!(ids.contains(&"glance"));
            for requested in &request.components {
                assert!(
                    ids.contains(&requested.as_str()),
                    "every requested component is resolved"
                );
            }
            ids.into_iter().map(str::to_owned).collect()
        }
        Err(_) => request.components.clone(),
    };
    // `layout` adds Nova beside compute VMs (and on a control-only layout), so the GPU
    // invariant check sees the same component list the plan validates against.
    if (request.computes > 0 || request.layout == Some(StackboxLayout::Control))
        && !components.iter().any(|c| c == "nova")
    {
        components.push("nova".to_owned());
    }
    if let Some(gpu) = &request.gpu {
        check_gpu(gpu, request.release_or_default(), &components);
    }
    if let Ok(planned) = plan(request) {
        check_plan(&planned);
    }
    if let Ok(planned) = model_layout(request) {
        check_plan(&planned);
    }
}

fuzz_target!(|data: &[u8]| {
    // Arbitrary strings.
    let lossy = String::from_utf8_lossy(data);
    check_bdf(&lossy);
    check_id(&lossy);
    let short: String = lossy.chars().take(64).collect();
    check_bdf(&short);
    check_id(&short);

    // Arbitrary JSON.
    if let Ok(request) = serde_json::from_slice::<PlanRequest>(data) {
        check_request(&request);
    }
    if let Ok(gpu) = serde_json::from_slice::<GpuConfig>(data) {
        let nova = ["keystone", "glance", "placement", "neutron", "nova"].map(str::to_owned);
        check_gpu(&gpu, "2025.1", &nova);
        check_gpu(&gpu, "2024.1", &["keystone".to_owned()]);
    }

    // Structured arbitrary strings, device lists and JSON payloads.
    let mut unstructured = Unstructured::new(data);
    if let Ok(input) = PlanInput::arbitrary(&mut unstructured) {
        for name in &input.names {
            let name = String::from_utf8_lossy(name);
            check_bdf(&name);
            check_id(&name);
        }
        let devices: Vec<String> = input
            .devices
            .iter()
            .map(|device| String::from_utf8_lossy(device).into_owned())
            .collect();
        check_devices(&devices);
        if let Ok(request) = serde_json::from_slice::<PlanRequest>(&input.request_json) {
            check_request(&request);
        }
        if let Ok(gpu) = serde_json::from_slice::<GpuConfig>(&input.gpu_json) {
            let nova = ["keystone", "glance", "placement", "neutron", "nova"].map(str::to_owned);
            check_gpu(&gpu, "2025.1", &nova);
        }
        check_devices(&devices.iter().take(64).cloned().collect::<Vec<_>>());
    }
});
