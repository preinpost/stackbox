use super::gpu::{gpu_host_install_script, gpu_pci_seed_script, simulated_inventory_check};
use super::*;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn images_published_for_follows_the_arch_each_release_publishes() {
    for release in ["2026.2", "2026.1", "2025.2", "2025.1", "2024.2", "2024.1"] {
        let info = releases::info(release);
        assert!(images_published_for("x86_64", &info), "{release} x86_64");
        assert!(!images_published_for("arm64", &info), "{release} arm64");
        assert!(!images_published_for("riscv64", &info), "{release} riscv64");
        assert!(!images_published_for("", &info), "{release} empty");
    }
    for release in ["2026.2", "2026.1", "2025.2", "2025.1"] {
        assert!(
            images_published_for("aarch64", &releases::info(release)),
            "{release} aarch64"
        );
    }
    assert!(!images_published_for("aarch64", &releases::info("2024.2")));
    assert!(!images_published_for("aarch64", &releases::info("2024.1")));
}

/// Runs the removal the stackbox sends for `nova.conf` through a real shell, so the test sees
/// what the guest's shell does with a managed file, an operator's file and no file.
#[test]
fn nova_global_is_removed_only_when_the_stackbox_wrote_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nova.conf");
    let path = path.to_str().unwrap();
    let remove = |path: &str| {
        let status = Command::new("sh")
            .args(["-c", &remove_managed_nova_global(path)])
            .status()
            .unwrap();
        assert!(status.success(), "{status}");
    };

    // A file the stackbox wrote carries the marker on its first line and goes.
    let device = GuestPciDevice {
        bdf: "0000:00:05.0".into(),
        vendor_id: "10de".into(),
        product_id: "1eb8".into(),
        iommu_group: 3,
    };
    let managed = config::nova_global_conf(&[device]).unwrap();
    std::fs::write(path, managed).unwrap();
    remove(path);
    assert!(!std::path::Path::new(path).exists());

    // An operator's own nova.conf stays, even though it is not empty.
    std::fs::write(path, "[DEFAULT]\ndebug = true\n").unwrap();
    remove(path);
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "[DEFAULT]\ndebug = true\n"
    );

    // A marker that is not on the first line does not count.
    std::fs::write(path, format!("[DEFAULT]\n{}\n", config::NOVA_GLOBAL_MARKER)).unwrap();
    remove(path);
    assert!(std::path::Path::new(path).exists());

    // With no file at all the removal succeeds.
    std::fs::remove_file(path).unwrap();
    remove(path);
}

/// The guest's VFIO nodes belong to the nova_libvirt group, 42427, and no one else may
/// open them: the prepare script and the one Kolla runs at deploy both set `0660`.
#[test]
fn the_guest_vfio_nodes_are_group_42427_and_0660() {
    let script = include_str!("../../guest/stackbox/stackbox-vfio-prepare");
    assert!(script.contains("chown root:42427"), "{script}");
    assert!(script.contains("chmod 0660"), "{script}");
    assert!(!script.contains("0666"), "{script}");
    let deploy = include_str!("mod.rs");
    let vfio_line = deploy
        .lines()
        .find(|line| line.starts_with("if [ -e /dev/vfio/vfio ]; then chown root:42427"))
        .unwrap_or_default();
    assert!(vfio_line.contains("chmod 0660"), "{vfio_line}");
}

/// Walks `<<'PY'` blocks and rejects an opener inside another block.
fn assert_heredocs_do_not_nest(script: &str) {
    let mut open = false;
    for line in script.lines() {
        let trimmed = line.trim();
        if trimmed == "PY" {
            open = false;
            continue;
        }
        if trimmed.ends_with("<<'PY'") {
            assert!(!open, "nested python heredoc in generated script");
            open = true;
        }
    }
    assert!(!open, "unterminated python heredoc in generated script");
}

