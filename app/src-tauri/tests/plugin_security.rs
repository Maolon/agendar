use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

fn visit(directory: &Path, suffixes: &[&str], out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(directory)
        .expect("source directory")
        .flatten()
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            visit(&path, suffixes, out);
        } else if suffixes
            .iter()
            .any(|suffix| path.to_string_lossy().ends_with(suffix))
        {
            out.push(path);
        }
    }
}

#[test]
fn plugin_iframe_has_one_fixed_creator_and_no_window_message_listener() {
    let component = read(&root().join("../src/plugins/PluginFrame.tsx"));
    assert!(component.contains("sandbox=\"allow-scripts\""));
    assert!(component.contains("referrerPolicy=\"no-referrer\""));
    assert!(component.contains(
        "target.postMessage({ t: \"mount\", nonce: host.mount.nonce }, \"*\", [channel.port2])"
    ));
    assert!(!component.contains("addEventListener(\"message\""));
    assert!(!component.contains("onmessage"));
    let host = read(&root().join("../src/components/AgentStudio.tsx"));
    assert!(host.contains("<PluginFrame") && host.contains("host={pluginFrame}"));
    assert!(!host.contains("<iframe"));

    let mut sources = Vec::new();
    visit(
        &root().join("../src/plugins"),
        &[".ts", ".tsx", ".mjs"],
        &mut sources,
    );
    for path in sources {
        let source = read(&path);
        let listens = source.contains("window.addEventListener(\"message\"")
            || source.contains("window.addEventListener('message'")
            || source.contains("globalThis.window.addEventListener");
        if listens {
            assert!(
                path.ends_with("devProbeBridge.ts"),
                "window message listener outside the dev bridge: {}",
                path.display()
            );
            assert!(source.contains(
                "if (!import.meta.env.DEV || !import.meta.env.VITE_AGENDAR_DEV_PLUGIN_FIXTURE)"
            ));
        }
    }
    for file in [
        "../src/plugins/fixtureHost.ts",
        "../src/plugins/productionHost.ts",
    ] {
        let host_source = read(&root().join(file));
        assert!(!host_source.contains("addEventListener(\"message\""));
        assert!(!host_source.contains("attachFrameWindow"));
        assert!(!host_source.contains("attachProbeWindow"));
    }
}

#[test]
fn plugin_sources_have_no_tauri_internals_or_installed_pack_mount_path() {
    let mut sources = Vec::new();
    visit(
        &root().join("../src/plugins"),
        &[".ts", ".tsx", ".mjs"],
        &mut sources,
    );
    assert!(!sources.is_empty());
    for path in sources {
        let source = read(&path);
        assert!(
            !source.contains("__TAURI"),
            "{} contains Tauri internals",
            path.display()
        );
    }

    let mut native = Vec::new();
    visit(&root().join("src"), &[".rs"], &mut native);
    for path in &native {
        let source = read(path);
        assert!(
            !source.contains("initialization_script_for_all_frames"),
            "E9: {}",
            path.display()
        );
        assert!(
            !source.contains("js_init_script_on_all_frames"),
            "E9: {}",
            path.display()
        );
        if !path.ends_with("plugins/serve.rs")
            && !path.ends_with("plugins/mount.rs")
            && !path.ends_with("plugins/mod.rs")
            && !path.ends_with("lib.rs")
            && !path.ends_with("commands.rs")
            && !path.ends_with("plugins/serve/tests.rs")
        {
            assert!(
                !source.contains("register_mount"),
                "unexpected mount caller: {}",
                path.display()
            );
            assert!(
                !source.contains("mount_dev_plugin_fixture"),
                "unexpected fixture caller: {}",
                path.display()
            );
        }
    }
    for file in ["src/plugins/manifest.rs", "src/plugins/record.rs"] {
        let source = read(&root().join(file));
        assert!(!source.contains("serve::"));
        assert!(!source.contains("MountTable"));
    }
}

#[test]
fn a5_test_runner_and_all_fixture_families_are_debug_only() {
    let serve = read(&root().join("src/plugins/serve.rs"));
    assert!(serve.contains("#[cfg(debug_assertions)]\nconst TEST_RUNNER_MJS"));
    assert!(serve.contains("#[cfg(debug_assertions)]\nfn fixture_family"));
    assert!(serve.contains("#[cfg(debug_assertions)]\nfn fixture_files"));
    assert!(serve.contains("#[cfg(debug_assertions)]\nfn install_change_fixture"));
    assert!(serve.contains("#[cfg(debug_assertions)]\npub fn dev_report_response"));
    let build = read(&root().join("build.rs"));
    assert!(build.contains("if env::var_os(\"CARGO_CFG_DEBUG_ASSERTIONS\").is_some()"));
    assert!(
        build.find("fs::write(out.join(\"runner.mjs\")").unwrap()
            < build.find("CARGO_CFG_DEBUG_ASSERTIONS").unwrap()
    );
}

#[test]
fn fixture_commands_are_debug_only_and_platform_gated() {
    let serve = read(&root().join("src/plugins/serve.rs"));
    assert_eq!(
        serve
            .matches("#[cfg(debug_assertions)]\n#[tauri::command]")
            .count(),
        5
    );
    assert!(serve.contains("if window.label() != \"main\" || !plugins_enabled()"));
    assert!(serve.contains("std::env::var(\"AGENDAR_DEV_PLUGIN_FIXTURE\")"));
    assert!(!serve.contains("std::fs::read"));
    assert!(!serve.contains("std::fs::File"));
    let lib = read(&root().join("src/lib.rs"));
    assert_eq!(
        lib.matches(".invoke_handler(tauri::generate_handler![")
            .count(),
        1
    );
    assert!(lib.contains(
        "#[cfg(debug_assertions)]\n            plugins::serve::mount_dev_plugin_fixture"
    ));
    assert!(lib.contains(
        "#[cfg(debug_assertions)]\n            plugins::serve::dispose_dev_plugin_fixture"
    ));
    for command in [
        "probe_dev_plugin_ipc",
        "read_dev_plugin_ipc",
        "write_dev_plugin_gate",
    ] {
        assert!(lib.contains(&format!(
            "#[cfg(debug_assertions)]\n            plugins::serve::{command}"
        )));
    }
}
