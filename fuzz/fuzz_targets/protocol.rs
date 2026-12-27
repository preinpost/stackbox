//! Fuzzes `stackbox::remote::protocol`: JSON round trips, `deliver` classification and
//! `Share::validate` invariants.

#![no_main]

use libfuzzer_sys::fuzz_target;
use stackbox::kolla::EventSink;
use stackbox::model::Plan;
use stackbox::remote::protocol::{Frame, Operation, Reply, Request, Share, TerminalFrame, deliver};
use stackbox::stackbox::{NETWORKS, suffix};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

macro_rules! parse_roundtrip {
    ($ty:ty, $data:expr) => {{
        match serde_json::from_slice::<$ty>($data) {
            Ok(value) => {
                let encoded = serde_json::to_vec(&value).expect("serializing a parsed value");
                let back: $ty =
                    serde_json::from_slice(&encoded).expect("serialized value parses back");
                let reencoded = serde_json::to_vec(&back).expect("re-serializing");
                assert_eq!(
                    encoded,
                    reencoded,
                    "JSON round trip changed the wire bytes for {}",
                    stringify!($ty)
                );
                Some(value)
            }
            Err(_) => None,
        }
    }};
}

fn counting_sink(count: Arc<AtomicUsize>) -> EventSink {
    Arc::new(move |_event| {
        count.fetch_add(1, Ordering::Relaxed);
        Ok(())
    })
}

enum Expected {
    Reply,
    Error,
    Progress,
    Rejected,
}

fn reports_progress(operation: &Operation) -> bool {
    matches!(
        operation,
        Operation::Deploy { .. }
            | Operation::Attach { .. }
            | Operation::Settle { .. }
            | Operation::ForgetComputes { .. }
            | Operation::AttachPci { .. }
            | Operation::DeployCompute { .. }
    )
}

fn reports_steps(operation: &Operation) -> bool {
    matches!(operation, Operation::Freeze { .. })
}

fn reports_transfer(operation: &Operation) -> bool {
    matches!(
        operation,
        Operation::ExportBundleArchive { .. } | Operation::UploadArchiveParts { .. }
    )
}

fn reports_output(operation: &Operation) -> bool {
    !matches!(
        operation,
        Operation::Endpoints { .. }
            | Operation::Hello
            | Operation::Scan
            | Operation::PublicPorts
            | Operation::Inspect
            | Operation::PciBind { .. }
            | Operation::PciUnbind { .. }
    )
}

fn expected_deliver(operation: &Operation, frame: &Frame) -> Expected {
    match frame {
        Frame::Result { .. } => Expected::Reply,
        Frame::Error { .. } => Expected::Error,
        Frame::Attached | Frame::Terminal { .. } => Expected::Rejected,
        Frame::Phase { .. } | Frame::Step { .. } if reports_progress(operation) => {
            Expected::Progress
        }
        Frame::Progress { .. } if reports_steps(operation) => Expected::Progress,
        Frame::Transfer { .. } if reports_transfer(operation) => Expected::Progress,
        Frame::Output { .. } if reports_output(operation) => Expected::Progress,
        _ => Expected::Rejected,
    }
}

fn check_deliver(operation: &Operation, frame: Frame) {
    let count = Arc::new(AtomicUsize::new(0));
    let sink = counting_sink(count.clone());
    let expected = expected_deliver(operation, &frame);
    let result = deliver(frame.clone(), operation, Some(&sink));
    match expected {
        Expected::Reply => match result {
            Ok(Some(Ok(reply))) => {
                if let Frame::Result { result } = &frame {
                    assert_eq!(
                        serde_json::to_vec(&reply).unwrap(),
                        serde_json::to_vec(result).unwrap()
                    );
                }
                assert_eq!(count.load(Ordering::Relaxed), 0);
            }
            _ => panic!("Frame::Result must return the reply"),
        },
        Expected::Error => match result {
            Ok(Some(Err(error))) => {
                if let Frame::Error { message } = &frame {
                    assert_eq!(error.to_string(), *message);
                }
                assert_eq!(count.load(Ordering::Relaxed), 0);
            }
            _ => panic!("Frame::Error must return an agent error"),
        },
        Expected::Progress => {
            assert!(
                matches!(result, Ok(None)),
                "an allowed progress frame returns Ok(None)"
            );
            assert_eq!(count.load(Ordering::Relaxed), 1);
        }
        Expected::Rejected => {
            assert!(result.is_err(), "an unexpected frame is a protocol error");
            assert_eq!(count.load(Ordering::Relaxed), 0);
        }
    }
}

