use std::collections::{BTreeMap, HashMap};

use tauri::http::{Method, Request};

use super::*;

fn request(method: Method, uri: &str) -> Request<Vec<u8>> {
    Request::builder()
        .method(method)
        .uri(uri)
        .body(Vec::new())
        .expect("request")
}

fn mounted() -> (MountTable, RegisteredMount) {
    let table = MountTable::default();
    let mount = table
        .register_mount(
            vec![(
                "plugin/main.mjs".to_owned(),
                b"export const ok = true;".to_vec(),
                FileKind::JavaScript,
            )],
            false,
        )
        .expect("mount");
    (table, mount)
}

fn header<'a>(response: &'a Response<Vec<u8>>, name: &str) -> &'a str {
    response
        .headers()
        .get(name)
        .expect(name)
        .to_str()
        .expect("header")
}

fn assert_headers(response: &Response<Vec<u8>>, policy: &str, kind: Option<&str>, cors: bool) {
    assert_eq!(header(response, "Content-Security-Policy"), policy);
    assert!(!policy.contains("allow-same-origin"));
    assert_eq!(header(response, "X-Content-Type-Options"), "nosniff");
    assert_eq!(header(response, "Cache-Control"), "no-store");
    assert_eq!(
        response.headers().get("Access-Control-Allow-Credentials"),
        None
    );
    if let Some(kind) = kind {
        assert_eq!(header(response, "Content-Type"), kind);
        assert_eq!(header(response, "Referrer-Policy"), "no-referrer");
        assert_eq!(
            response
                .headers()
                .get("Access-Control-Allow-Origin")
                .is_some(),
            cors
        );
    } else {
        assert!(response.body().is_empty());
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(response.headers().get("Content-Type"), None);
        assert_eq!(response.headers().get("Referrer-Policy"), None);
        assert_eq!(response.headers().get("Access-Control-Allow-Origin"), None);
    }
}

#[test]
fn exact_runner_file_and_error_policies_per_platform() {
    for platform in [PolicyPlatform::Custom, PolicyPlatform::Windows] {
        let (table, mount) = mounted();
        let runner = request(Method::GET, &mount.mount_url);
        let response = respond(&table, &runner, platform);
        assert_eq!(response.status(), StatusCode::OK);
        assert_headers(
            &response,
            &runner_policy(platform, false),
            Some("text/html; charset=utf-8"),
            false,
        );
        assert!(
            String::from_utf8(response.body().clone())
                .unwrap()
                .contains("runner.mjs")
        );

        let script_url = mount.mount_url.replace("runner.html", "runner.mjs");
        let response = respond(&table, &request(Method::GET, &script_url), platform);
        assert_headers(&response, ERROR_POLICY, Some("text/javascript"), true);
        assert!(response.body().starts_with(b"const GATE_SOURCE"));

        let response = respond(
            &table,
            &request(Method::GET, mount.files["plugin/main.mjs"].as_str()),
            platform,
        );
        assert_headers(&response, ERROR_POLICY, Some("text/javascript"), true);
        assert_eq!(response.body(), b"export const ok = true;");

        let response = respond(
            &table,
            &request(Method::GET, "agendar-plugin://localhost/nope/nope"),
            platform,
        );
        assert_headers(&response, ERROR_POLICY, None, false);
    }
}

#[test]
fn wasm_is_the_only_runner_policy_option() {
    for platform in [PolicyPlatform::Custom, PolicyPlatform::Windows] {
        let plain = runner_policy(platform, false);
        let wasm = runner_policy(platform, true);
        assert!(!plain.contains("wasm-unsafe-eval"));
        assert!(wasm.contains("script-src "));
        assert!(wasm.contains(" 'wasm-unsafe-eval'; worker-src blob:"));
        assert_eq!(wasm.replace(" 'wasm-unsafe-eval'", ""), plain);
        match platform {
            PolicyPlatform::Custom => {
                assert!(plain.contains("agendar-plugin:"));
                assert!(!plain.contains("http://agendar-plugin.localhost"));
            }
            PolicyPlatform::Windows => {
                assert!(plain.contains("http://agendar-plugin.localhost"));
                assert!(!plain.contains("script-src agendar-plugin:"));
                assert!(!plain.contains("connect-src agendar-plugin:"));
            }
        }
    }
}

#[test]
fn snapshot_files_have_exact_types_and_head_has_no_body() {
    let table = MountTable::default();
    let cases = [
        ("a.mjs", FileKind::JavaScript, "text/javascript"),
        ("a.js", FileKind::JavaScript, "text/javascript"),
        ("a.wasm", FileKind::Wasm, "application/wasm"),
        ("a.json", FileKind::Json, "application/json"),
        ("a.png", FileKind::Png, "image/png"),
        ("a.webp", FileKind::Webp, "image/webp"),
        ("a.bin", FileKind::Binary, "application/octet-stream"),
    ];
    let mount = table
        .register_mount(
            cases
                .iter()
                .map(|(path, kind, _)| ((*path).to_owned(), path.as_bytes().to_vec(), *kind))
                .collect(),
            false,
        )
        .unwrap();
    for (path, _, mime) in cases {
        let response = respond(
            &table,
            &request(Method::GET, &mount.files[path]),
            PolicyPlatform::Custom,
        );
        assert_headers(&response, ERROR_POLICY, Some(mime), true);
        assert_eq!(response.body(), path.as_bytes());
        let head = respond(
            &table,
            &request(Method::HEAD, &mount.files[path]),
            PolicyPlatform::Custom,
        );
        assert_eq!(head.status(), StatusCode::OK);
        assert!(head.body().is_empty());
        assert_eq!(header(&head, "Content-Type"), mime);
    }
    for rejected in ["a.html", "a.svg", "a.txt", "a"] {
        assert_eq!(FileKind::for_path(rejected), None);
    }
}