#[test]
fn skyline_verification_logs_in_on_the_internal_apiserver() {
    let with = verify_script(
        &["keystone", "glance", "skyline"].map(String::from),
        1,
        OPENSTACK_RELEASE,
        None,
    );
    assert!(with.contains("Skyline 로그인 확인"));
    assert!(with.contains("kolla_internal_vip_address"));
    assert!(with.contains("\"$skyline/api/v1/login\""));
    assert!(with.contains(r#"\"domain\": \"Default\", \"username\": \"admin\""#));
    assert!(with.contains("skyline login returned $status"));
    let without = verify_script(
        &["keystone", "glance"].map(String::from),
        1,
        OPENSTACK_RELEASE,
        None,
    );
    assert!(!without.contains("api/v1/login"));
}

#[test]
fn a_failure_after_configure_also_names_configure_as_the_resume_point() {
    let after = resume_hint("demo", Phase::Deploy);
    assert_eq!(
        after,
        "phase 'deploy' failed; resume with `stackbox deploy demo --from deploy`; if you changed the configuration, resume with `stackbox deploy demo --from configure`"
    );
    assert!(resume_hint("demo", Phase::Verify).contains("--from configure"));
    assert!(resume_hint("demo", Phase::Prechecks).contains("--from configure"));
    let before = resume_hint("demo", Phase::Configure);
    assert_eq!(
        before,
        "phase 'configure' failed; resume with `stackbox deploy demo --from configure`"
    );
    assert!(!resume_hint("demo", Phase::Install).contains("configuration"));
}

#[test]
fn only_a_release_whose_tooling_predates_the_guest_python_installs_its_own() {
    assert_eq!(
        python_command(&releases::info(OPENSTACK_RELEASE)),
        "python3"
    );
    assert_eq!(python_command(&releases::info("2021.1")), "python3.9");
    // Both 2024.x series run their tooling on the guest's 3.12.
    for release in ["2024.1", "2024.2"] {
        assert_eq!(python_command(&releases::info(release)), "python3");
        assert!(!python_setup(&releases::info(release)).contains("uv"));
    }

    // An end-of-life series needs a minor the guest distribution does not ship, so the
    // installer places it itself instead of asking for a golden-image rebuild.
    let legacy = python_setup(&releases::info("2020.1"));
    assert!(legacy.contains("python=python3.8"), "{legacy}");
    assert!(legacy.contains("/opt/python3.8/bin/python3.8"), "{legacy}");
    assert!(legacy.contains("/usr/local/bin/python3.8"), "{legacy}");
    // The prefix used to be doubled, pointing at /opt/pythonpython3.8/bin/pythonpython3.8.
    assert!(!legacy.contains("pythonpython"), "{legacy}");
    assert!(
        legacy.contains("UV_PYTHON_INSTALL_DIR=/opt/stackbox-python"),
        "{legacy}"
    );
    assert!(
        legacy.contains("/opt/stackbox-uv/bin/uv python install 3.8"),
        "{legacy}"
    );
    assert!(
        legacy.contains(r#"python="$(/opt/stackbox-uv/bin/uv python find 3.8"#),
        "{legacy}"
    );
    // uv comes from a venv of its own: Rocky refuses pip into the system interpreter.
    assert!(
        legacy.contains("python3 -m venv /opt/stackbox-uv"),
        "{legacy}"
    );
    assert!(
        legacy.contains(r#"step "Python 3.8 준비 (uv)""#),
        "{legacy}"
    );
    // Without uv the installer stops instead of building a venv from the wrong Python.
    assert!(legacy.contains("which uv could not install"), "{legacy}");

    // A current release runs on the guest's own python3 and carries none of that.
    let current = python_setup(&releases::info(OPENSTACK_RELEASE));
    assert!(current.contains("python=python3"), "{current}");
    assert!(!current.contains("uv"), "{current}");
    assert!(!current.contains("stackbox-python"), "{current}");
    assert!(!install_script(&releases::info(OPENSTACK_RELEASE)).contains("uv"));
    // The failure names both hosts uv needs: PyPI for uv itself, GitHub for the Python.
    assert!(legacy.contains("pypi.org"), "{legacy}");
    assert!(legacy.contains("github.com"), "{legacy}");
}

#[test]
fn a_legacy_series_installs_the_ansible_its_quickstart_asks_for() {
    // The tags do not declare Ansible; each series' quickstart installs this range into
    // the same venv (doc/source/user/quickstart.rst at the tag).
    for (release, spec) in [
        ("2020.1", "ansible>=2.8,<2.10"),
        ("2020.2", "ansible>=2.9,<2.10"),
        ("2021.1", "ansible>=2.9,<3.0"),
        ("2021.2", "ansible>=2.10,<5.0"),
        ("2022.1", "ansible>=4,<6"),
        ("2022.2", "ansible>=4,<6"),
    ] {
        let info = releases::info(release);
        assert_eq!(info.ansible, spec);
        let script = install_script(&info);
        assert!(
            script.contains(&format!(r#"/opt/kolla/bin/pip install -q "{spec}""#)),
            "{release}: {script}"
        );
        // The range is part of the stamp, so a venv built before it gets rebuilt.
        assert!(
            script.contains(&format!(
                r#"stamp="{release} {} {spec} jinja2<3.1 markupsafe<3 $python""#,
                info.reference
            )),
            "{release}: {script}"
        );
        // Ansible 2.9/2.10 call Jinja2's removed `environmentfilter`; the 3.0 line keeps it.
        assert!(
            script.contains(r#"pip install -q "ansible>=2" "Jinja2<3.1" "MarkupSafe<3""#)
                || script.contains(r#""Jinja2<3.1" "MarkupSafe<3""#),
            "{release}: {script}"
        );
    }
    // A maintained branch declares Ansible itself and keeps the stamp it had.
    let current = install_script(&releases::info(OPENSTACK_RELEASE));
    assert!(!current.contains(r#"pip install -q "ansible"#), "{current}");
    assert!(
        current.contains(&format!(
            r#"stamp="{release} stable/{release} $python""#,
            release = OPENSTACK_RELEASE
        )),
        "{current}"
    );
}

#[test]
fn install_deps_runs_only_where_the_launcher_has_it() {
    // yoga (14.11.0) added the subcommand for its Galaxy collections.
    for release in ["2022.2", "2022.1"] {
        let script = install_script(&releases::info(release));
        assert!(
            script.contains("\nkolla-ansible install-deps\n"),
            "{release}: {script}"
        );
    }
    // Older tags ship their roles in-tree and answer the subcommand with usage (exit 3).
    for release in ["2021.2", "2021.1", "2020.2", "2020.1"] {
        let script = install_script(&releases::info(release));
        assert!(
            !script.contains("\nkolla-ansible install-deps\n"),
            "{release}: {script}"
        );
        assert!(script.contains("install-deps 생략"), "{release}: {script}");
    }
    assert!(
        install_script(&releases::info(OPENSTACK_RELEASE))
            .contains("\nkolla-ansible install-deps\n")
    );
}

#[test]
fn an_end_of_life_galaxy_collection_is_installed_from_its_surviving_tag() {
    for (release, series, tag) in [("2022.2", "zed", "zed-eol"), ("2022.1", "yoga", "yoga-eol")] {
        let script = install_script(&releases::info(release));
        // The tag's requirements.yml names a branch the collection deleted at end of life.
        assert!(
            script.contains(&format!(r#"marker = "version: stable/{series}""#)),
            "{release}: {script}"
        );
        assert!(
            script.contains(&format!(r#"if "version: {tag}" not in text:"#)),
            "{release}: {script}"
        );
        // It runs before the Galaxy step that reads the file.
        let rewrite = script.find("ansible-collection-kolla 참조 교체").unwrap();
        let deps = script.find("\nkolla-ansible install-deps\n").unwrap();
        assert!(rewrite < deps, "{release}: {script}");
    }
    // The tags before yoga have no requirements.yml; a maintained branch's names a branch
    // the collection still publishes. Neither rewrites anything.
    for release in ["2021.2", "2021.1", "2020.2", "2020.1", "2024.1", "2026.2"] {
        let script = install_script(&releases::info(release));
        assert!(!script.contains("requirements.yml"), "{release}: {script}");
    }
}

#[test]
fn the_galaxy_ref_rewrite_is_idempotent_and_fails_loudly() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("requirements.yml");
    // `requirements.yml` at tag 15.6.0, byte for byte.
    let requirements = "---\ncollections:\n  - name: https://opendev.org/openstack/ansible-collection-kolla\n    type: git\n    version: stable/zed\n";
    std::fs::write(&file, requirements).unwrap();
    let program = python_program(&galaxy_ref_step(&releases::info("2022.2"))).replace(
        &format!("{VENV}/share/kolla-ansible"),
        &dir.path().display().to_string(),
    );
    let Some(result) = run_python(&program) else {
        return;
    };
    result.unwrap_or_else(|error| panic!("{error}"));
    let rewritten = std::fs::read_to_string(&file).unwrap();
    assert_eq!(rewritten, requirements.replace("stable/zed", "zed-eol"));
    // The venv keeps the rewritten file, so a retry must not trip over it.
    if let Some(result) = run_python(&program) {
        result.unwrap_or_else(|error| panic!("{error}"));
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), rewritten);
    // A release whose file is not the reviewed one fails the phase instead of letting
    // Galaxy clone a branch that no longer exists.
    std::fs::write(&file, requirements.replace("stable/zed", "stable/wallaby")).unwrap();
    let error = run_python(&program).unwrap().unwrap_err();
    assert!(
        error.contains("unexpected kolla-ansible requirements.yml"),
        "{error}"
    );
}

#[test]
fn the_interpreter_is_resolved_before_the_venv_joins_path() {
    // On a retry {VENV}/bin still holds the previous venv's python3.8. Resolving after the
    // export stamps a bare name that never matches, and the script then deletes the venv
    // and the only interpreter with it (exit 127).
    let script = install_script(&releases::info("2020.1"));
    let resolve = script.find("python=python3.8").unwrap();
    let stamp = script.find(r#"stamp="2020.1 10.4.0"#).unwrap();
    let export = script.find("export PATH=/opt/kolla/bin:$PATH").unwrap();
    assert!(resolve < stamp && stamp < export, "{script}");
    assert_eq!(
        script.matches("export PATH=/opt/kolla/bin").count(),
        1,
        "{script}"
    );
    // Whatever PATH the retry starts from, the stamp keeps the absolute interpreter.
    assert!(
        script.contains("python=$(command -v \"$python\")"),
        "{script}"
    );
}

/// The Python program a generated script runs to patch the tree.
fn python_program(script: &str) -> &str {
    script
        .split_once(" - <<'PY'\n")
        .unwrap()
        .1
        .split_once("\nPY")
        .unwrap()
        .0
}

/// Runs a generated patch program, returning its failure output when it fails. A host
/// without python3 skips the test: the guest always has it.
fn run_python(program: &str) -> Option<Result<(), String>> {
    let mut child = match Command::new("python3")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            eprintln!("python3 unavailable, skipping the patch test: {error}");
            return None;
        }
    };
    child
        .stdin
        .take()
        .unwrap()
        .write_all(program.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    Some(
        output
            .status
            .success()
            .then_some(())
            .ok_or_else(|| String::from_utf8_lossy(&output.stderr).into_owned()),
    )
}

/// Copies a tag's task files into a fresh tree at the paths the installer patches.
fn task_tree(tag: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (fixture, path) in [
        (
            "openvswitch-post-config.yml",
            "roles/openvswitch/tasks/post-config.yml",
        ),
        (
            "openvswitch-config-host.yml",
            "roles/openvswitch/tasks/config-host.yml",
        ),
        (
            "nova-cell-precheck.yml",
            "roles/nova-cell/tasks/precheck.yml",
        ),
        (
            "nova-cell-config-host.yml",
            "roles/nova-cell/tasks/config-host.yml",
        ),
    ] {
        let target = dir.path().join(path);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(format!("tests/fixtures/kolla/{tag}/{fixture}"), &target).unwrap();
    }
    // The tags before yoga carry this task; later ones do not.
    let baremetal = format!("tests/fixtures/kolla/{tag}/baremetal-install.yml");
    if std::path::Path::new(&baremetal).exists() {
        let target = dir.path().join("roles/baremetal/tasks/install.yml");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(&baremetal, &target).unwrap();
    }
    // Every end-of-life tag ships the toolbox module; a maintained branch's fixture set
    // needs none.
    let toolbox = format!("tests/fixtures/kolla/{tag}/kolla_toolbox.py");
    if std::path::Path::new(&toolbox).exists() {
        let target = dir.path().join("library/kolla_toolbox.py");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::copy(&toolbox, &target).unwrap();
    }
    dir
}

#[test]
fn maintained_releases_keep_the_install_script_they_had() {
    // The end-of-life work must not change the install for a maintained release: these
    // fixtures pin what the stackbox generates for one now, so a change there shows up here.
    // Compared with the script this branch deployed before the work, the 2026.2 fixture
    // differs only in the interpreter handling the older series needed: the old
    // template's `/opt/pythonpython3` typo is fixed (the variable already held `python3`),
    // `python` is resolved to an absolute path before the stamp, and `PATH` is exported
    // after it so a retry keeps the venv.
    for (release, fixture) in [
        (
            "2026.2",
            include_str!("../../tests/fixtures/kolla/install-2026.2.sh"),
        ),
        (
            "2024.1",
            include_str!("../../tests/fixtures/kolla/install-2024.1.sh"),
        ),
    ] {
        assert_eq!(install_script(&releases::info(release)), fixture);
    }
    // The kolla-ansible invocations of a maintained branch keep the environment they had;
    // only a legacy tag's bash launcher needs VIRTUAL_ENV.
    let current = releases::info(OPENSTACK_RELEASE);
    assert!(!deploy_script(&current).contains("VIRTUAL_ENV"));
    assert!(!kolla_ansible("prechecks", &current).contains("VIRTUAL_ENV"));
    let legacy = releases::info("2020.1");
    assert!(deploy_script(&legacy).contains("VIRTUAL_ENV=/opt/kolla"));
    assert!(kolla_ansible("prechecks", &legacy).starts_with("VIRTUAL_ENV=/opt/kolla PATH="));
    assert!(install_script(&legacy).contains("export VIRTUAL_ENV=/opt/kolla"));
}

#[test]
fn the_2024_series_install_from_the_refs_that_still_exist() {
    // 2024.1 kept an unmaintained branch, and its requirements.yml already names it.
    let first = releases::info("2024.1");
    assert_eq!(first.reference, "unmaintained/2024.1");
    let script = install_script(&first);
    assert!(
        script.contains("kolla-ansible@unmaintained/2024.1"),
        "{script}"
    );
    assert!(script.contains("constraints/upper/2024.1"), "{script}");
    assert!(!script.contains("stable/2024.1"), "{script}");
    // Its bash launcher needs VIRTUAL_ENV, and its requirements leave Ansible out: the
    // installer adds ansible-core 2.16, which supports the guest's Python 3.12.
    assert!(script.contains("python=python3\n"), "{script}");
    assert!(script.contains("export VIRTUAL_ENV=/opt/kolla"), "{script}");
    assert!(
        script.contains(r#"/opt/kolla/bin/pip install -q "ansible-core>=2.16,<2.17""#),
        "{script}"
    );
    assert!(!script.contains("Jinja2<3.1"), "{script}");

    // 2024.2's branch is gone: install its last tag, and rewrite the collection branch its
    // requirements.yml names to the last tagged commit of that branch.
    let last = releases::info("2024.2");
    assert_eq!(last.reference, "2024.2-eol");
    let script = install_script(&last);
    assert!(script.contains("kolla-ansible@2024.2-eol"), "{script}");
    assert!(script.contains("constraints/upper/2024.2"), "{script}");
    assert!(
        script.contains("stable/2024.2 → 6.3.0"),
        "the Galaxy ref is not rewritten: {script}"
    );
    assert!(script.contains("version: stable/2024.2"), "{script}");
    // It is a maintained tree, so none of the end-of-life tooling applies.
    assert!(!script.contains("Jinja2<3.1"), "{script}");
    assert!(!script.contains("libxcrypt-compat"), "{script}");
}

#[test]
fn the_maintained_branch_patches_still_apply() {
    let info = releases::info(OPENSTACK_RELEASE);
    let dir = task_tree("current");
    let program = python_program(&install_script(&info)).replace(
        &format!("{VENV}/share/kolla-ansible/ansible"),
        &dir.path().display().to_string(),
    );
    if let Some(result) = run_python(&program) {
        result.unwrap_or_else(|error| panic!("{error}"));
    }
    let read = |path: &str| std::fs::read_to_string(dir.path().join(path)).unwrap();
    let post = read("roles/openvswitch/tasks/post-config.yml");
    assert!(post.contains("datapath_type={{ ovs_datapath }}"), "{post}");
    assert!(post.contains("userspace-tso-enable"), "{post}");
    assert!(
        read("roles/openvswitch/tasks/config-host.yml").contains("when: ovs_datapath == 'system'")
    );
    assert!(read("roles/nova-cell/tasks/precheck.yml").contains("stackbox_no_computes"));
    assert!(read("roles/nova-cell/tasks/config-host.yml").contains("    - false\n"));
}

#[test]
fn an_end_of_life_tag_is_patched_against_its_own_task_files() {
    for entry in releases::LEGACY {
        let info = releases::info(entry.release);
        let dir = task_tree(entry.kolla);
        let program = kernel_patches(&info, &dir.path().display().to_string());
        let Some(result) = run_python(python_program(&program)) else {
            return;
        };
        result.unwrap_or_else(|error| panic!("{}: {error}", entry.release));
        let read = |path: &str| std::fs::read_to_string(dir.path().join(path)).unwrap();
        let first = read("roles/openvswitch/tasks/post-config.yml");

        // The bridge is created with the stackbox's datapath type before Kolla's own task adds
        // the port; Kolla's helper would have created a kernel (system) datapath.
        assert!(
            first.contains("datapath_type={{ ovs_datapath }}"),
            "{}",
            entry.release
        );
        assert!(
            first.find("--may-exist add-br").unwrap()
                < first
                    .find("- name: Ensuring OVS bridge is properly setup")
                    .unwrap()
        );
        assert_eq!(
            first
                .matches("- name: Ensuring OVS bridge is properly setup")
                .count(),
            1,
            "{}",
            entry.release
        );

        // One userspace-TSO setting: the loop item on yoga/zed, a task of its own before.
        assert_eq!(
            first.matches("userspace-tso-enable").count(),
            1,
            "{}",
            entry.release
        );
        if matches!(entry.kolla, "14.11.0" | "15.6.0") {
            assert!(
                first.contains("    - { col: \"other_config\", name: \"userspace-tso-enable\""),
                "{}",
                entry.release
            );
        } else {
            assert!(
                first.contains("other_config:userspace-tso-enable=true"),
                "{}",
                entry.release
            );
        }

        let precheck = read("roles/nova-cell/tasks/precheck.yml");
        assert!(
            precheck.contains("- not (stackbox_no_computes | default(false))"),
            "{}",
            entry.release
        );
        let hosts = read("roles/nova-cell/tasks/config-host.yml");
        assert!(hosts.contains("- name: Load and persist br_netfilter module\n  include_role:\n    name: module-load\n  vars:\n    modules:\n      - { name: br_netfilter }\n  when:\n    - false\n"), "{}", entry.release);
        assert!(
            read("roles/openvswitch/tasks/config-host.yml").contains(
                "- name: Load and persist openvswitch module\n  when: ovs_datapath == 'system'\n"
            ),
            "{}",
            entry.release
        );
        // dnf5 dropped delta RPMs; the tags that still install drpm lose the task.
        if matches!(entry.kolla, "10.4.0" | "11.4.0" | "12.8.0" | "13.9.0") {
            let baremetal = read("roles/baremetal/tasks/install.yml");
            assert!(!baremetal.contains("name: drpm"), "{}", entry.release);
            assert!(
                baremetal.contains("# stackbox: dnf5 dropped delta RPMs"),
                "{}",
                entry.release
            );
        }

        // The toolbox's Ansible prints warnings before the JSON document it returns, and
        // the module parses the whole output. The preamble is dropped, not an error.
        let toolbox = read("library/kolla_toolbox.py");
        assert!(
            toolbox.contains("start = json_output.find(marker)"),
            "{}",
            entry.release
        );
        assert_eq!(
            toolbox
                .matches("json_output = client.exec_start(job)")
                .count(),
            1,
            "{}",
            entry.release
        );

        // A retry after a failed phase finds the files patched and changes nothing.
        let Some(result) = run_python(python_program(&program)) else {
            return;
        };
        result.unwrap_or_else(|error| panic!("{} retry: {error}", entry.release));
        assert_eq!(
            read("roles/openvswitch/tasks/post-config.yml"),
            first,
            "{}",
            entry.release
        );
    }
}

#[test]
fn generated_scripts_parse_with_optional_service_verification_local() {
    let components = [
        "keystone",
        "glance",
        "placement",
        "horizon",
        "skyline",
        "neutron",
        "nova",
    ]
    .map(String::from);
    let exposure = |port_base| Exposure {
        host: "localhost".into(),
        bind: [127, 0, 0, 1].into(),
        port_base,
    };
    let (from, to) = (exposure(15000), exposure(15010));
    let info = releases::info(OPENSTACK_RELEASE);
    let scripts = [
        install_script(&info),
        post_deploy_script(&components, false, &info),
        post_deploy_script(&components, true, &info),
        verify_script(&components, 1, OPENSTACK_RELEASE, None),
        verify_script(&components, 2, OPENSTACK_RELEASE, None),
        verify_script(&components, 0, OPENSTACK_RELEASE, None),
        verify_script(
            &components,
            1,
            OPENSTACK_RELEASE,
            Some(&crate::model::GpuConfig {
                mode: crate::model::GpuMode::Simulated,
                count: 4,
                ..Default::default()
            }),
        ),
        verify_script(
            &components,
            2,
            OPENSTACK_RELEASE,
            Some(&crate::model::GpuConfig {
                mode: crate::model::GpuMode::Mtty,
                count: 24,
                ..Default::default()
            }),
        ),
        settle_script(None, &components, None, &[]),
        settle_script(Some((&from, &to)), &components, None, &[]),
        forget_computes_script(&components),
        forget_computes_script(&components[..2]),
        OVS_EXTEND_START_SCRIPT.to_owned(),
        include_str!("../../guest/stackbox/stackbox-external").to_owned(),
        include_str!("../../guest/stackbox/stackbox-identity").to_owned(),
        // Deploying a stackbox and adding a compute read the guest's address the same way.
        identity_command(),
        // The deploy waits for OVS and the compute prepares its links: both poll commands
        // that keep writing after the answer is known.
        deploy_script(&info),
        RESTART_OVS_AGENT.to_owned(),
        verify_compute_script("stackbox-compute-1", true),
        // A compute booted from a template recreates the containers it inherited.
        wipe_template_script("stackbox-compute-2", None).unwrap(),
        // Every end-of-life series installs from its last tag on its own Python, with the
        // libcrypt and Jinja2 fixes its interpreter and Ansible need.
        install_script(&releases::info("2022.2")),
        install_script(&releases::info("2022.1")),
        install_script(&releases::info("2021.2")),
        install_script(&releases::info("2021.1")),
        install_script(&releases::info("2020.2")),
        install_script(&releases::info("2020.1")),
    ];
    for script in scripts {
        // AGENTS.md: under `set -o pipefail` a reader that stops at its first match
        // (`grep -q`, `grep -m`) or a `| head` closes the pipe, and the command still
        // writing the other end (ssh, docker, ldconfig) fails the whole pipeline.
        // `awk ... exit` is the same early close: awk stops reading its input at the first record.
        for reader in ["grep -q", "grep -m", "| head", "exit }", "exit}", "exit;"] {
            assert!(!script.contains(reader), "{reader} in:\n{script}");
        }
        let mut child = Command::new("bash")
            .arg("-n")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(script.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    // A heredoc opener inside another heredoc's body only fails inside the guest,
    // where nothing points at the generated script.
    for script in [
        install_script(&info),
        post_deploy_script(&components, false, &info),
        post_deploy_script(&components, true, &info),
        verify_script(&components, 1, OPENSTACK_RELEASE, None),
        verify_script(&components, 2, OPENSTACK_RELEASE, None),
        settle_script(None, &components, None, &[]),
        forget_computes_script(&components),
    ] {
        assert_heredocs_do_not_nest(&script);
    }

    // The legacy install asks for its tag, its Python and its series' constraints.
    let legacy = install_script(&releases::info("2021.1"));
    assert!(legacy.contains("kolla-ansible@12.8.0"), "{legacy}");
    assert!(legacy.contains("python=python3.9"));
    assert!(legacy.contains("constraints/upper/wallaby"));
    // Rocky 10 keeps libcrypt.so.1 in libxcrypt-compat, which uv's CPython links.
    assert!(
        legacy.contains("dnf install -y -q libxcrypt-compat"),
        "{legacy}"
    );
    // `--version` only exists from yoga's launcher on; the older tags print usage and fail.
    for release in ["2020.1", "2020.2", "2021.1", "2021.2"] {
        let script = install_script(&releases::info(release));
        assert!(
            script.contains("kolla-ansible --help >/dev/null"),
            "{release}: {script}"
        );
        assert!(
            !script.contains("kolla-ansible --version"),
            "{release}: {script}"
        );
    }
    for release in ["2022.1", "2022.2"] {
        let script = install_script(&releases::info(release));
        assert!(
            script.contains("kolla-ansible --version"),
            "{release}: {script}"
        );
        assert!(
            !script.contains("kolla-ansible --help"),
            "{release}: {script}"
        );
    }
    // A maintained branch keeps the version check and needs none of the legacy fixes.
    let current = install_script(&releases::info(OPENSTACK_RELEASE));
    assert!(current.contains("kolla-ansible --version"), "{current}");
    for absent in [
        "libxcrypt-compat",
        "Jinja2<3.1",
        "stackbox patch for this release",
    ] {
        assert!(!current.contains(absent), "{absent}: {current}");
    }

    // A restarted OVS container can leave the control's agent dead; the expansion revives it.
    assert!(RESTART_OVS_AGENT.contains("docker restart neutron_openvswitch_agent"));

    // The agent check reads the host's own agents: `--agent-type` takes names that differ
    // between client versions, and a rejected filter looked like a dead agent.
    let verify = verify_compute_script("stackbox-compute-2", true);
    assert!(verify.contains(r#"-c "Agent Type" -c Alive"#));
    assert!(!verify.contains("--agent-type"));

    // A template's containers carry its hostname; the copy drops the ones that are not its
    // own, so Kolla's OVS agent registers under this VM and not the source one.
    let wipe = wipe_template_script("stackbox-compute-2", None).unwrap();
    assert!(wipe.contains(r#"if [ -n "$h" ] && [ "$h" != "$me" ]"#));
    assert!(wipe.contains(r#"docker rm -f "$c""#));
    // The host's own OVS containers carry the stackbox's network state, not a copy's identity.
    assert!(wipe.contains("openvswitch_db | openvswitch_vswitchd) continue"));

    // A control VM alone deploys as a multi-node stackbox: its external network is physnet2
    // on br-ex, and the computes that join later keep the same layout.
    let control_only = Topology::from_nodes(&[stackbox::StackboxNode {
        name: "dev-control".into(),
        role: Some(stackbox::Role::Control),
        index: None,
        status: "running".into(),
        memory_mib: 6656,
        ip: Some("10.254.0.10".into()),
    }])
    .unwrap();
    assert!(control_only.multinode());
    assert!(post_deploy_script(&components, control_only.multinode(), &info).contains("physnet2"));
    let alone = verify_script(&components, 0, OPENSTACK_RELEASE, None);
    assert!(alone.contains("no compute VM yet") && !alone.contains("nova-compute is not up"));

    let verify = verify_script(&components, 1, OPENSTACK_RELEASE, None);
    assert!(
        !verify.contains("ssh "),
        "all-in-one verification must not require distributed SSH keys"
    );
    assert!(verify.contains("ip netns exec \"qrouter-$router_id\""));
    assert!(verify.contains("nova-compute is not up"));
    assert!(verify.contains("cirros-0.6.3-aarch64-disk.img"));
    // The instance follows compute-1's architecture, which may differ from the control VM's.
    assert!(verify.contains("arch=${instance_arch:-$(uname -m)}"));
    assert!(verify.contains("--property hw_architecture=$arch"));
    for script in [
        install_script(&releases::info(OPENSTACK_RELEASE)),
        verify_script(&components, 1, OPENSTACK_RELEASE, None),
        verify_script(&components, 2, OPENSTACK_RELEASE, None),
        post_deploy_script(&components, false, &info),
        post_deploy_script(&components, true, &info),
    ] {
        assert!(script.contains("step \""), "a phase script reports no step");
    }
    assert!(!settle_script(None, &components, None, &[]).contains("endpoint set"));
    assert!(!settle_script(Some((&from, &from)), &components, None, &[]).contains("endpoint set"));
}

#[test]
fn a_control_template_copy_forgets_only_the_computes_and_settles_without_them() {
    let components = ["keystone", "glance", "placement", "neutron", "nova"].map(String::from);
    let script = forget_computes_script(&components);
    for expected in [
        "ssh-keygen -R stackbox-compute-1 ",
        "ssh-keygen -R 10.254.0.13 ",
        "$os compute service delete \"$id\"",
        "conn.placement.delete_resource_provider(rp)",
        // A GPU stackbox's child providers hang off a compute's, and Placement refuses to
        // delete a provider with children: the reverse name order deletes them first.
        "key=lambda provider: provider.name,",
        "reverse=True,",
        "nova-manage cell_v2 delete_host --cell_uuid \"$cell\" --host \"$host\"",
        "$os network agent delete \"$id\"",
    ] {
        assert!(script.contains(expected), "{expected}");
    }
    // Nothing of the control VM's own matches.
    assert!(!script.contains("stackbox-control"));
    let without = forget_computes_script(&components[..2]);
    assert!(!without.contains("compute service") && !without.contains("network agent"));

    // The inventory test, run against the inventories it tells apart.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("inventory");
    let template = "[control]\ncontrol01\n\n[network]\nnetwork01\n\n[compute]\ncompute01\n\n[monitoring]\nmonitoring01\n\n[storage]\nstorage01\n\n[deployment]\nlocalhost\n";
    let check = |inventory: &str| {
        std::fs::write(&path, inventory).unwrap();
        Command::new("bash")
            .arg("-c")
            .arg(no_compute_hosts(&path.display().to_string()))
            .status()
            .unwrap()
            .success()
    };
    let compute = config::Compute {
        name: "demo-compute-1".into(),
        hostname: "stackbox-compute-1".into(),
        address: "10.254.0.11".into(),
    };
    assert!(check(
        &config::multinode_inventory(template, "stackbox-control", &[], &BTreeMap::new()).unwrap()
    ));
    assert!(!check(
        &config::multinode_inventory(template, "stackbox-control", &[compute], &BTreeMap::new())
            .unwrap()
    ));
    assert!(!check("[control]\nlocalhost\n\n[compute]\nlocalhost\n"));
    assert!(settle_script(None, &components, None, &[]).contains("no compute VM yet"));
}

#[test]
fn each_published_port_maps_to_its_kolla_variable_at_its_own_offset() {
    let exposure = Exposure {
        host: "stackbox.example".into(),
        bind: [127, 0, 0, 1].into(),
        port_base: 15000,
    };
    let all: Vec<String> = crate::model::COMPONENTS
        .iter()
        .map(|c| c.id.to_owned())
        .collect();
    let urls = exposure.urls(Some(&all));
    // Every published port is listed and has a Kolla variable to be written into globals.yml.
    let ports: Vec<_> = crate::model::COMPONENTS
        .iter()
        .flat_map(|c| c.public.iter())
        .collect();
    assert_eq!(urls.len(), ports.len());
    for port in &ports {
        assert!(
            public_url_variable(port.id).is_some(),
            "{} has no kolla variable",
            port.id
        );
    }
    // Heat's API and CFN ports, and Skyline's console, keep distinct offsets.
    assert_eq!(urls["heat"], "http://stackbox.example:15009");
    assert_eq!(urls["heat-cfn"], "http://stackbox.example:15010");
    assert_eq!(urls["barbican"], "http://stackbox.example:15011");
    assert_eq!(urls["designate"], "http://stackbox.example:15012");
    assert_eq!(urls["magnum"], "http://stackbox.example:15013");
    assert_eq!(urls["skyline"], "http://stackbox.example:15014");
    assert_eq!(urls["skyline-console"], "http://stackbox.example:15015");
    assert_eq!(
        public_url_variable("heat-cfn"),
        Some("heat_cfn_public_base_endpoint")
    );
    assert_eq!(
        public_url_variable("skyline-console"),
        Some("skyline_console_public_endpoint")
    );
}

#[test]
fn rebinding_moves_whole_host_port_prefixes_and_keeps_paths() {
    let exposure = |host: &str, port_base| Exposure {
        host: host.into(),
        bind: [127, 0, 0, 1].into(),
        port_base,
    };
    let map = rebind_map(
        &exposure("localhost", 15000),
        &exposure("stackbox.example", 15020),
    );
    assert_eq!(
        map["http://localhost:15000"],
        "http://stackbox.example:15020"
    );
    assert_eq!(
        map["http://localhost:15005"],
        "http://stackbox.example:15025"
    );
    assert_eq!(
        map.len(),
        crate::model::COMPONENTS
            .iter()
            .map(|c| c.public.len())
            .sum::<usize>()
    );
    // Run the generated rewrite against a stub client and globals.yml.
    let dir = tempfile::tempdir().unwrap();
    let script = settle_script(
        Some((&exposure("localhost", 15000), &exposure("localhost", 15020))),
        &["keystone".into(), "glance".into()],
        None,
        &[],
    );
    let python = script
        .split("python3 - <<'PY'\n")
        .nth(1)
        .and_then(|rest| rest.split("\nPY\n").next())
        .unwrap()
        .replace("/etc/kolla", &dir.path().display().to_string())
        .replace(
            "/opt/osc/bin/openstack",
            &dir.path().join("openstack").display().to_string(),
        );
    std::fs::write(
        dir.path().join("globals.yml"),
        "keystone_public_url: \"http://localhost:15000\"\nglance_public_endpoint: \"http://localhost:15001\"\nkolla_internal_vip_address: \"10.254.0.2\"\n",
    )
    .unwrap();
    let calls = dir.path().join("calls");
    let stub = format!(
        "#!/bin/sh\necho \"$@\" >> {calls}\ncase \"$1 $2\" in\n  'endpoint list') echo '[{{\"ID\":\"k\",\"Service Name\":\"keystone\",\"URL\":\"http://localhost:15000\"}},{{\"ID\":\"n\",\"Service Name\":\"nova\",\"URL\":\"http://localhost:15005/v2.1\"}},{{\"ID\":\"o\",\"Service Name\":\"other\",\"URL\":\"http://localhost:150001\"}}]' ;;\nesac\n",
        calls = calls.display()
    );
    let client = dir.path().join("openstack");
    std::fs::write(&client, stub).unwrap();
    std::fs::set_permissions(&client, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let output = Command::new("python3")
        .args(["-c", &python])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let calls = std::fs::read_to_string(calls).unwrap();
    assert!(calls.contains("endpoint set --url http://localhost:15020 k"));
    assert!(calls.contains("endpoint set --url http://localhost:15025/v2.1 n"));
    assert!(!calls.contains(" o\n"), "{calls}");
    let globals = std::fs::read_to_string(dir.path().join("globals.yml")).unwrap();
    assert!(globals.contains("keystone_public_url: \"http://localhost:15020\""));
    assert!(globals.contains("glance_public_endpoint: \"http://localhost:15021\""));
    assert!(globals.contains("10.254.0.2"));
}
#[test]
fn the_mdev_probe_tells_a_missing_type_from_a_used_one() {
    // No mtty-1 type: the compute booted the stock kernel.
    assert_eq!(mdev_probe("absent\n"), MdevProbe::Absent);
    assert_eq!(
        mdev_probe("available 24\nin-use 0\n"),
        MdevProbe::Devices {
            available: 24,
            in_use: 0
        }
    );
    // An instance already holds an mdev, so fewer are free; the type still offers 24.
    assert_eq!(
        mdev_probe("available 23\nin-use 1\n"),
        MdevProbe::Devices {
            available: 23,
            in_use: 1
        }
    );
    // Anything else is unreadable, so check_mdev refuses instead of guessing a count.
    assert_eq!(mdev_probe(""), MdevProbe::Unreadable);
    assert_eq!(mdev_probe("available 24\n"), MdevProbe::Unreadable);
    assert_eq!(mdev_probe("available\nin-use\n"), MdevProbe::Unreadable);
    // The probe travels inside ssh's single quotes, so it may not carry one itself.
    assert!(!MDEV_PROBE.contains('\''), "{MDEV_PROBE}");
    assert!(MDEV_PROBE.contains("/sys/bus/mdev/devices"));
}
/// The `<<'PY'` programs a verification script carries, in order.
fn python_blocks(script: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut current: Option<String> = None;
    for line in script.lines() {
        match &mut current {
            None if line.contains("<<'PY'") => current = Some(String::new()),
            None => {}
            Some(block) if line.trim() == "PY" => blocks.push(current.take().unwrap()),
            Some(block) => {
                block.push_str(line);
                block.push('\n');
            }
        }
    }
    assert!(current.is_none(), "unterminated python heredoc");
    blocks
}
/// The GPU verify script installs the fake nvidia-smi through a quoted heredoc; the
/// whole script must still be valid shell.
#[cfg(unix)]
#[test]
fn the_gpu_verify_script_is_valid_shell() {
    let components = ["keystone", "glance", "placement", "neutron", "nova"].map(String::from);
    let dir = tempfile::tempdir().unwrap();
    for gpu in [
        crate::model::GpuConfig {
            mode: crate::model::GpuMode::Simulated,
            count: 2,
            ..Default::default()
        },
        crate::model::GpuConfig {
            mode: crate::model::GpuMode::Mtty,
            count: 1,
            ..Default::default()
        },
    ] {
        let script = verify_script(&components, 1, OPENSTACK_RELEASE, Some(&gpu));
        // The verification instance gets the same installer a user would pass.
        assert!(script.contains("--user-data \"$user_data\""), "{script}");
        assert!(script.contains("nvsmi_device_v11.dtd"), "{script}");
        assert!(script.contains("<nvidia_smi_log>"), "{script}");
        let path = dir.path().join("verify.sh");
        std::fs::write(&path, &script).unwrap();
        let status = std::process::Command::new("sh")
            .arg("-n")
            .arg(&path)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "the {gpu:?} verify script is not valid shell"
        );
    }
}

fn simulated_gpu_with(devices: u32) -> crate::model::GpuConfig {
    crate::model::GpuConfig {
        mode: crate::model::GpuMode::Simulated,
        count: 2,
        devices: Some(devices),
        ..Default::default()
    }
}

fn compute_hosts(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("stackbox-compute-{i}")).collect()
}

fn assert_bash_parses_without_early_close(script: &str) {
    for reader in ["grep -q", "grep -m", "| head", "exit }", "exit}", "exit;"] {
        assert!(!script.contains(reader), "{reader} in:\n{script}");
    }
    let mut child = Command::new("bash")
        .arg("-n")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}\n{script}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_gpu_pci_seed_and_host_install_exist_only_for_simulated_and_are_wired_in() {
    let gpu = simulated_gpu_with(2);
    let mtty = crate::model::GpuConfig {
        mode: crate::model::GpuMode::Mtty,
        ..Default::default()
    };
    let hosts = compute_hosts(2);
    for none_like in [None, Some(&mtty)] {
        assert!(gpu_pci_seed_script(none_like, &hosts).is_empty());
        assert!(gpu_host_install_script(none_like, &hosts).is_empty());
        assert!(gpu_compute_setup_script(none_like, &hosts).is_empty());
    }
    assert!(gpu_pci_seed_script(Some(&gpu), &[]).is_empty());
    let seed = gpu_pci_seed_script(Some(&gpu), &hosts);
    let install = gpu_host_install_script(Some(&gpu), &hosts);
    assert!(seed.contains("python3 - 2 'stackbox-compute-1' 'stackbox-compute-2' <<'PY'"));
    assert!(
        !seed.contains("-e MYSQL_PWD=") && !seed.contains("\"MYSQL_PWD=\""),
        "no password on a command line: {seed}"
    );
    for host in &hosts {
        assert!(install.contains(&format!(
            "ssh -o BatchMode=yes -o ConnectTimeout=10 {host} 'bash -s'"
        )));
        assert!(install.contains(&format!("[ \"$(hostname -s)\" = '{host}' ]")));
    }
    assert!(install.contains("/usr/bin/nvidia-smi"));
    assert!(install.contains("/etc/stackbox-gpu/meta.json"));
    for script in [
        &seed,
        &install,
        &gpu_compute_setup_script(Some(&gpu), &hosts),
    ] {
        assert_bash_parses_without_early_close(script);
    }
    // An unexpected host name never reaches a command line.
    assert!(gpu_host_install_script(Some(&gpu), &["x; reboot".to_owned()]).contains("exit 1"));
    assert!(!gpu_host_install_script(Some(&gpu), &["x; reboot".to_owned()]).contains("reboot"));

    // Deploy: after the advertisement; settle: only once every nova-compute is up.
    let components = ["keystone", "glance", "placement", "neutron", "nova"].map(String::from);
    let verify = verify_script(&components, 2, OPENSTACK_RELEASE, Some(&gpu));
    assert!(
        verify.find("Placement 리소스 프로바이더 광고").unwrap()
            < verify.find("nova.pci_devices").unwrap()
    );
    assert!(verify.contains("compute VM에 nvidia-smi 설치"));
    assert_bash_parses_without_early_close(&verify);
    let nova = ["keystone", "glance", "nova"].map(String::from);
    let settle = settle_script(None, &nova, Some(&gpu), &hosts);
    let up = settle.find("echo \"nova OK\"\n").unwrap();
    let seeded = settle.find("nova.pci_devices").unwrap();
    let installed = settle.find("compute VM에 nvidia-smi 설치").unwrap();
    let end = settle.find("echo \"services answer\"").unwrap();
    assert!(
        up < seeded && seeded < installed && installed < end,
        "{settle}"
    );
    assert!(
        settle[installed..end].trim_end().ends_with("fi"),
        "{settle}"
    );
    assert_bash_parses_without_early_close(&settle);
    for plain in [
        settle_script(None, &nova, None, &hosts),
        settle_script(None, &nova, Some(&mtty), &hosts),
        settle_script(None, &nova, Some(&gpu), &[]),
    ] {
        assert!(!plain.contains("nova.pci_devices"), "{plain}");
        assert!(!plain.contains("nvidia-smi"), "{plain}");
    }
}

/// Runs the seed program against a fake `docker` that plays MariaDB: the compute node is
/// unknown on the first query of each host, and `missing` hosts never appear. Returns the
/// program's result and the fake's log directory.
#[cfg(unix)]
fn run_pci_seed_with_passwords(
    gpu: &crate::model::GpuConfig,
    hosts: &[String],
    missing: Option<&str>,
    count: Option<&str>,
    passwords_yml: &str,
) -> (std::process::Output, tempfile::TempDir) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    std::fs::write(dir.path().join("passwords.yml"), passwords_yml).unwrap();
    let docker = bin.join("docker");
    std::fs::write(
        &docker,
        r#"#!/bin/sh
n=$(cat "$FAKE_LOG/count" 2>/dev/null || echo 0)
n=$((n + 1))
echo "$n" > "$FAKE_LOG/count"
printf '%s\n' "$@" > "$FAKE_LOG/call$n.argv"
[ "$MYSQL_PWD" = s3cr3t-pw ] && echo yes > "$FAKE_LOG/call$n.env"
cat > "$FAKE_LOG/call$n.sql"
if grep 'FROM compute_nodes' "$FAKE_LOG/call$n.sql" >/dev/null; then
  host=$(sed -n "s/.*hypervisor_hostname = '\([^']*\)' OR.*/\1/p" "$FAKE_LOG/call$n.sql")
  [ "$host" = "$FAKE_MISSING" ] && exit 0
  if [ -f "$FAKE_LOG/seen-$host" ]; then echo "${host##*-}7"; else : > "$FAKE_LOG/seen-$host"; fi
elif grep 'COUNT(\*)' "$FAKE_LOG/call$n.sql" >/dev/null; then
  echo "$FAKE_COUNT"
fi
"#,
    )
    .unwrap();
    std::fs::set_permissions(&docker, std::fs::Permissions::from_mode(0o755)).unwrap();
    let script = gpu_pci_seed_script(Some(gpu), hosts);
    let args_line = script
        .lines()
        .find(|line| line.starts_with("python3 - "))
        .unwrap();
    let args: Vec<String> = args_line
        .trim_end_matches(" <<'PY'")
        .split(' ')
        .skip(2)
        .map(|word| word.trim_matches('\'').to_owned())
        .collect();
    let program = python_blocks(&script)
        .remove(0)
        .replace(
            "/etc/kolla/passwords.yml",
            dir.path().join("passwords.yml").to_str().unwrap(),
        )
        .replace("time.sleep(5)", "time.sleep(0)");
    let program_path = dir.path().join("seed.py");
    std::fs::write(&program_path, program).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let output = Command::new("python3")
        .arg(&program_path)
        .args(&args)
        .env("PATH", path)
        .env("FAKE_LOG", dir.path())
        .env("FAKE_MISSING", missing.unwrap_or("-"))
        .env(
            "FAKE_COUNT",
            count.unwrap_or(&gpu.device_count().to_string()),
        )
        .output()
        .unwrap();
    (output, dir)
}

#[cfg(unix)]
fn run_pci_seed(
    gpu: &crate::model::GpuConfig,
    hosts: &[String],
    missing: Option<&str>,
    count: Option<&str>,
) -> (std::process::Output, tempfile::TempDir) {
    run_pci_seed_with_passwords(
        gpu,
        hosts,
        missing,
        count,
        "other: x\ndatabase_password: s3cr3t-pw\nkeystone_database_password: no\n",
    )
}

#[cfg(unix)]
#[test]
fn the_pci_seed_program_upserts_each_device_and_keeps_the_password_off_argv() {
    let gpu = simulated_gpu_with(2);
    let hosts = compute_hosts(1);
    let (output, dir) = run_pci_seed(&gpu, &hosts, None, None);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains("stackbox-compute-1: 2 PCI device(s) seeded (compute node 17)"));
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    // (b) the first lookup found nothing; the retry resolved the id.
    assert!(read("call1.sql").contains("FROM compute_nodes"));
    assert!(read("call2.sql").contains("FROM compute_nodes"));
    // (c) both devices in one statement batch, with the exact column values.
    let insert = read("call3.sql");
    for expected in [
        "INSERT INTO pci_devices",
        "NULL, 0, '", // deleted_at NULL, deleted 0
        ", 17, '0000:84:00.0', '10de', '20b0', 'type-PF', 'pci_0000_84_00_0', 'label_10de_20b0', 'available', NULL, '{}', NULL, 0, NULL)",
        ", 17, '0000:85:00.0', '10de', '20b0', 'type-PF', 'pci_0000_85_00_0', 'label_10de_20b0', 'available', NULL, '{}', NULL, 0, NULL)",
        "ON DUPLICATE KEY UPDATE updated_at = UTC_TIMESTAMP()",
        "status = IF(instance_uuid IS NULL, 'available', status)",
    ] {
        assert!(insert.contains(expected), "{expected}\n{insert}");
    }
    // The row uuid is the deterministic v5 of the host and address.
    let uuid = uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        b"stackbox-pci:stackbox-compute-1:0000:84:00.0",
    );
    assert!(insert.contains(&format!("'{uuid}'")), "{insert}");
    // (d) the count check ran after the writes.
    let count = read("call4.sql");
    assert!(count.contains("COUNT(*) FROM pci_devices WHERE compute_node_id = 17 AND deleted = 0 AND address IN ('0000:84:00.0', '0000:85:00.0')"));
    // (a) the password travels in the environment only.
    for call in 1..=4 {
        let argv = read(&format!("call{call}.argv"));
        assert!(
            argv.contains("MYSQL_PWD\n") && !argv.contains("s3cr3t"),
            "{argv}"
        );
        assert!(argv.contains("-i\n-e\nMYSQL_PWD\nmariadb\nsh\n-c\n"));
        assert!(argv.contains("exec mariadb -uroot -D nova -N -B"));
        assert!(argv.contains("exec mysql -uroot -D nova -N -B"));
        assert_eq!(read(&format!("call{call}.env")).trim(), "yes");
    }
    assert!(!stdout.contains("s3cr3t") && !stderr.contains("s3cr3t"));
    // Quoted values and inline comments in passwords.yml still decode to the bare password.
    for yaml in [
        "database_password: \"s3cr3t-pw\" # generated\n",
        "database_password: 's3cr3t-pw' # generated\n",
        "database_password: s3cr3t-pw # generated\n",
    ] {
        let (out, d) = run_pci_seed_with_passwords(&gpu, &hosts, None, None, yaml);
        assert!(
            out.status.success(),
            "{yaml}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(d.path().join("call1.env"))
                .unwrap()
                .trim(),
            "yes"
        );
    }
}

#[cfg(unix)]
#[test]
fn the_pci_seed_program_fails_on_a_missing_compute_node_or_a_short_count() {
    let gpu = simulated_gpu_with(2);
    let hosts = compute_hosts(2);
    let (output, dir) = run_pci_seed(&gpu, &hosts, Some("stackbox-compute-2"), None);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no nova.compute_nodes row for: stackbox-compute-2"),
        "{stderr}"
    );
    assert!(!stderr.contains("s3cr3t"));
    // Nothing was written for the hosts that did resolve.
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if name.ends_with(".sql") {
            let sql = std::fs::read_to_string(dir.path().join(&name)).unwrap();
            assert!(!sql.contains("INSERT INTO"), "{name}");
        }
    }
    let (output, _) = run_pci_seed(&gpu, &hosts[..1], None, Some("1"));
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("1 of 2 seeded PCI devices are active"),
        "{stderr}"
    );
}

/// Every `<<'PY'` program of a GPU stackbox's verify script must still parse as Python after
/// `format!` has turned `{{` into `{`.
#[test]
fn the_gpu_verify_script_holds_valid_python() {
    let components = ["keystone", "glance", "placement", "neutron", "nova"].map(String::from);
    for gpu in [
        crate::model::GpuConfig {
            mode: crate::model::GpuMode::Simulated,
            count: 4,
            ..Default::default()
        },
        crate::model::GpuConfig {
            mode: crate::model::GpuMode::Mtty,
            count: 2,
            ..Default::default()
        },
    ] {
        let script = verify_script(&components, 2, OPENSTACK_RELEASE, Some(&gpu));
        let blocks = python_blocks(&script);
        // The simulated script advertises, seeds the PCI table, checks and allocates; mtty checks
        // and allocates.
        let expected = match gpu.mode {
            crate::model::GpuMode::Simulated => 4,
            crate::model::GpuMode::Mtty => 2,
        };
        assert_eq!(blocks.len(), expected, "{script}");
        for block in blocks {
            assert_python_parses(&block);
        }
    }
    // `add-compute` advertises a new compute's providers with a script of its own.
    let advertise = gpu_advertise_script(
        Some(&crate::model::GpuConfig {
            mode: crate::model::GpuMode::Simulated,
            count: 6,
            devices: Some(2),
            ..Default::default()
        }),
        &["stackbox-compute-2".to_owned()],
    );
    for block in python_blocks(&advertise) {
        assert_python_parses(&block);
    }
}

/// The same scripts are one shell program each; `bash -n` parses them without running
/// anything, which catches a quoting slip before it reaches a deployment.
#[test]
fn the_gpu_scripts_parse_as_shell() {
    let components = ["keystone", "glance", "placement", "neutron", "nova"].map(String::from);
    let shaped = crate::model::GpuConfig {
        mode: crate::model::GpuMode::Simulated,
        count: 6,
        devices: Some(2),
        traits: Some(vec!["CUSTOM_MAAS".into(), "CUSTOM_SRIOV".into()]),
        resource_class: Some("PGPU".into()),
    };
    let scripts = [
        verify_script(&components, 2, OPENSTACK_RELEASE, Some(&shaped)),
        verify_script(
            &components,
            2,
            OPENSTACK_RELEASE,
            Some(&crate::model::GpuConfig {
                mode: crate::model::GpuMode::Mtty,
                count: 24,
                ..Default::default()
            }),
        ),
        gpu_advertise_script(
            Some(&shaped),
            &[
                "stackbox-compute-1".to_owned(),
                "stackbox-compute-2".to_owned(),
            ],
        ),
        // The same stackbox on a release whose nova-compute carries stackbox's backport.
        verify_script(
            &components,
            2,
            "2026.1",
            Some(&crate::model::GpuConfig {
                mode: crate::model::GpuMode::Mtty,
                count: 2,
                ..Default::default()
            }),
        ),
    ];
    for script in scripts {
        let output = match Command::new("bash")
            .args(["-n", "-c", script.as_str()])
            .output()
        {
            Ok(output) => output,
            Err(error) => {
                eprintln!("bash unavailable, skipping the gpu shell test: {error}");
                return;
            }
        };
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stderr),
            script
        );
    }
}

fn assert_python_parses(block: &str) {
    let mut child = match Command::new("python3")
        .args([
            "-c",
            "import sys; compile(sys.stdin.read(), 'block', 'exec')",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            eprintln!("python3 unavailable, skipping the gpu script test: {error}");
            return;
        }
    };
    child
        .stdin
        .take()
        .unwrap()
        .write_all(block.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_simulated_gpu_advertises_a_child_provider_per_fake_gpu() {
    let gpu = crate::model::GpuConfig {
        mode: crate::model::GpuMode::Simulated,
        count: 5,
        devices: Some(2),
        ..Default::default()
    };
    let hosts = [
        "stackbox-compute-1".to_owned(),
        "stackbox-compute-2".to_owned(),
    ];
    let script = gpu_advertise_script(Some(&gpu), &hosts);
    for expected in [
        // A provider per fake card, under the name a vGPU deployment's Nova would use.
        "stackbox-compute-1_pci_0000_84_00_0=3",
        "stackbox-compute-1_pci_0000_85_00_0=2",
        "stackbox-compute-2_pci_0000_84_00_0=3",
        "stackbox-compute-2_pci_0000_85_00_0=2",
        // The child hangs off the compute's own provider, never the root's inventory.
        "\"parent_provider_uuid\": providers[host]",
        "\"resource_provider_generation\": generation",
        "\"/resource_providers/\" + uuid + \"/inventories\"",
        "\"/resource_providers/\" + uuid + \"/traits\"",
        "\"traits\": traits",
        "\"total\": total",
        "\"max_unit\": total",
        "\"allocation_ratio\": 1.0",
        "OpenStack-API-Version\": \"placement 1.14\"",
        // A create at 1.14 answers 201 with an empty body and Location, so the uuid
        // comes from the body, the header or a name lookup, never from the body alone.
        "uuid = created.get(\"uuid\")",
        "location.rstrip(\"/\").rsplit(\"/\", 1)[-1]",
        "uuid = named(name)",
        // A provider takes only traits the trait table holds; a fresh Placement has
        // none of stackbox's CUSTOM_* names.
        "call(\"PUT\", \"/traits/\" + trait)",
        // A request stackbox can shape: class and traits the flavor will ask for.
        "python3 - VGPU \"CUSTOM_STACKBOX_VGPU\"",
        "time.sleep(5)",
    ] {
        assert!(script.contains(expected), "{expected}\n{script}");
    }
    // A stackbox that named its own contract advertises that one.
    let custom = crate::model::GpuConfig {
        mode: crate::model::GpuMode::Simulated,
        count: 1,
        traits: Some(vec!["CUSTOM_MAAS".into(), "CUSTOM_SRIOV".into()]),
        resource_class: Some("PGPU".into()),
        ..Default::default()
    };
    let script = gpu_advertise_script(Some(&custom), &hosts[..1]);
    assert!(
        script.contains("python3 - PGPU \"CUSTOM_MAAS,CUSTOM_SRIOV\""),
        "{script}"
    );
    assert!(
        script.contains("stackbox-compute-1_pci_0000_84_00_0=1"),
        "{script}"
    );
    // The mediated device's providers are Nova's; stackbox advertises nothing for them.
    assert!(
        gpu_advertise_script(
            Some(&crate::model::GpuConfig {
                mode: crate::model::GpuMode::Mtty,
                count: 1,
                ..Default::default()
            }),
            &hosts
        )
        .is_empty()
    );
    assert!(gpu_advertise_script(None, &hosts).is_empty());
}

#[test]
fn a_gpu_stackbox_verifies_its_providers_flavor_and_allocation() {
    let components = ["keystone", "glance", "placement", "neutron", "nova"].map(String::from);
    let simulated = crate::model::GpuConfig {
        mode: crate::model::GpuMode::Simulated,
        count: 4,
        ..Default::default()
    };
    let script = verify_script(&components, 1, OPENSTACK_RELEASE, Some(&simulated));
    for expected in [
        // Advertised first, then checked: both name the child providers of the stackbox.
        "GPU(simulated) Placement 리소스 프로바이더 광고",
        "stackbox-compute-1_pci_0000_84_00_0=4",
        "GPU(simulated) 자식 리소스 프로바이더 확인",
        "\"parent_provider_uuid\"",
        "carries %s on its root provider",
        "lacks trait(s)",
        // The flavor asks for the standard class and the trait; the instance's
        // allocation must land on a provider this stackbox advertised.
        "stackbox.vgpu",
        "resources:VGPU=1",
        "trait:CUSTOM_STACKBOX_VGPU=required",
        "$os flavor set stackbox.vgpu",
        "which this stackbox did not advertise",
        "$work/gpu-providers",
        "/allocations/",
        // An oversubscribed request is refused by the scheduler, with the fault to show
        // it came from placement rather than from anywhere else.
        "GPU(simulated) 재고를 넘는 요청",
        "--property resources:VGPU=5",
        "grep \"No valid host\" >/dev/null",
        "was refused with NoValidHost",
    ] {
        assert!(script.contains(expected), "{expected}");
    }
    // Only the mediated device has a libvirt hostdev to look for.
    assert!(!script.contains("type='mdev'"));
    // A stackbox that asked for no trait writes none into its flavor.
    let bare = crate::model::GpuConfig {
        mode: crate::model::GpuMode::Simulated,
        count: 1,
        traits: Some(vec![]),
        ..Default::default()
    };
    let script = verify_script(&components, 1, OPENSTACK_RELEASE, Some(&bare));
    assert!(script.contains("--property resources:VGPU=1 stackbox.vgpu"));
    assert!(!script.contains("trait:CUSTOM_STACKBOX_VGPU"));

    let mtty = crate::model::GpuConfig {
        mode: crate::model::GpuMode::Mtty,
        count: 24,
        ..Default::default()
    };
    let script = verify_script(&components, 2, OPENSTACK_RELEASE, Some(&mtty));
    for expected in [
        "GPU(mtty)",
        "stackbox.vgpu",
        "resources:VGPU=1",
        "stackbox-compute-1,stackbox-compute-2 \"$placement\"",
        "stackbox-compute-1 stackbox-compute-2",
        "$os flavor set stackbox.vgpu",
        "type='mdev'",
        "docker exec nova_libvirt",
        "inventory on %d compute resource(s)",
    ] {
        assert!(script.contains(expected), "{expected}");
    }
    // The mediated device's inventory is Nova's, so stackbox neither advertises nor
    // oversubscribes it; the flavor carries no trait the driver does not set.
    assert!(
        !script.contains("Placement 리소스 프로바이더 광고"),
        "{script}"
    );
    assert!(!script.contains("stackbox.vgpu-full"), "{script}");
    assert!(!script.contains("trait:VGPU"));
    // 2026.2 is the first release whose nova has the mtty support itself, so this stackbox's
    // container needs no backport and the verification asks for none.
    assert!(!script.contains("백포트"), "{script}");

    // On an older release stackbox patches nova-compute at start; the verification runs the
    // same hook in `--check` mode on every compute before it boots an instance.
    let backported = verify_script(&components, 2, "2026.1", Some(&mtty));
    for expected in [
        "nova-compute의 Nova mtty 백포트 확인 (2026.1)",
        "docker exec nova_compute sha256sum /var/lib/kolla/venv/lib/python3.12/site-packages/nova/virt/libvirt/config.py /var/lib/kolla/venv/lib/python3.12/site-packages/nova/virt/libvirt/driver.py",
        "sha256sum /etc/stackbox/nova-mtty/2026.1/nova/virt/libvirt/config.py /etc/stackbox/nova-mtty/2026.1/nova/virt/libvirt/driver.py",
        "for host in stackbox-compute-1 stackbox-compute-2; do",
        "nova-compute is not running with stackbox's Nova mtty backport files",
    ] {
        assert!(backported.contains(expected), "{expected}");
    }
    // It is a stackbox's own check: a release stackbox does not patch (2025.1 is patched too,
    // and a simulated GPU never is) must not claim one.
    assert!(
        !verify_script(&components, 2, "2025.1", Some(&simulated)).contains("백포트"),
        "{script}"
    );
    assert!(!verify_script(&components, 2, "2026.1", None).contains("백포트"));
    // A stackbox without a GPU verifies no GPU.
    let plain = verify_script(&components, 1, OPENSTACK_RELEASE, None);
    assert!(!plain.contains("stackbox.vgpu"));
    assert!(!plain.contains("GPU("));
}

/// The `bound=''` block of the mtty check, which asks each compute for its domains' XML.
fn mtty_check(script: &str) -> String {
    let lines: Vec<&str> = script.lines().collect();
    let start = lines
        .iter()
        .position(|line| *line == "bound=''")
        .unwrap_or_else(|| panic!("no mtty check in {script}"));
    let end = lines
        .iter()
        .position(|line| line.starts_with("echo \"mtty mdev is bound"))
        .unwrap_or_else(|| panic!("no mtty check in {script}"));
    assert!(start < end, "{script}");
    lines[start..=end].join("\n")
}

/// Runs the mtty check with a stand-in `ssh` on PATH.
fn run_mtty_check(check: &str, ssh: &str) -> std::process::Output {
    let dir = tempfile::tempdir().unwrap();
    let stand_in = dir.path().join("ssh");
    std::fs::write(&stand_in, ssh).unwrap();
    std::fs::set_permissions(
        &stand_in,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let mut paths = vec![dir.path().to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    Command::new("bash")
        .args(["-c", &format!("set -euo pipefail\n{check}")])
        .env("PATH", std::env::join_paths(paths).unwrap())
        .output()
        .unwrap()
}

/// The compute and agent waits poll OpenStack for minutes. A failing `openstack` must not be
/// hidden behind `|| true`: the timeout names the last error, and a healthy answer still
/// passes. The interval is shortened here; the loop count and the script's interval stay.
#[test]
fn the_compute_wait_reports_the_last_openstack_error() {
    let dir = tempfile::tempdir().unwrap();
    let rc = dir.path().join("admin-openrc.sh");
    std::fs::write(&rc, "").unwrap();
    let fake = dir.path().join("openstack");
    std::fs::write(
        &fake,
        r#"#!/bin/bash
case "$*" in
  *"compute service list"*)
    [ "$FAKE_FAIL" = compute ] && { echo "Missing value auth-url required" >&2; exit 1; }
    echo up ;;
  *"network agent list"*)
    [ "$FAKE_FAIL" = network ] && { echo "Unable to establish connection to https://keystone:5000" >&2; exit 1; }
    echo "Open vSwitch True" ;;
  *) echo "unexpected: $*" >&2; exit 2 ;;
esac
"#,
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let script = verify_compute_script("stackbox-compute-1", true)
        .replace("/etc/kolla/admin-openrc.sh", rc.to_str().unwrap())
        .replace("/opt/osc/bin/openstack", fake.to_str().unwrap())
        .replace("sleep 5", "sleep 0.01");
    let run = |fail: Option<&str>| {
        let mut cmd = Command::new("bash");
        cmd.arg("-c").arg(&script).env_remove("FAKE_FAIL");
        if let Some(fail) = fail {
            cmd.env("FAKE_FAIL", fail);
        }
        cmd.output().unwrap()
    };

    let output = run(None);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        stdout.contains("nova-compute stackbox-compute-1 up"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Open vSwitch agent on stackbox-compute-1 alive"),
        "{stdout}"
    );

    let output = run(Some("compute"));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains(
            "nova-compute stackbox-compute-1 is not up: missing (last error: Missing value auth-url required)"
        ),
        "{stderr}"
    );

    let output = run(Some("network"));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(
        stderr.contains(
            "Open vSwitch agent on stackbox-compute-1 is not alive: missing (last error: Unable to establish connection to https://keystone:5000)"
        ),
        "{stderr}"
    );
}

/// The wait loops keep their error file until the script ends. A run that dies inside the
/// loop (here `set -e` stops it at the pause after a failing openstack call) must not leave
/// that file behind. `mktemp` ignores `TMPDIR` on macOS, so a stand-in `mktemp` puts the
/// file in the test's directory.
#[test]
fn the_compute_wait_removes_its_error_file_when_cut_short() {
    let dir = tempfile::tempdir().unwrap();
    let rc = dir.path().join("admin-openrc.sh");
    std::fs::write(&rc, "").unwrap();
    let fake = dir.path().join("openstack");
    std::fs::write(&fake, "#!/bin/bash\necho boom >&2\nexit 1\n").unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let made = dir.path().join("made");
    std::fs::create_dir(&made).unwrap();
    let mktemp = dir.path().join("mktemp");
    std::fs::write(
        &mktemp,
        format!(
            "#!/bin/bash\np='{}'/err.$$\n: > \"$p\"\necho \"$p\"\n",
            made.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&mktemp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let script = verify_compute_script("stackbox-compute-1", false)
        .replace("/etc/kolla/admin-openrc.sh", rc.to_str().unwrap())
        .replace("/opt/osc/bin/openstack", fake.to_str().unwrap())
        .replace("sleep 5", "false");
    let path = std::env::join_paths(std::iter::once(dir.path().to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    let output = Command::new("bash")
        .arg("-c")
        .arg(&script)
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let left: Vec<_> = std::fs::read_dir(&made)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert!(left.is_empty(), "error files left behind: {left:?}");
}

/// The check runs under `set -euo pipefail` and reads libvirt's XML over ssh. A reader that
/// stops at its first match (`grep -q`) closes the pipe while ssh is still writing the other
/// domains, and ssh's 255 then fails the pipeline through `pipefail` although the mdev is
/// bound: with two stackbox guests up, `deploy --from verify` failed 8 times in 10.
#[test]
fn the_mtty_check_reads_the_libvirt_xml_to_the_end() {
    let components = ["keystone", "glance", "placement", "neutron", "nova"].map(String::from);
    let script = verify_script(
        &components,
        2,
        OPENSTACK_RELEASE,
        Some(&crate::model::GpuConfig {
            mode: crate::model::GpuMode::Mtty,
            count: 24,
            ..Default::default()
        }),
    );
    let check = mtty_check(&script);
    // A stand-in ssh writes a domain that carries an mdev hostdev and then keeps writing
    // the rest, like `virsh dumpxml` of several domains. Leaving early leaves it writing
    // into a closed pipe, which ssh reports as 255.
    let output = run_mtty_check(
        &check,
        r#"trap 'exit 255' PIPE
printf '%s\n' "<domain type='kvm'>" "<devices>"
printf '%s\n' "  <hostdev mode='subsystem' type='mdev' managed='no' model='vfio-pci' display='off'>"
printf '%s\n' "    <source><address uuid='7166abcc-0000-0000-0000-000000000000'/></source>"
printf '%s\n' "  </hostdev></devices></domain>"
# The check has its match by now; a reader that left closes the pipe here.
sleep 0.3
for _ in $(seq 200); do printf '%s\n' "  <interface type='network'/>"; done
"#,
    );
    assert!(
        output.status.success(),
        "the mtty check rejected a domain that carries an mdev hostdev: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout
            .contains("mtty mdev is bound to the instance's libvirt domain on stackbox-compute-1"),
        "{stdout}"
    );
    // A domain without an mdev hostdev still fails the check, so the fix stays a check.
    let output = run_mtty_check(&check, "printf '%s\\n' \"<domain><devices/></domain>\"\n");
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains(
            "no libvirt domain on stackbox-compute-1 stackbox-compute-2 has an mdev hostdev"
        ),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Answer the inventory block's Placement requests: the provider list, then the
/// inventories of each provider it asks about.
fn placement_server(providers: &'static str, inventories: &'static str) -> String {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut path = String::new();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                if let Some(rest) = line.strip_prefix("GET ") {
                    path = rest.split_whitespace().next().unwrap_or("").to_string();
                }
                if line == "\r\n" || line == "\n" {
                    break;
                }
                line.clear();
            }
            let body = if path.starts_with("/resource_providers/") {
                inventories
            } else {
                providers
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://{addr}")
}

/// The inventory line is read as the stackbox's capacity, so it names the class total a
/// compute offers. Reporting the requested count made a 24-device kernel look like 1.
#[test]
fn the_gpu_inventory_log_names_the_class_total_not_the_request() {
    let components = ["keystone", "glance", "placement", "neutron", "nova"].map(String::from);
    let script = verify_script(
        &components,
        1,
        OPENSTACK_RELEASE,
        Some(&crate::model::GpuConfig {
            mode: crate::model::GpuMode::Mtty,
            count: 1,
            ..Default::default()
        }),
    );
    let block = python_blocks(&script).remove(0);
    // Nova discovers the kernel's mdev type as a child provider of the compute, whose
    // inventory covers all 24 devices however many this stackbox requested.
    let placement = placement_server(
        r#"{"resource_providers":[{"uuid":"p1","name":"stackbox-compute-1_mtty_mtty"}]}"#,
        r#"{"inventories":{"VGPU":{"total":24}}}"#,
    );
    let mut child = match Command::new("python3")
        .arg("-")
        .args(["VGPU", "1", "stackbox-compute-1", &placement, "token"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            eprintln!("python3 unavailable, skipping the gpu script test: {error}");
            return;
        }
    };
    child
        .stdin
        .take()
        .unwrap()
        .write_all(block.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "VGPU inventory on 1 compute resource(s): 24 each"
    );
}

/// A stateful Placement stand-in (`tests/fixtures/fake-placement.py`) with the response
/// shapes a real one produces, so a test can run the generated Python block itself.
struct FakePlacement {
    child: std::process::Child,
    url: String,
}

impl FakePlacement {
    /// `None` when python3 is not installed, which the Python tests already skip on.
    fn start() -> Option<Self> {
        let mut child = Command::new("python3")
            .args([
                "-u",
                "-c",
                include_str!("../../tests/fixtures/fake-placement.py"),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut url = String::new();
        std::io::BufRead::read_line(
            &mut std::io::BufReader::new(child.stdout.as_mut()?),
            &mut url,
        )
        .ok()?;
        let url = url.trim().to_owned();
        url.starts_with("http://").then_some(Self { child, url })
    }

    /// Everything the script wrote, as the fixture reports it.
    fn state(&self) -> serde_json::Value {
        use std::io::Read as _;
        let host_path = self.url.trim_start_matches("http://");
        let (host, _) = host_path.split_once('/').unwrap_or((host_path, ""));
        let mut stream = std::net::TcpStream::connect(host).unwrap();
        write!(
            stream,
            "GET /_state HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let body = answer.split_once("\r\n\r\n").map(|(_, body)| body);
        serde_json::from_str(body.unwrap_or_default()).unwrap()
    }
}

impl Drop for FakePlacement {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Run one `<<'PY'` program of a generated script, as the shell would.
fn run_python_block(block: &str, args: &[&str]) -> std::process::Output {
    let mut child = Command::new("python3")
        .arg("-")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("python3 runs the GPU script block");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(block.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn simulated_gpu() -> crate::model::GpuConfig {
    crate::model::GpuConfig {
        mode: crate::model::GpuMode::Simulated,
        count: 2,
        traits: Some(vec![
            "CUSTOM_STACKBOX_VGPU".into(),
            "CUSTOM_E2E_EXTRA".into(),
        ]),
        ..Default::default()
    }
}

/// The advertise block runs against Placement 1.14: creating a provider answers 201 with
/// an empty body, and a provider takes only traits the trait table holds. Reading
/// `created["uuid"]` and skipping the trait table failed a simulated deploy.
#[cfg(unix)]
#[test]
fn a_simulated_gpu_advertise_script_creates_its_traits_and_finds_a_new_provider() {
    let gpu = simulated_gpu();
    let hosts = ["stackbox-compute-1".to_owned()];
    let block = python_blocks(&gpu_advertise_script(Some(&gpu), &hosts)).remove(0);
    let Some(placement) = FakePlacement::start() else {
        eprintln!("python3 unavailable, skipping the gpu advertise test");
        return;
    };
    let provider = "stackbox-compute-1_pci_0000_84_00_0";
    let spec = format!("stackbox-compute-1:{provider}=2");
    for run in 0..2 {
        let output = run_python_block(
            &block,
            &[
                "VGPU",
                "CUSTOM_STACKBOX_VGPU,CUSTOM_E2E_EXTRA",
                &placement.url,
                "token",
                &spec,
            ],
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "run {run}: {stderr}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains(&format!(
                "{provider}: VGPU=2, traits CUSTOM_STACKBOX_VGPU,CUSTOM_E2E_EXTRA"
            )),
            "run {run}: {stdout}"
        );
        if run == 0 {
            assert!(
                stdout.contains(&format!(
                    "{provider}: created as a child of stackbox-compute-1"
                )),
                "{stdout}"
            );
        }
    }
    // The provider exists, carries the inventory and both traits, and the second run
    // reused it instead of failing on the name it had just created.
    let state = placement.state();
    assert_eq!(
        state["traits"],
        serde_json::json!(["CUSTOM_E2E_EXTRA", "CUSTOM_STACKBOX_VGPU"])
    );
    let providers = state["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 2, "{state}");
    let child = providers.iter().find(|p| p["name"] == provider).unwrap();
    assert_eq!(
        child["parent_provider_uuid"],
        "11111111-1111-1111-1111-111111111111"
    );
    assert_eq!(child["inventories"]["VGPU"]["total"], 2);
    assert_eq!(
        child["traits"],
        serde_json::json!(["CUSTOM_STACKBOX_VGPU", "CUSTOM_E2E_EXTRA"])
    );
    assert_eq!(state["microversions"], serde_json::json!(["1.14"]));
}

/// The inventory check reads a provider's trait list, which Placement answers as strings
/// on every microversion; reading `trait["name"]` failed the check after the inventory
/// was right. A trait the provider does not carry still fails it.
#[cfg(unix)]
#[test]
fn a_simulated_gpu_inventory_check_reads_traits_as_strings_and_fails_on_a_missing_one() {
    let gpu = simulated_gpu();
    let hosts = ["stackbox-compute-1".to_owned()];
    let Some(placement) = FakePlacement::start() else {
        eprintln!("python3 unavailable, skipping the gpu inventory test");
        return;
    };
    let provider = "stackbox-compute-1_pci_0000_84_00_0";
    let spec = format!("stackbox-compute-1:{provider}=2");
    // A deploy advertises first, so the check has something to read.
    let advertise = python_blocks(&gpu_advertise_script(Some(&gpu), &hosts)).remove(0);
    let output = run_python_block(
        &advertise,
        &[
            "VGPU",
            "CUSTOM_STACKBOX_VGPU,CUSTOM_E2E_EXTRA",
            &placement.url,
            "token",
            &spec,
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("gpu-providers");
    let check = python_blocks(&simulated_inventory_check(&gpu, &hosts)).remove(0);
    let output = run_python_block(
        &check,
        &[
            "VGPU",
            "CUSTOM_STACKBOX_VGPU,CUSTOM_E2E_EXTRA",
            out.to_str().unwrap(),
            &placement.url,
            "token",
            &spec,
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "VGPU on 1 child provider(s) of 1 compute(s): 0000_84_00_0=2"
    );
    let lines = std::fs::read_to_string(&out).unwrap();
    assert_eq!(lines.lines().count(), 1, "{lines}");
    assert!(lines.starts_with(provider), "{lines}");
    // A trait the provider does not carry is still a failure.
    let stricter = crate::model::GpuConfig {
        traits: Some(vec!["CUSTOM_STACKBOX_VGPU".into(), "CUSTOM_EXTRA_2".into()]),
        ..gpu
    };
    let check = python_blocks(&simulated_inventory_check(&stricter, &hosts)).remove(0);
    let output = run_python_block(
        &check,
        &[
            "VGPU",
            "CUSTOM_STACKBOX_VGPU,CUSTOM_EXTRA_2",
            out.to_str().unwrap(),
            &placement.url,
            "token",
            &spec,
        ],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("lacks trait(s) CUSTOM_EXTRA_2"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn guest_line(bdf: &str, driver: &str, group: &str, access: &str) -> String {
    format!("device {bdf} 8086 1521 {driver} {group} {access}\n")
}

fn healthy_probe(devices: &str) -> String {
    format!("{devices}allow_unsafe_interrupts Y\nvfio_container yes\n")
}

#[test]
fn the_guest_pci_probe_accepts_bound_devices_with_their_groups() {
    let output = healthy_probe(&format!(
        "{}{}",
        guest_line("0000:00:05.0", "vfio-pci", "3", "yes"),
        guest_line("0000:00:06.0", "vfio-pci", "4", "yes"),
    ));
    let devices = parse_guest_pci_probe(&output, 2).unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].bdf, "0000:00:05.0");
    assert_eq!(devices[0].vendor_id, "8086");
    assert_eq!(devices[0].product_id, "1521");
    assert_eq!(devices[0].iommu_group, 3);
    assert_eq!(devices[1].iommu_group, 4);
    // More devices than the stackbox asked for is fine.
    assert_eq!(parse_guest_pci_probe(&output, 1).unwrap().len(), 2);
}

#[test]
fn the_guest_pci_probe_names_a_device_not_bound_to_vfio_pci() {
    let output = healthy_probe(&guest_line("0000:00:05.0", "xhci_hcd", "3", "yes"));
    let error = parse_guest_pci_probe(&output, 1).unwrap_err().to_string();
    assert!(error.contains("0000:00:05.0"), "{error}");
    assert!(error.contains("xhci_hcd"), "{error}");
    assert!(error.contains("vfio-pci"), "{error}");
    // Not bound at all is the same refusal.
    let unbound = healthy_probe(&guest_line("0000:00:05.0", "-", "3", "yes"));
    assert!(parse_guest_pci_probe(&unbound, 1).is_err());
}

#[test]
fn the_guest_pci_probe_names_a_device_without_an_iommu_group() {
    let output = healthy_probe(&guest_line("0000:00:05.0", "vfio-pci", "-", "no"));
    let error = parse_guest_pci_probe(&output, 1).unwrap_err().to_string();
    assert!(error.contains("0000:00:05.0"), "{error}");
    assert!(error.contains("no IOMMU group"), "{error}");
}

#[test]
fn the_guest_pci_probe_names_a_group_without_its_vfio_node() {
    let output = healthy_probe(&guest_line("0000:00:05.0", "vfio-pci", "3", "no"));
    let error = parse_guest_pci_probe(&output, 1).unwrap_err().to_string();
    assert!(error.contains("/dev/vfio/3"), "{error}");
}

#[test]
fn the_guest_pci_probe_refuses_interrupts_not_allowed_and_a_missing_container() {
    let line = guest_line("0000:00:05.0", "vfio-pci", "3", "yes");
    let closed = format!("{line}allow_unsafe_interrupts N\nvfio_container yes\n");
    let error = parse_guest_pci_probe(&closed, 1).unwrap_err().to_string();
    assert!(error.contains("allow_unsafe_interrupts"), "{error}");
    let absent = format!("{line}allow_unsafe_interrupts missing\nvfio_container yes\n");
    assert!(parse_guest_pci_probe(&absent, 1).is_err());
    let no_container = format!("{line}allow_unsafe_interrupts Y\nvfio_container no\n");
    let error = parse_guest_pci_probe(&no_container, 1)
        .unwrap_err()
        .to_string();
    assert!(error.contains("/dev/vfio/vfio"), "{error}");
}

#[test]
fn the_guest_pci_probe_refuses_fewer_devices_than_the_stackbox_passes_through() {
    let output = healthy_probe(&guest_line("0000:00:05.0", "vfio-pci", "3", "yes"));
    let error = parse_guest_pci_probe(&output, 2).unwrap_err().to_string();
    assert!(error.contains("1 PCI devices"), "{error}");
    assert!(error.contains("2 passed through"), "{error}");
    assert!(parse_guest_pci_probe(&healthy_probe(""), 1).is_err());
}

#[test]
fn the_guest_pci_probe_refuses_a_malformed_line() {
    let output = healthy_probe("device 0000:00:05.0 8086\n");
    assert!(parse_guest_pci_probe(&output, 0).is_err());
}

#[test]
fn the_pci_probe_is_valid_shell_without_single_quotes() {
    // It crosses ssh inside single quotes when the compute is on another host.
    assert!(!PCI_PROBE.contains('\''), "{PCI_PROBE}");
    assert!(!PCI_PROBE.contains("grep -q"), "{PCI_PROBE}");
    assert!(!PCI_PROBE.contains("| head"), "{PCI_PROBE}");
    let Ok(output) = Command::new("bash").args(["-n", "-c", PCI_PROBE]).output() else {
        eprintln!("bash unavailable, skipping the PCI probe syntax test");
        return;
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A deployed stackbox that already runs mtty gains PCI: its nova-compute.conf keeps the mtty
/// sections and adds `[pci]`, and an mtty-free one gets `[pci]` alone. The nova roles the
/// reconfigure touches are the control VM's and compute-1's, and no other compute's.
#[test]
fn attaching_pci_keeps_the_mtty_sections_and_reconfigures_control_and_compute_1() {
    let devices = pci_devices_for_verify();
    let with_mtty = config::nova_compute_conf(true, &devices);
    assert!(
        with_mtty.contains("enabled_mdev_types = mtty-1"),
        "{with_mtty}"
    );
    assert!(
        with_mtty.contains("resume_guests_state_on_host_boot = True"),
        "{with_mtty}"
    );
    assert!(with_mtty.contains("\n[pci]\n"), "{with_mtty}");
    assert!(
        with_mtty.contains("\"address\": \"0000:00:05.0\""),
        "{with_mtty}"
    );
    let plain = config::nova_compute_conf(false, &devices);
    assert!(!plain.contains("mtty"), "{plain}");
    assert!(plain.contains("\n[pci]\n"), "{plain}");
    // The scheduler and the aliases the control VM's Nova services read.
    let global = config::nova_global_conf(&devices).unwrap();
    assert!(global.contains("PciPassthroughFilter"), "{global}");
    assert!(global.contains("[pci]\nalias = "), "{global}");
    // The reconfigure is limited to the control VM and compute-1, and only the nova tags.
    let info = releases::info(OPENSTACK_RELEASE);
    let command = kolla_ansible_nova_reconfigure(&info);
    assert!(command.contains("kolla-ansible reconfigure"), "{command}");
    assert!(
        command.ends_with("--limit stackbox-control,stackbox-compute-1 --tags nova"),
        "{command}"
    );
    assert!(
        !command.contains("--limit stackbox-compute-1 "),
        "{command}"
    );
}

fn pci_devices_for_verify() -> Vec<GuestPciDevice> {
    vec![
        GuestPciDevice {
            bdf: "0000:00:05.0".into(),
            vendor_id: "10de".into(),
            product_id: "1eb8".into(),
            iommu_group: 3,
        },
        GuestPciDevice {
            bdf: "0000:00:06.0".into(),
            vendor_id: "8086".into(),
            product_id: "1521".into(),
            iommu_group: 4,
        },
    ]
}

#[test]
fn the_pci_verify_script_creates_the_flavors_and_reads_the_domain_xml() {
    let script = pci_verify_script("stackbox-compute-1", &pci_devices_for_verify());
    assert!(
        script.contains("flavor create --ram 512 --disk 1 --vcpus 1 stackbox.pci "),
        "{script}"
    );
    assert!(
        script.contains("\"pci_passthrough:alias=stackbox-pci:1\""),
        "{script}"
    );
    // A second device pair gets its own flavor and alias.
    assert!(script.contains("stackbox.pci-2"), "{script}");
    assert!(
        script.contains("\"pci_passthrough:alias=stackbox-pci-2:1\""),
        "{script}"
    );
    assert!(script.contains("--flavor stackbox.pci "), "{script}");
    assert!(script.contains("virsh dumpxml $inst"), "{script}");
    assert!(
        script.contains("<hostdev mode='subsystem' type='pci'"),
        "{script}"
    );
    assert!(script.contains("server delete --wait"), "{script}");
    assert!(script.contains("stackbox-pci-verify-"), "{script}");
    // One pair: no second flavor.
    let single = pci_verify_script("stackbox-compute-1", &pci_devices_for_verify()[..1]);
    assert!(!single.contains("stackbox.pci-2"), "{single}");
}

#[test]
fn the_pci_verify_script_is_safe_under_pipefail() {
    let script = pci_verify_script("stackbox-compute-1", &pci_devices_for_verify());
    assert!(!script.contains("grep -q"), "{script}");
    assert!(!script.contains("| head"), "{script}");
    assert!(!script.contains("grep -m"), "{script}");
    let Ok(output) = Command::new("bash").args(["-n", "-c", &script]).output() else {
        eprintln!("bash unavailable, skipping the PCI verify syntax test");
        return;
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The `pci_host=` to the success echo of the PCI check, which reads the domain's XML.
fn pci_check(script: &str) -> String {
    let lines: Vec<&str> = script.lines().collect();
    let start = lines
        .iter()
        .position(|line| line.starts_with("pci_host="))
        .unwrap_or_else(|| panic!("no PCI check in {script}"));
    let end = lines
        .iter()
        .position(|line| line.starts_with("echo \"PCI hostdev is bound"))
        .unwrap_or_else(|| panic!("no PCI check in {script}"));
    assert!(start < end, "{script}");
    let mut check = String::from("inst=instance-00000001\n");
    check.push_str(&lines[start..=end].join("\n"));
    check
}

/// Like `the_mtty_check_reads_the_libvirt_xml_to_the_end`: a stand-in ssh writes the domain
/// with its hostdev and keeps writing the rest. The XML is read whole, so ssh ends 0.
#[test]
fn the_pci_check_reads_the_libvirt_xml_to_the_end() {
    let script = pci_verify_script("stackbox-compute-1", &pci_devices_for_verify());
    let check = pci_check(&script);
    let output = run_mtty_check(
        &check,
        r#"trap 'exit 255' PIPE
printf '%s\n' "<domain type='kvm'>" "<devices>"
printf '%s\n' "  <hostdev mode='subsystem' type='pci' managed='yes'>"
printf '%s\n' "    <source><address domain='0x0000' bus='0x01' slot='0x00' function='0x0'/></source>"
printf '%s\n' "  </hostdev></devices></domain>"
sleep 0.3
for _ in $(seq 200); do printf '%s\n' "  <interface type='network'/>"; done
"#,
    );
    assert!(
        output.status.success(),
        "the PCI check rejected a domain with a PCI hostdev: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(
            "PCI hostdev is bound to the instance's libvirt domain on stackbox-compute-1"
        ),
        "{stdout}"
    );
    // A domain with only a mdev or no hostdev fails the check.
    let output = run_mtty_check(
        &check,
        "printf '%s\\n' \"<domain type='kvm'><devices><hostdev mode='subsystem' type='mdev'/></devices></domain>\"\n",
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("libvirt domain instance-00000001 on stackbox-compute-1 has no PCI hostdev"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[tokio::test]
async fn remote_compute_from_template_is_wiped_and_reauthorized() {
    let topology_computes = [
        Compute {
            name: "span-compute-1".into(),
            hostname: "stackbox-compute-1".into(),
            address: "10.254.0.11".into(),
        },
        Compute {
            name: "span-compute-2".into(),
            hostname: "stackbox-compute-2".into(),
            address: "10.254.0.12".into(),
        },
    ];
    // Primary host runs control + compute-1; compute-2 is on a remote share host.
    let primary_nodes = vec!["control".into(), "compute-1".into()];
    let remote_initialized = std::sync::Mutex::new(Vec::<String>::new());
    // `Sandbox` has no dummy constructor in tests; returning an error on local connect is unused
    // if we only assert remote initialization, or we can test remote-only / skip local connect.
    // Here we include only the remote compute when local computes already ran, OR use a topology
    // with just compute-2 to exercise `prepare_deploy_computes` without real sandboxes.
    let remote_only = &topology_computes[1..];
    let computes = prepare_deploy_computes(
        remote_only,
        &primary_nodes,
        "compute-2",
        true,
        |_compute, _is_new| async { anyhow::bail!("local sandbox should not be connected") },
        |compute| {
            remote_initialized
                .lock()
                .unwrap()
                .push(compute.hostname.clone());
            async { Ok(()) }
        },
    )
    .await
    .unwrap();
    assert_eq!(computes.len(), 1);
    assert!(computes[0].1.is_none());
    assert_eq!(
        *remote_initialized.lock().unwrap(),
        vec!["stackbox-compute-2".to_string()],
        "remote compute booted from a template must run template initialization"
    );
}

#[test]
fn remote_template_init_script_wipes_identity_and_keeps_control_ssh_key() {
    let nodes = vec![
        stackbox::NodeSpec {
            index: None,
            ..stackbox::CONTROL
        },
        stackbox::NodeSpec {
            index: Some(1),
            ..stackbox::COMPUTE
        },
        stackbox::NodeSpec {
            index: Some(2),
            ..stackbox::COMPUTE
        },
    ];
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestControlKey stackbox-kolla";
    let script = remote_template_init_script(&nodes[2], &nodes, key).unwrap();
    assert!(script.contains("STACKBOX_HOSTNAME=stackbox-compute-2"));
    assert!(script.contains("STACKBOX_ADDRESS=10.254.0.12"));
    assert!(script.contains("10.254.0.10=stackbox-control"));
    assert!(script.contains("systemctl restart stackbox-hostname"));
    assert!(script.contains("systemctl enable docker.service docker.socket"));
    assert!(script.contains("systemctl start docker.service"));
    // The wipe clears old template keys first, then immediately re-authorizes this control
    // VM's key inside the marker block before Docker or OVS runs.
    let wipe_pos = script.find(": > /root/.ssh/authorized_keys").unwrap();
    let auth_pos = script.find(key).unwrap();
    let marker_touch_pos = script.find("touch $marker").unwrap();
    let docker_pos = script.find("systemctl enable docker.service").unwrap();
    assert!(
        wipe_pos < auth_pos && auth_pos < marker_touch_pos && marker_touch_pos < docker_pos,
        "{script}"
    );
    // Local wipe path omits the SSH key until `distribute_ssh_key` runs over the guest agent.
    let local_wipe = wipe_template_script("stackbox-compute-2", None).unwrap();
    assert!(local_wipe.contains(": > /root/.ssh/authorized_keys"));
    assert!(!local_wipe.contains("ssh-ed25519"));
    for reader in ["grep -q", "grep -m", "| head"] {
        assert!(!script.contains(reader), "{reader} in:\n{script}");
    }
    let mut child = Command::new("bash")
        .arg("-n")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn remote_template_init_script_keeps_control_ssh_key_when_docker_fails_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let etc_stackbox = root.join("etc/stackbox");
    let volumes = root.join("var/lib/docker/volumes");
    let ssh_dir = root.join("root/.ssh");
    let bin_dir = root.join("bin");
    std::fs::create_dir_all(&etc_stackbox).unwrap();
    std::fs::create_dir_all(volumes.join("nova_compute/_data/instances")).unwrap();
    std::fs::create_dir_all(volumes.join("nova_libvirt_qemu/_data/autostart")).unwrap();
    std::fs::create_dir_all(&ssh_dir).unwrap();
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(root.join("var/lib/dbus")).unwrap();

    let machine_id = root.join("etc/machine-id");
    let dbus_machine_id = root.join("var/lib/dbus/machine-id");
    std::fs::write(&machine_id, "old-machine-id\n").unwrap();
    std::fs::write(&dbus_machine_id, "old-machine-id\n").unwrap();
    let auth_keys = ssh_dir.join("authorized_keys");
    std::fs::write(&auth_keys, "ssh-ed25519 AAAAoldTemplateKey old-template").unwrap();

    let machine_id_log = root.join("machine-id-setup.log");
    let write_stub = |name: &str, body: &str| {
        let p = bin_dir.join(name);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    };
    write_stub("systemctl", "#!/bin/bash\nexit 0\n");
    write_stub(
        "systemd-machine-id-setup",
        &format!(
            "#!/bin/bash\necho called >> '{}'\necho new-machine-id > '{}'\n",
            machine_id_log.display(),
            machine_id.display()
        ),
    );
    write_stub("hostname", "#!/bin/bash\necho stackbox-compute-2\n");
    write_stub(
        "docker",
        r#"#!/bin/bash
case "$1" in
  ps)
    echo "nova_compute"
    ;;
  inspect)
    echo "source-compute"
    ;;
  rm)
    if [ "${FAKE_DOCKER_FAIL:-0}" = "1" ]; then
      echo "docker rm failed" >&2
      exit 1
    fi
    ;;
esac
exit 0
"#,
    );

    let nodes = vec![
        stackbox::NodeSpec {
            index: None,
            ..stackbox::CONTROL
        },
        stackbox::NodeSpec {
            index: Some(1),
            ..stackbox::COMPUTE
        },
        stackbox::NodeSpec {
            index: Some(2),
            ..stackbox::COMPUTE
        },
    ];
    let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestControlKey stackbox-kolla";
    let script = remote_template_init_script(&nodes[2], &nodes, key)
        .unwrap()
        .replace("/etc/stackbox", etc_stackbox.to_str().unwrap())
        .replace("/var/lib/docker/volumes", volumes.to_str().unwrap())
        .replace("/etc/machine-id", machine_id.to_str().unwrap())
        .replace(
            "/var/lib/dbus/machine-id",
            dbus_machine_id.to_str().unwrap(),
        )
        .replace("/root/.ssh", ssh_dir.to_str().unwrap());

    let path = std::env::join_paths(std::iter::once(bin_dir).chain(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    )))
    .unwrap();

    // First run fails in Docker after wiping the template state: the control key must already
    // be re-authorized and the old template key must be gone.
    let failed = Command::new("bash")
        .arg("-c")
        .arg(&script)
        .env("PATH", &path)
        .env("FAKE_DOCKER_FAIL", "1")
        .output()
        .unwrap();
    assert!(!failed.status.success(), "expected docker failure");
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("docker rm failed"),
        "{}",
        String::from_utf8_lossy(&failed.stderr)
    );
    let keys_after_failure = std::fs::read_to_string(&auth_keys).unwrap();
    assert!(
        !keys_after_failure.contains("oldTemplateKey"),
        "{keys_after_failure}"
    );
    assert_eq!(keys_after_failure, format!("{key}\n"));
    assert!(etc_stackbox.join("template-wiped").exists());
    assert!(
        std::fs::read_to_string(etc_stackbox.join("identity.conf"))
            .unwrap()
            .contains("STACKBOX_HOSTNAME=stackbox-compute-2")
    );

    // Retry with Docker healthy: marker prevents re-wipe and authorized_keys keeps the single key.
    let retried = Command::new("bash")
        .arg("-c")
        .arg(&script)
        .env("PATH", &path)
        .env("FAKE_DOCKER_FAIL", "0")
        .output()
        .unwrap();
    assert!(
        retried.status.success(),
        "{}",
        String::from_utf8_lossy(&retried.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&auth_keys).unwrap(),
        format!("{key}\n")
    );
    assert_eq!(
        std::fs::read_to_string(&machine_id_log)
            .unwrap()
            .lines()
            .count(),
        1
    );
}
