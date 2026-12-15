//! The patch table the end-of-life kolla-ansible tags take: one entry per task file change.

use super::releases;

/// One change to a file in a tag's kolla-ansible tree. Every end-of-life tag needs the same
/// guest-kernel compatibility as a maintained branch, but lays its tasks out differently:
/// `master` creates each bridge with the `openvswitch_bridge` module, while the tags of ussuri
/// through zed call `kolla_ensure_openvswitch_configured`, and the `other_config` loop arrived
/// with yoga (14.11.0). Each entry therefore names the text it replaces instead of assuming
/// the maintained branch's task, and the applier fails when the file is not the reviewed one.
#[derive(serde::Serialize)]
pub(super) struct LegacyPatch {
    /// What the change achieves, named when the file does not match it.
    aim: &'static str,
    /// File below `share/kolla-ansible/ansible`.
    file: &'static str,
    /// Text to replace; it must occur exactly once.
    from: &'static str,
    /// Its replacement. Already present means the patch has been applied.
    to: String,
}

/// The bridge task every end-of-life tag needs, inserted before Kolla's own "Ensuring OVS
/// bridge is properly setup". Kolla's helper (`ovs_ensure_configured.sh` in the tag's
/// openvswitch-db-server image) runs a plain `ovs-vsctl add-br`, which asks for a kernel
/// (system) datapath; the guest kernel has no openvswitch module, so the bridge would never
/// get a datapath. Creating it with `datapath_type={{ ovs_datapath }}` (netdev) leaves the
/// same state the maintained branch gets from its `openvswitch_bridge` patch. Kolla's helper
/// then finds the bridge and only adds the port.
///
/// `kolla_container_engine` first appears in the zed tag (15.6.0), where it is `docker`; the
/// older tags run docker only, so the default covers them.
const LEGACY_BRIDGE_TASK: &str = r#"- name: Create the stackbox's bridges with the userspace datapath
  become: true
  command: "{{ (kolla_container_engine | default('docker')) }} exec openvswitch_db ovs-vsctl --may-exist add-br {{ item }} -- set Bridge {{ item }} datapath_type={{ ovs_datapath }}"
  loop: "{{ neutron_bridge_name.split(',') }}"
  when:
    - inventory_hostname in groups["network"]
      or (inventory_hostname in groups["compute"] and computes_need_external_bridge | bool )

"#;

/// The `other_config` item the maintained branch's loop carries, which the ussuri to xena tags
/// do not have yet.
const LEGACY_HW_OFFLOAD_ITEM: &str = "    - { col: \"other_config\", name: \"hw-offload\", value: true, state: \"{{ 'present' if openvswitch_hw_offload | bool else 'absent' }}\" }\n";
/// The same userspace-TSO item the maintained branch's loop carries. Only compute-only VMs:
/// on the network node it breaks the router and DHCP ports and the stackbox link.
const LEGACY_TSO_LOOP_ITEM: &str = "    - { col: \"other_config\", name: \"userspace-tso-enable\", value: true, state: \"{{ 'present' if ovs_datapath == 'netdev' and inventory_hostname in groups['compute'] and inventory_hostname not in groups['network'] else 'absent' }}\" }\n";

/// The ussuri to xena "Set system-id" task, which the tags after it replaced with a
/// `kolla_toolbox` loop.
const LEGACY_SYSTEM_ID_TASK: &str = "- name: Set system-id\n  become: true\n  command: docker exec openvswitch_vswitchd ovs-vsctl set Open_vSwitch . external_ids:system-id={{ openvswitch_system_id }}\n";
/// Userspace TSO for those tags, as their own task after the system-id one.
const LEGACY_TSO_TASK: &str = r#"
- name: Enable userspace TSO on compute hosts
  become: true
  command: docker exec openvswitch_vswitchd ovs-vsctl set Open_vSwitch . other_config:userspace-tso-enable=true
  when:
    - ovs_datapath == 'netdev'
    - inventory_hostname in groups['compute']
    - inventory_hostname not in groups['network']
"#;