#[test]
fn malformed_raw_guessed_traversal_method_and_query_urls_are_empty_404s() {
    let (table, mount) = mounted();
    let file_url = &mount.files["plugin/main.mjs"];
    let prefix = mount.mount_url.strip_suffix("runner.html").unwrap();
    let file_token = file_url.strip_prefix(prefix).unwrap();
    let urls = vec![
        format!("{prefix}plugin/main.mjs"),
        format!("{prefix}../{file_token}"),
        format!("{prefix}%2e%2e/{file_token}"),
        format!("{prefix}%2E%2E/{file_token}"),
        format!("{prefix}{file_token}/extra"),
        format!("{prefix}{}?", file_token),
        format!("{prefix}{}?download=1", file_token),
        format!("{prefix}{}", "0".repeat(32)),
        format!(
            "{}{file_token}",
            mount_prefix(PolicyPlatform::Custom, &"1".repeat(32))
        ),
        "agendar-plugin://localhost/".to_owned(),
        "agendar-plugin://localhost/not-a-token/runner.html".to_owned(),
    ];
    for url in urls {
        let response = respond(&table, &request(Method::GET, &url), PolicyPlatform::Custom);
        assert_headers(&response, ERROR_POLICY, None, false);
    }
    let response = respond(
        &table,
        &request(Method::POST, file_url),
        PolicyPlatform::Custom,
    );
    assert_headers(&response, ERROR_POLICY, None, false);
    let response = respond(
        &table,
        &request(Method::PUT, &mount.mount_url),
        PolicyPlatform::Custom,
    );
    assert_headers(&response, ERROR_POLICY, None, false);
}

#[test]
fn mount_file_pairs_are_bound_and_dispose_revokes_every_url() {
    let (table, first) = mounted();
    let second = table
        .register_mount(
            vec![(
                "plugin/main.mjs".to_owned(),
                b"second".to_vec(),
                FileKind::JavaScript,
            )],
            false,
        )
        .unwrap();
    let first_prefix = first.mount_url.strip_suffix("runner.html").unwrap();
    let second_prefix = second.mount_url.strip_suffix("runner.html").unwrap();
    let file = first.files["plugin/main.mjs"]
        .strip_prefix(first_prefix)
        .unwrap();
    let mismatched = format!("{second_prefix}{file}");
    assert_eq!(
        respond(
            &table,
            &request(Method::GET, &mismatched),
            PolicyPlatform::Custom
        )
        .status(),
        404
    );

    assert!(table.dispose_mount(&first.mount_token));
    assert!(!table.dispose_mount(&first.mount_token));
    for url in [&first.mount_url, &first.files["plugin/main.mjs"]] {
        let response = respond(&table, &request(Method::GET, url), PolicyPlatform::Custom);
        assert_headers(&response, ERROR_POLICY, None, false);
    }
    assert_eq!(
        respond(
            &table,
            &request(Method::GET, &second.mount_url),
            PolicyPlatform::Custom
        )
        .status(),
        200
    );
}

#[test]
fn platform_allowlist_is_macos_only() {
    let matrix = [
        ("macos", cfg!(target_os = "macos")),
        ("windows", cfg!(target_os = "windows")),
        ("linux", cfg!(target_os = "linux")),
    ];
    assert_eq!(plugins_enabled(), cfg!(target_os = "macos"));
    for (platform, compiled) in matrix {
        assert_eq!(compiled, platform == "macos");
    }
}

fn directives(policy: &str) -> BTreeMap<String, String> {
    policy
        .split(';')
        .filter_map(|entry| {
            let mut words = entry.trim().splitn(2, ' ');
            Some((
                words.next()?.to_owned(),
                words.next().unwrap_or("").to_owned(),
            ))
        })
        .collect()
}

