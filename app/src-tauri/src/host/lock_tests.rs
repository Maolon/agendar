use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use serde_json::Value;

use super::{Host, SystemWallClock};
use crate::notifications::{Availability, NoticeSink, NoticeSpec};
use crate::ui::Ui;
use agendar_core::runtime::Config;
use agendar_core::runtime::wake::WakeConfig;
use agendar_core::service::Service;

struct NoUi;

impl Ui for NoUi {
    fn show_main(&self) {}
    fn hide_popover(&self) {}
    fn focus(&self, _focus: &Value) {}
    fn open_settings(&self, _tab: &str) {}
    fn open_inbox(&self) {}
    fn emit_changed(&self, _event: &Value) {}
    fn emit_unblock(&self, _event: &Value) {}
    fn emit_health(&self, _event: &Value) {}
}

struct NoSink;

impl NoticeSink for NoSink {
    fn show(&self, _notice: &NoticeSpec) -> Result<(), String> {
        Ok(())
    }
    fn withdraw(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }
    fn capability(&self) -> Availability {
        Availability::Unavailable
    }
    fn reason(&self) -> Option<String> {
        None
    }
}

#[test]
fn background_loops_never_wait_for_the_host_lock() {
    let temp = tempfile::tempdir().expect("temp");
    let vault = temp.path().join("vault");
    let data = temp.path().join("data");
    let (service, _) = Service::init(&vault, &data).expect("init");
    let root = service.vault().root().to_path_buf();
    drop(service);
    Config::select(&data, Some(&vault), None).expect("select");
    WakeConfig {
        enabled: true,
        ..WakeConfig::default()
    }
    .save(&data)
    .expect("enable wake");
    let host = Host::new(
        &data,
        Arc::new(SystemWallClock),
        Arc::new(NoUi),
        Arc::new(NoSink),
    )
    .expect("host");

    let (done, finished) = mpsc::channel();
    std::thread::scope(|scope| {
        let held = host.lock();
        scope.spawn(|| {
            let service = host.service_snapshot().is_some();
            let vault_root = host.current_vault_root();
            let watch = host.start_watch(&root).is_some();
            host.wake_tick();
            host.steward_tick();
            let _ = done.send((service, vault_root, watch));
        });
        let outcome = finished.recv_timeout(Duration::from_secs(30));
        drop(held);
        let (service, vault_root, watch) = outcome.expect("the loops ran while the lock was held");
        assert!(service);
        assert_eq!(vault_root.as_deref(), Some(root.as_path()));
        assert!(watch);
    });
}
