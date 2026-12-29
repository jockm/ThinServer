use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use thinsrv::config::ServerConfig;
use thinsrv::core::server::{spawn_network_thread, ServerCore};
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::net::udp::UdpBridge;
use thinsrv::ninep::{EndpointRegistry, NinePServer};
use thinsrv::policy::guard::PolicyGuard;
use thinsrv::state::session::SessionStore;
use thinsrv::ui::egui_app::ThinServerApp;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cfg = ServerConfig::from_cli_args().unwrap_or_else(|msg| {
        eprintln!("{msg}");
        std::process::exit(1);
    });

    let bind_addr = cfg.bind_addr.clone();
    let server_name = cfg.server_name.clone();
    let advertise_port = cfg.advertise_port();
    let policy = PolicyGuard::new(cfg.to_policy_config());
    let sessions = SessionStore::new();
    let fs = ClientFsManager::from_config(&cfg).map_err(|e| format!("fs init err {e}"))?;
    let udp = UdpBridge::bind(&bind_addr)?;
    let mut server_core = ServerCore::new(
        policy,
        sessions,
        fs,
        udp,
        server_name,
        advertise_port,
    );
    server_core.git = thinsrv::git::GitJobManager::from_config(&cfg);
    let core = Arc::new(Mutex::new(server_core));

    let _ninep_server = if cfg.ninep.enabled {
        let mut registry = EndpointRegistry::new();
        registry
            .register_from_config(&cfg.ninep.endpoints)
            .map_err(|e| format!("9P2000 endpoint init error: {e}"))?;
        let srv = NinePServer::start(
            &cfg.ninep,
            &cfg,
            Arc::new(registry),
            Some(Arc::clone(&core)),
        )
        .map_err(|e| format!("9P2000 server init error: {e}"))?;
        eprintln!("9P2000 server listening on {}", srv.local_addr());
        Some(srv)
    } else {
        None
    };

    let start_minimized = cfg.start_minimized;
    let native_options = eframe::NativeOptions::default();
    eframe::run_native(
        "Universal Thin Server",
        native_options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let net =
                spawn_network_thread(Arc::clone(&core), Box::new(move || ctx.request_repaint()))?;
            Ok(Box::new(ThinServerApp {
                core,
                _net: net,
                _choice_groups: HashMap::new(),
                consoles: HashMap::new(),
                console_open: HashMap::new(),
                framebuffers: HashMap::new(),
                fb_open: HashMap::new(),
                dock_states: HashMap::new(),
                start_minimized_pending: start_minimized,
                session_switch: Default::default(),
            }))
        }),
    )
    .map_err(|e| format!("eframe error: {e}"))?;

    Ok(())
}
