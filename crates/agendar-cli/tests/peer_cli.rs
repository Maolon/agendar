use std::process::Command;

use serde_json::Value;

fn agendar_bin() -> &'static str {
    env!("CARGO_BIN_EXE_agendar")
}

fn run_cli(vault: &std::path::Path, data: &std::path::Path, args: &[&str]) -> (i32, Value) {
    let output = Command::new(agendar_bin())
        .arg("--vault")
        .arg(vault)
        .arg("--data-dir")
        .arg(data)
        .args(args)
        .env_remove("AGENDAR_VAULT")
        .env_remove("AGENDAR_DATA_DIR")
        .output()
        .expect("run agendar");
    let code = output.status.code().unwrap_or(-1);
    let raw = if code == 0 {
        String::from_utf8(output.stdout).expect("utf8 stdout")
    } else {
        String::from_utf8(output.stderr).expect("utf8 stderr")
    };
    let json: Value = serde_json::from_str(raw.trim())
        .unwrap_or_else(|e| panic!("output was not JSON ({e}): {raw:?}"));
    (code, json)
}

#[test]
fn peer_cli_status_enable_disable_list_and_remove() {
    let temp = tempfile::tempdir().expect("tempdir");
    let vault = temp.path().join("vault");
    let data = temp.path().join("data");

    let (code, _) = run_cli(&vault, &data, &["init"]);
    assert_eq!(code, 0);

    let (code, status) = run_cli(&vault, &data, &["peer", "status"]);
    assert_eq!(code, 0);
    assert_eq!(status["ok"], true);
    assert_eq!(status["data"]["enabled"], false);
    assert_eq!(status["data"]["active"], false);
    assert_eq!(status["data"]["peer_count"], 0);
    assert_eq!(status["data"]["listen_port"], 0);

    let (code, enabled) = run_cli(&vault, &data, &["peer", "enable"]);
    assert_eq!(code, 0);
    assert_eq!(enabled["ok"], true);
    assert_eq!(enabled["data"]["enabled"], true);
    let cache_dir = enabled["data"]["peer_cache_dir"]
        .as_str()
        .expect("peer_cache_dir");
    assert!(
        std::path::Path::new(cache_dir).is_dir(),
        "peer enable must create peer-cache/<vault_id> directory"
    );
    assert!(data.join("peer-identity.json").is_file());

    let (code, list) = run_cli(&vault, &data, &["peer", "list"]);
    assert_eq!(code, 0);
    assert_eq!(list["data"]["peers"].as_array().unwrap().len(), 0);

    let (code, removed) = run_cli(&vault, &data, &["peer", "remove", "nonexistent"]);
    assert_ne!(code, 0);
    assert_eq!(removed["ok"], false);

    let (code, disabled) = run_cli(&vault, &data, &["peer", "disable"]);
    assert_eq!(code, 0);
    assert_eq!(disabled["data"]["enabled"], false);
}
