use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::json;

use agendar_core::error::{AgendarError, ErrorCode};
use agendar_core::runtime::LocalPaths;
use agendar_core::service::Service;
use agendar_core::vault::paths::Vault;

use agendar_peer::config::{PeerConfig, PeerIdentity, PeerStore, ensure_peer_cache_dir};
use agendar_peer::daemon::{DaemonOptions, PeerDaemon};
use agendar_peer::pairing::{PairingInvite, join_invite};

use crate::args::{Cli, PeerCommand, resolve, resolve_data_root};
use crate::output;

pub fn run_peer(cli: &Cli, action: &PeerCommand) -> i32 {
    let data_root = match resolve_data_root(cli) {
        Ok(root) => root,
        Err(error) => return output::error(&error),
    };
    let local = match LocalPaths::new(&data_root) {
        Ok(local) => local,
        Err(error) => return output::error(&error),
    };

    match action {
        PeerCommand::Status => run_status(&local),
        PeerCommand::List => run_list(&local),
        PeerCommand::Enable { port } => run_enable(cli, &local, *port),
        PeerCommand::Disable => run_disable(&local),
        PeerCommand::Remove { peer } => run_remove(&local, peer),
        PeerCommand::Invite { label, addr, ttl } => {
            run_invite(cli, &local, label.as_deref(), addr.as_deref(), *ttl)
        }
        PeerCommand::Join {
            uri,
            label,
            static_addr,
        } => run_join(cli, &local, uri, label.as_deref(), static_addr.as_deref()),
        PeerCommand::Serve { port, no_mdns } => run_serve(cli, &local, *port, *no_mdns),
    }
}

fn peer_err(err: agendar_peer::PeerError) -> AgendarError {
    match err {
        agendar_peer::PeerError::Core(e) => e,
        other => AgendarError::new(ErrorCode::Context, other.to_string()).with_detail("peer_sync"),
    }
}

fn default_label() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "agendar-host".to_owned())
}

fn optional_vault(cli: &Cli) -> Option<Vault> {
    let ctx = resolve(cli).ok()?;
    Vault::open(&ctx.vault).ok()
}

fn run_status(local: &LocalPaths) -> i32 {
    let cfg = match PeerConfig::load(local) {
        Ok(cfg) => cfg,
        Err(e) => return output::error(&peer_err(e)),
    };
    let store = match PeerStore::load(local) {
        Ok(store) => store,
        Err(e) => return output::error(&peer_err(e)),
    };
    let identity_exists = PeerIdentity::identity_path(local).exists();
    let (peer_id, fingerprint) = if identity_exists {
        match PeerIdentity::load_or_create(local) {
            Ok(id) => (Some(id.peer_id.clone()), id.fingerprint().ok()),
            Err(_) => (None, None),
        }
    } else {
        (None, None)
    };
    let active = cfg.enabled && !store.is_empty();
    output::success(
        "peer.status",
        json!({
            "enabled": cfg.enabled,
            "active": active,
            "listen_port": cfg.listen_port,
            "peer_count": store.peers.len(),
            "peer_id": peer_id,
            "pubkey_fingerprint": fingerprint,
        }),
        None,
    )
}

fn run_list(local: &LocalPaths) -> i32 {
    let store = match PeerStore::load(local) {
        Ok(store) => store,
        Err(e) => return output::error(&peer_err(e)),
    };
    let peers: Vec<_> = store
        .peers
        .iter()
        .map(|p| {
            json!({
                "peer_id": p.peer_id,
                "label": p.label,
                "ed25519_pubkey": p.ed25519_pubkey,
                "allowed_vault_ids": p.allowed_vault_ids,
                "static_addr": p.static_addr,
                "added_at": p.added_at,
            })
        })
        .collect();
    output::success("peer.list", json!({ "peers": peers }), None)
}

fn run_enable(cli: &Cli, local: &LocalPaths, port: Option<u16>) -> i32 {
    let mut cfg = match PeerConfig::load(local) {
        Ok(cfg) => cfg,
        Err(e) => return output::error(&peer_err(e)),
    };
    cfg.enabled = true;
    if let Some(p) = port {
        cfg.listen_port = p;
    }
    if let Err(e) = cfg.save(local) {
        return output::error(&peer_err(e));
    }
    let identity = match PeerIdentity::load_or_create(local) {
        Ok(id) => id,
        Err(e) => return output::error(&peer_err(e)),
    };
    let cache_dir = optional_vault(cli).and_then(|v| ensure_peer_cache_dir(local, &v).ok());
    output::success(
        "peer.enable",
        json!({
            "enabled": cfg.enabled,
            "listen_port": cfg.listen_port,
            "peer_id": identity.peer_id,
            "peer_cache_dir": cache_dir.map(|p| p.display().to_string()),
        }),
        None,
    )
}

