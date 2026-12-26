mod support;

use agendar_core::ErrorCode;
use agendar_core::index::ingest::ingest;
use agendar_core::index::{open_index, open_index_recovering};
use agendar_core::runtime::LocalPaths;
use agendar_core::vault::{SystemClock, UlidIdSource, Vault};

struct Scratch {
    _temp: tempfile::TempDir,
    vault: Vault,
    local: LocalPaths,
}

fn scratch_with_events() -> (Scratch, support::Fixture) {
    let temp = tempfile::tempdir().expect("temporary directory");
    let local = LocalPaths::new(temp.path().join("data")).expect("local paths");
    let vault = Vault::init(&temp.path().join("vault"), &SystemClock, &mut UlidIdSource)
        .expect("vault init");
    let fixture = support::load_fixture("one-question");
    for event in &fixture.events {
        support::append_event_to_vault(&vault, event, 1).expect("append event");
    }
    (
        Scratch {
            _temp: temp,
            vault,
            local,
        },
        fixture,
    )
}

fn index_path(scratch: &Scratch) -> std::path::PathBuf {
    scratch.local.index_path(scratch.vault.id())
}

fn assert_recovers_and_rebuilds(scratch: &Scratch, fixture: &support::Fixture, broken: &[u8]) {
    let recovered = open_index_recovering(&scratch.local, &scratch.vault).expect("recovered");
    let aside = recovered
        .quarantined
        .clone()
        .expect("the broken cache was set aside");
    assert_eq!(
        std::fs::read(&aside).expect("quarantined file"),
        broken,
        "the broken cache is preserved byte for byte, never deleted"
    );
    assert!(
        aside
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("index.sqlite.broken-")),
        "{aside:?}"
    );
    let mut index = recovered.index;
    let report = ingest(&scratch.vault, &mut index, &[], fixture.as_of).expect("rebuild ingest");
    assert_eq!(report.added, fixture.events.len() as u64);

    drop(index);
    let again = open_index_recovering(&scratch.local, &scratch.vault).expect("healthy");
    assert!(again.quarantined.is_none());
}

#[test]
fn an_unsupported_schema_version_is_set_aside_and_rebuilt() {
    let (scratch, fixture) = scratch_with_events();
    {
        let mut index = open_index(&scratch.local, &scratch.vault).expect("index");
        ingest(&scratch.vault, &mut index, &[], fixture.as_of).expect("ingest");
        index
            .connection()
            .pragma_update(None, "user_version", 99)
            .expect("bump version");
    }
    let refused = match open_index(&scratch.local, &scratch.vault) {
        Ok(_) => panic!("an unsupported schema must not open"),
        Err(error) => error,
    };
    assert_eq!(refused.code(), ErrorCode::Index);
    assert_eq!(refused.detail(), Some("schema_version_unsupported"));

    let broken = std::fs::read(index_path(&scratch)).expect("broken bytes");
    assert_recovers_and_rebuilds(&scratch, &fixture, &broken);
}

#[test]
fn a_file_that_is_not_a_database_is_set_aside_and_rebuilt() {
    let (scratch, fixture) = scratch_with_events();
    let path = index_path(&scratch);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("directory");
    let garbage = b"this is not a sqlite database, padded past one header....".repeat(4);
    std::fs::write(&path, &garbage).expect("write garbage");
    assert_recovers_and_rebuilds(&scratch, &fixture, &garbage);
}

#[test]
fn a_healthy_index_is_never_moved() {
    let (scratch, fixture) = scratch_with_events();
    {
        let mut index = open_index(&scratch.local, &scratch.vault).expect("index");
        ingest(&scratch.vault, &mut index, &[], fixture.as_of).expect("ingest");
    }
    let recovered = open_index_recovering(&scratch.local, &scratch.vault).expect("open");
    assert!(recovered.quarantined.is_none());
    let siblings: Vec<_> = std::fs::read_dir(index_path(&scratch).parent().expect("parent"))
        .expect("list")
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_name().to_string_lossy().contains("broken"))
        .collect();
    assert!(siblings.is_empty());
}