/// The patches an end-of-life tag takes, in the order they are applied.
pub(super) fn legacy_patches(release: &releases::ReleaseInfo) -> Vec<LegacyPatch> {
    // The `other_config` loop (with the hw-offload item) arrived with yoga's tag; ussuri to
    // xena set their one item in the "Set system-id" task instead. Keyed on the series rather
    // than the ref, which a fetched branch listing can change.
    let other_config_loop = matches!(release.series.as_str(), "yoga" | "zed");
    let mut patches = vec![LegacyPatch {
        aim: "OVS bridge datapath",
        file: "roles/openvswitch/tasks/post-config.yml",
        from: "- name: Ensuring OVS bridge is properly setup\n",
        to: format!("{LEGACY_BRIDGE_TASK}- name: Ensuring OVS bridge is properly setup\n"),
    }];
    patches.push(if other_config_loop {
        LegacyPatch {
            aim: "userspace TSO",
            file: "roles/openvswitch/tasks/post-config.yml",
            from: LEGACY_HW_OFFLOAD_ITEM,
            to: format!("{LEGACY_HW_OFFLOAD_ITEM}{LEGACY_TSO_LOOP_ITEM}"),
        }
    } else {
        LegacyPatch {
            aim: "userspace TSO",
            file: "roles/openvswitch/tasks/post-config.yml",
            from: LEGACY_SYSTEM_ID_TASK,
            to: format!("{LEGACY_SYSTEM_ID_TASK}{LEGACY_TSO_TASK}"),
        }
    });
    if !other_config_loop {
        // The tags before yoga also install `drpm`, which dnf5 dropped: Rocky 10 has no such
        // package, and delta RPMs were an optimization these guests never needed.
        patches.push(LegacyPatch {
            aim: "deltarpm",
            file: "roles/baremetal/tasks/install.yml",
            from: "- name: Install deltarpm packages\n  package:\n    name: drpm\n    state: present\n    update_cache: yes\n  become: True\n  when: ansible_facts.os_family == 'RedHat'\n",
            to: "# stackbox: dnf5 dropped delta RPMs, and Rocky 10 has no drpm package.\n".into(),
        });
    }
    patches.push(LegacyPatch {
        // A control VM alone has no compute host yet; the stackbox's globals say so, and the first
        // compute joins later without redeploying the control plane.
        aim: "no-compute precheck",
        file: "roles/nova-cell/tasks/precheck.yml",
        from: "  when:\n    - groups[nova_cell_compute_group] | length < 1\n    - not nova_compute_ironic.enabled | bool\n",
        to: "  when:\n    - groups[nova_cell_compute_group] | length < 1\n    - not nova_compute_ironic.enabled | bool\n    - not (stackbox_no_computes | default(false))\n".into(),
    });
    patches.push(LegacyPatch {
        // The same kernel has no openvswitch module; stackboxes run OVS with the userspace datapath.
        aim: "netdev datapath",
        file: "roles/openvswitch/tasks/config-host.yml",
        from: "- name: Load and persist openvswitch module\n",
        to: "- name: Load and persist openvswitch module\n  when: ovs_datapath == 'system'\n"
            .into(),
    });
    patches.push(LegacyPatch {
        // Nova loads br_netfilter with modprobe; this kernel has the filter built in and no
        // modprobe. The whole task block keeps the marker unique: the file repeats the bare
        // `when` clause on the tasks that follow.
        aim: "br_netfilter",
        file: "roles/nova-cell/tasks/config-host.yml",
        from: "- name: Load and persist br_netfilter module\n  include_role:\n    name: module-load\n  vars:\n    modules:\n      - { name: br_netfilter }\n  when:\n    - inventory_hostname in groups[nova_cell_compute_group]\n",
        to: "- name: Load and persist br_netfilter module\n  include_role:\n    name: module-load\n  vars:\n    modules:\n      - { name: br_netfilter }\n  when:\n    - false\n    - inventory_hostname in groups[nova_cell_compute_group]\n".into(),
    });
    patches.push(LegacyPatch {
        // The images these tags pull print a collection-version warning in the toolbox
        // before Ansible's JSON document. The module parses the whole output, so the warning
        // fails a task that otherwise succeeded. Keep the document alone; any other preamble
        // line is dropped the same way.
        aim: "toolbox output preamble",
        file: "library/kolla_toolbox.py",
        from: "        json_output = client.exec_start(job)\n\n        try:\n            output = json.loads(json_output)\n",
        to: "        json_output = client.exec_start(job)\n        # Ansible can print warnings (an unsupported collection, for one) ahead of the JSON\n        # document; the module parses the output as a whole. Keep the document alone.\n        marker = b'{' if isinstance(json_output, bytes) else '{'\n        start = json_output.find(marker)\n        if start > 0:\n            json_output = json_output[start:]\n\n        try:\n            output = json.loads(json_output)\n".into(),
    });
    patches
}