fn run_disable(local: &LocalPaths) -> i32 {
    let mut cfg = match PeerConfig::load(local) {
        Ok(cfg) => cfg,
        Err(e) => return output::error(&peer_err(e)),
    };
    cfg.enabled = false;
    if let Err(e) = cfg.save(local) {
        return output::error(&peer_err(e));
    }
    output::success("peer.disable", json!({ "enabled": false }), None)
}

fn run_remove(local: &LocalPaths, selector: &str) -> i32 {
    let mut store = match PeerStore::load(local) {
        Ok(store) => store,
        Err(e) => return output::error(&peer_err(e)),
    };
    let Some(removed) = store.remove_by_id_or_label(selector) else {
        return output::error(
            &AgendarError::new(
                ErrorCode::NotFound,
                format!("Peer '{selector}' was not found."),
            )
            .with_detail("peer_not_found"),
        );
    };
    if let Err(e) = store.save(local) {
        return output::error(&peer_err(e));
    }
    output::success(
        "peer.remove",
        json!({
            "removed": {
                "peer_id": removed.peer_id,
                "label": removed.label,
            },
            "remaining": store.peers.len(),
        }),
        None,
    )
}

fn run_invite(
    cli: &Cli,
    local: &LocalPaths,
    label: Option<&str>,
    addr: Option<&str>,
    ttl_secs: u64,
) -> i32 {
    let vault_id = optional_vault(cli).map(|v| v.id().as_str().to_owned());
    let bind_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
    let invite = match PairingInvite::start(
        local,
        bind_addr,
        addr.map(str::to_owned),
        label.map(str::to_owned).unwrap_or_else(default_label),
        vault_id,
        Duration::from_secs(ttl_secs.max(1)),
    ) {
        Ok(invite) => invite,
        Err(e) => return output::error(&peer_err(e)),
    };
    eprintln!("agendar peer invite URI (expires in {ttl_secs}s):");
    eprintln!("{}", invite.uri().format());
    let uri_str = invite.uri().format();

    match invite.wait_for_join(local) {
        Ok(pinned) => output::success(
            "peer.invite",
            json!({
                "uri": uri_str,
                "paired": {
                    "peer_id": pinned.peer_id,
                    "label": pinned.label,
                    "ed25519_pubkey": pinned.ed25519_pubkey,
                    "allowed_vault_ids": pinned.allowed_vault_ids,
                }
            }),
            None,
        ),
        Err(e) => output::error(&peer_err(e)),
    }
}

fn run_join(
    cli: &Cli,
    local: &LocalPaths,
    uri: &str,
    label: Option<&str>,
    static_addr: Option<&str>,
) -> i32 {
    let vault_id = optional_vault(cli).map(|v| v.id().as_str().to_owned());
    match join_invite(
        local,
        uri,
        label.map(str::to_owned).unwrap_or_else(default_label),
        vault_id,
        static_addr.map(str::to_owned),
    ) {
        Ok(pinned) => output::success(
            "peer.join",
            json!({
                "paired": {
                    "peer_id": pinned.peer_id,
                    "label": pinned.label,
                    "ed25519_pubkey": pinned.ed25519_pubkey,
                    "allowed_vault_ids": pinned.allowed_vault_ids,
                    "static_addr": pinned.static_addr,
                }
            }),
            None,
        ),
        Err(e) => output::error(&peer_err(e)),
    }
}

fn run_serve(cli: &Cli, local: &LocalPaths, port: Option<u16>, no_mdns: bool) -> i32 {
    let context = match resolve(cli) {
        Ok(ctx) => ctx,
        Err(error) => return output::error(&error),
    };
    let service = match Service::open(&context.vault, &context.data_dir) {
        Ok(service) => service,
        Err(error) => return output::error(&error),
    };
    let cfg = match PeerConfig::load(local) {
        Ok(cfg) => cfg,
        Err(e) => return output::error(&peer_err(e)),
    };
    let mut opts = DaemonOptions::from_config(&cfg);
    if let Some(p) = port {
        opts.bind_addr.set_port(p);
    }
    if no_mdns {
        opts.enable_mdns = false;
    }

    let daemon =
        match PeerDaemon::start(local, service.vault().clone(), service.host().clone(), opts) {
            Ok(d) => d,
            Err(e) => return output::error(&peer_err(e)),
        };

    let code = output::success(
        "peer.serve",
        json!({
            "listen_addr": daemon.local_addr().to_string(),
            "peer_cache_dir": daemon.peer_cache_dir().display().to_string(),
            "mdns": !no_mdns,
        }),
        None,
    );
    if code != 0 {
        daemon.stop();
        return code;
    }

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        let _ = ctrlc::set_handler(move || stop.store(true, Ordering::SeqCst));
    }
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(100));
    }
    daemon.stop();
    0
}