#[test]
fn each_platform_config_adds_only_its_own_frame_source() {
    let base: serde_json::Value =
        serde_json::from_str(include_str!("../../../tauri.conf.json")).unwrap();
    for (file, source, forbidden) in [
        (
            "tauri.macos.conf.json",
            "agendar-plugin:",
            "http://agendar-plugin.localhost",
        ),
        (
            "tauri.linux.conf.json",
            "agendar-plugin:",
            "http://agendar-plugin.localhost",
        ),
        (
            "tauri.windows.conf.json",
            "http://agendar-plugin.localhost",
            " agendar-plugin:",
        ),
    ] {
        let text = match file {
            "tauri.macos.conf.json" => include_str!("../../../tauri.macos.conf.json"),
            "tauri.linux.conf.json" => include_str!("../../../tauri.linux.conf.json"),
            "tauri.windows.conf.json" => include_str!("../../../tauri.windows.conf.json"),
            _ => unreachable!(),
        };
        let config: serde_json::Value = serde_json::from_str(text).unwrap();
        for key in ["csp", "devCsp"] {
            let baseline = base["app"]["security"][key].as_str().unwrap();
            let actual = config["app"]["security"][key].as_str().unwrap();
            assert!(!actual.contains(forbidden), "{file} {key}: {actual}");
            let expected = format!(" {source}");
            assert_eq!(
                directives(actual)["frame-src"],
                directives(baseline)["frame-src"].clone() + &expected
            );
            let mut actual_rest = directives(actual);
            let mut base_rest = directives(baseline);
            actual_rest.remove("frame-src");
            base_rest.remove("frame-src");
            assert_eq!(
                actual_rest, base_rest,
                "{file} {key} changes only frame-src"
            );
        }
    }
}

#[test]
fn generated_runner_uses_constant_sources_and_has_no_forbidden_constructs() {
    let runner = include_str!(concat!(env!("OUT_DIR"), "/runner.mjs"));
    for forbidden in ["eval(", "Function(", "innerHTML", "import(", ".onmessage"] {
        assert!(!runner.contains(forbidden), "runner contains {forbidden}");
    }
    assert!(runner.contains("const GATE_SOURCE = atob(\""));
    assert!(runner.contains("new Blob([GATE_SOURCE]"));
    assert!(runner.contains("[event.ports[0]]"));
    assert!(!runner.contains("__AGENDAR_"));
    let gate = include_str!("../../../../src/plugins/gate.ts");
    let boot = include_str!("../../../../src/plugins/boot.ts");
    assert!(gate.contains("const BOOT_SOURCE = atob(__AGENDAR_BOOT_SOURCE__)"));
    assert!(gate.contains("new Blob([BOOT_SOURCE]"));
    assert!(gate.contains("plugin.postMessage({ hello, entryUrl, grants: hello.grants })"));
    assert!(boot.contains("await import(message.entryUrl)"));
    assert!(boot.contains("await module.activate(context)"));
}

#[cfg(debug_assertions)]
#[test]
fn production_artifacts_are_independent_of_the_debug_test_runner() {
    let boot = include_str!("../../../../src/plugins/boot.ts");
    let gate = include_str!("../../../../src/plugins/gate.ts").replace(
        "__AGENDAR_BOOT_SOURCE__",
        &format!("{:?}", base64(boot.as_bytes())),
    );
    let runner = include_str!("../runner.template.mjs").replace(
        "__AGENDAR_GATE_SOURCE__",
        &format!("{:?}", base64(gate.as_bytes())),
    );
    assert_eq!(include_str!(concat!(env!("OUT_DIR"), "/boot.mjs")), boot);
    assert_eq!(include_str!(concat!(env!("OUT_DIR"), "/gate.mjs")), gate);
    assert_eq!(
        include_str!(concat!(env!("OUT_DIR"), "/runner.mjs")),
        runner
    );
    let test_runner = include_str!(concat!(env!("OUT_DIR"), "/runner.test.mjs"));
    assert_ne!(test_runner, runner);
    assert!(test_runner.contains("dev-plugin-probe"));
    assert!(!runner.contains("dev-plugin-probe"));
    assert!(!runner.contains("runCoreProbes"));
}

#[cfg(debug_assertions)]
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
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

#[test]
fn fixture_mount_is_debug_flagged_and_has_no_disk_loader() {
    let source = include_str!("../serve.rs");
    assert!(source.contains("#[cfg(debug_assertions)]"));
    assert!(source.contains("AGENDAR_DEV_PLUGIN_FIXTURE"));
    assert!(source.contains("include_bytes!"));
    assert!(!source.contains("std::fs::read"));
    assert!(!source.contains("std::fs::File"));
    assert!(source.contains("std::fs::write(output, bytes)"));
    assert!(!source.contains("File::open"));
    assert!(!source.contains("<data>/themes"));
    assert!(!source.contains("<data>/plugins"));
    let manifest = include_str!("../../../Cargo.toml");
    assert!(manifest.contains("getrandom = \"=0.4.4\""));
}

#[test]
fn returned_mount_has_128_bit_independent_tokens_and_only_public_fields() {
    let (_, mount) = mounted();
    assert!(valid_token(&mount.mount_token));
    assert!(valid_token(&mount.nonce));
    assert_ne!(mount.mount_token, mount.nonce);
    let files: HashMap<_, _> = mount.files;
    let json = serde_json::to_value(RegisteredMount {
        mount_url: "agendar-plugin://localhost/m/runner.html".to_owned(),
        files,
        nonce: "n".repeat(32),
        mount_token: "secret".to_owned(),
    })
    .unwrap();
    assert_eq!(
        json.as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>(),
        ["files", "mountUrl", "nonce"]
    );
}
