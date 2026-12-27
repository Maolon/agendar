use std::{env, fs, path::PathBuf};

fn main() {
    compile_plugin_runner();

    const COMMANDS: &[&str] = &[
        "get_snapshot",
        "get_project",
        "search",
        "prepare_answer",
        "answer_decision",
        "review_delivery",
        "resolve_rescue",
        "update_project",
        "update_feature",
        "drop_steps",
        "close_steps",
        "reopen_steps",
        "track_window",
        "set_policy",
        "set_rule",
        "read_report",
        "approve_check",
        "run_check",
        "set_preferences",
        "snooze_need",
        "dismiss_need",
        "configure_vault",
        "get_setup_locations",
        "get_local_config",
        "get_storage_usage",
        "test_notice",
        "open_report",
        "get_bindings",
        "set_binding",
        "skill",
        "install_local",
        "link_repo",
        "unlink_repo",
        "show_main",
        "hide_popover",
        "open_preview",
        "window_chrome",
        "set_glass_regions",
        "check_updates",
        "open_release",
        "open_url",
        "mail_file",
        "adjust_resource",
        "request_point",
        "mail_post",
        "mail_edit",
        "mail_react",
        "mail_set_status",
        "mail_archive",
        "mail_delete",
        "mail_mark_read",
        "mail_set_tags",
        "mail_merge_tags",
        "mail_handoff_action",
        "report_annotations",
        "request_wake",
        "get_wake_config",
        "set_wake_config",
        "list_theme_packs",
        "list_standalone_plugins",
        "set_plugin_attachment",
        "remove_standalone_plugin",
        "mount_theme_plugin",
        "dispose_plugin_mount",
        "mount_dev_plugin_fixture",
        "dispose_dev_plugin_fixture",
        "probe_dev_plugin_ipc",
        "read_dev_plugin_ipc",
        "write_dev_plugin_gate",
    ];
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("Tauri build failed");
}

fn compile_plugin_runner() {
    for file in [
        "../src/plugins/gate.ts",
        "../src/plugins/boot.ts",
        "src/plugins/runner.template.mjs",
        "src/plugins/test-frame.mjs",
        "src/plugins/test-gate.mjs",
        "../plugin-kit/fixtures/probe-core.mjs",
    ] {
        println!("cargo:rerun-if-changed={file}");
    }
    let boot = base64(read_ascii("../src/plugins/boot.ts").as_bytes());
    let boot_source = read_ascii("../src/plugins/boot.ts");
    let gate_source = read_ascii("../src/plugins/gate.ts")
        .replace("__AGENDAR_BOOT_SOURCE__", &format!("{boot:?}"));
    let gate = base64(gate_source.as_bytes());
    let runner_template = read_ascii("src/plugins/runner.template.mjs");
    let runner = runner_template.replace("__AGENDAR_GATE_SOURCE__", &format!("{gate:?}"));
    assert!(
        !runner.contains("__AGENDAR_"),
        "unexpanded plugin source marker"
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    fs::write(out.join("runner.mjs"), runner).expect("write compiled plugin runner");
    fs::write(out.join("gate.mjs"), &gate_source).expect("write compiled plugin gate");
    fs::write(out.join("boot.mjs"), &boot_source).expect("write compiled plugin boot");

    if env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some() {
        let probe = read_ascii("../plugin-kit/fixtures/probe-core.mjs").replace(
            "export async function runCoreProbes",
            "async function runCoreProbes",
        );
        let test_boot = boot_source.replace("const context = {", "const context = {\n    report(result) { self.postMessage({ t: \"dev-probe\", result }); },");
        assert!(test_boot != boot_source, "test boot marker");
        let test_boot_base64 = base64(test_boot.as_bytes());
        let test_gate = format!(
            "let testClosedBitmaps = 0;\nlet testForwardedFrames = 0;\n{}",
            read_ascii("../src/plugins/gate.ts")
        )
        .replace("__AGENDAR_BOOT_SOURCE__", &format!("{test_boot_base64:?}"))
        .replace(
            "try { current.close(); } catch",
            "try { current.close(); testClosedBitmaps += 1; } catch",
        )
        .replace(
            "plugin.onmessage = receivePlugin;",
            "plugin.onmessage = routePluginMessage;",
        ) + "\n"
            + &probe
            + "\n"
            + &read_ascii("src/plugins/test-gate.mjs");
        let test_gate = base64(test_gate.as_bytes());
        let test_runner = format!("let gateStarts = 0;\n{runner_template}")
            .replace("__AGENDAR_GATE_SOURCE__", &format!("{test_gate:?}"))
            .replace("const gate = new Worker", "gateStarts += 1;\n  const gate = new Worker")
            .replace("gate.postMessage(", "gate.onmessage = (event) => {\n    if (event.data?.t === \"dev-plugin-probe\") self.parent.postMessage(event.data, \"*\");\n  };\n  gate.postMessage(")
            + "\n" + &probe + "\n" + &read_ascii("src/plugins/test-frame.mjs");
        assert!(
            !test_runner.contains("__AGENDAR_"),
            "unexpanded test marker"
        );
        fs::write(out.join("runner.test.mjs"), test_runner).expect("write debug test runner");
        fs::write(out.join("gate.test.mjs"), test_gate).expect("write debug test gate");
        fs::write(out.join("boot.test.mjs"), test_boot).expect("write debug test boot");
    }
}

fn read_ascii(path: &str) -> String {
    let source = fs::read_to_string(path).unwrap_or_else(|error| panic!("read {path}: {error}"));
    assert!(
        source.is_ascii(),
        "{path} must remain ASCII for JS string embedding"
    );
    source
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = (u32::from(chunk[0]) << 16)
            | (u32::from(chunk.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        out.push(ALPHABET[((value >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((value >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((value >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(value & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}