fn check_share(share: &Share, stackbox_id: &str, plan: &Plan) {
    let result = share.validate(stackbox_id, plan);
    assert_eq!(result.is_ok(), share.validate(stackbox_id, plan).is_ok());
    if result.is_err() {
        return;
    }
    assert!(
        plan.computes > 0,
        "a valid share only spans multi-node plans"
    );
    let suffixes: Vec<String> = plan
        .nodes
        .iter()
        .filter_map(|spec| suffix(spec.role, spec.index))
        .collect();
    assert!(!share.nodes.is_empty());
    assert!(share.nodes.len() < suffixes.len());
    assert!(share.nodes.iter().all(|node| suffixes.contains(node)));
    assert_eq!(
        share.nodes.iter().any(|node| node == "control"),
        share.ssh_private_key.is_some()
    );
    assert_eq!(
        share.has_control(),
        share.nodes.iter().any(|node| node == "control")
    );
    assert!(share.ssh_public_key.starts_with("ssh-ed25519 "));
    assert!(!share.ssh_public_key.contains(['\'', '\n']));
    let mut carried = share.uplink.segments.clone();
    let mut segments: Vec<String> = NETWORKS
        .iter()
        .map(|(_, network, _)| format!("{stackbox_id}/{network}"))
        .collect();
    carried.sort();
    segments.sort();
    assert_eq!(carried, segments);
    assert!(share.uplink.url.starts_with("wss://"));
    assert_eq!(share.uplink.key.len(), 64);
    assert!(share.uplink.key.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(share.uplink.token.len(), 64);
    assert!(share.uplink.token.bytes().all(|b| b.is_ascii_hexdigit()));
    if !share.uplink.ca.is_empty() {
        assert!(stackbox::link::tls::validate_ca(&share.uplink.ca).is_ok());
    }
}

const SAMPLE_PLAN: &str = r#"{
    "components": ["keystone", "glance", "placement", "neutron", "nova"],
    "computes": 1,
    "nodes": [
        {"role": "control", "cpus": 4, "memory_mib": 6656, "disk_mib": 20480, "container_disk_mib": 32768},
        {"role": "compute", "index": 1, "cpus": 2, "memory_mib": 3072, "disk_mib": 20480, "container_disk_mib": 32768}
    ],
    "memory_mib": 9728,
    "disk_mib": 172032,
    "warnings": []
}"#;

fuzz_target!(|data: &[u8]| {
    // Each protocol type parses arbitrary bytes without panicking and round-trips if parsed.
    let _request: Option<Request> = parse_roundtrip!(Request, data);
    let _operation: Option<Operation> = parse_roundtrip!(Operation, data);
    let _frame: Option<Frame> = parse_roundtrip!(Frame, data);
    let _reply: Option<Reply> = parse_roundtrip!(Reply, data);
    let _terminal: Option<TerminalFrame> = parse_roundtrip!(TerminalFrame, data);

    // A whole input that is a Share is validated against a sample Plan.
    if let Some(share) = parse_roundtrip!(Share, data)
        && let Ok(plan) = serde_json::from_str::<Plan>(SAMPLE_PLAN)
    {
        check_share(&share, "dev", &plan);
    }

    // Line-oriented combination input:
    //   0: Operation JSON, 1: Frame JSON, 2: Share JSON, 3: Plan JSON, 4: stackbox id.
    let lines: Vec<&[u8]> = data.split(|&byte| byte == b'\n').collect();
    if lines.len() >= 2
        && let (Some(operation), Some(frame)) = (
            parse_roundtrip!(Operation, lines[0]),
            parse_roundtrip!(Frame, lines[1]),
        )
    {
        check_deliver(&operation, frame);
    }
    if lines.len() >= 4
        && let (Some(share), Some(plan)) = (
            parse_roundtrip!(Share, lines[2]),
            parse_roundtrip!(Plan, lines[3]),
        )
    {
        let id = lines
            .get(4)
            .map(|line| String::from_utf8_lossy(line).trim().to_owned())
            .filter(|id| !id.is_empty())
            .unwrap_or_else(|| "dev".to_owned());
        check_share(&share, &id, &plan);
    }
});
