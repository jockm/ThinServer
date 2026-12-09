use std::collections::HashMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::PathBuf;

use serde::Deserialize;

use crate::policy::guard::{PolicyConfig, THINS_TAKEOVER_SAME_IP};

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ClientEntryConfig {
    pub ip: Ipv4Addr,
    pub root_dir: Option<PathBuf>,
    pub read_only: Option<bool>,
    pub max_sessions: Option<usize>,
}

impl Default for ClientEntryConfig {
    fn default() -> Self {
        Self {
            ip: Ipv4Addr::new(127, 0, 0, 1),
            root_dir: None,
            read_only: None,
            max_sessions: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    pub bind_addr: String,
    pub enforce_allowlist: bool,
    pub default_root_dir: PathBuf,
    pub default_read_only: bool,
    pub server_name: String,
    pub max_sessions: usize,
    pub max_tabs_per_session: usize,
    pub max_elems_per_tab: usize,
    pub max_open_files_per_session: usize,
    pub max_open_sockets_per_session: usize,
    pub session_idle_timeout_ms: u64,
    pub takeover_policy: u16,
    pub clients: Vec<ClientEntryConfig>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: "0.0.0.0:9000".to_string(),
            enforce_allowlist: true,
            default_root_dir: PathBuf::from("./thinsrv_root"),
            default_read_only: false,
            server_name: "ThinServer".to_string(),
            max_sessions: 32,
            max_tabs_per_session: 16,
            max_elems_per_tab: 128,
            max_open_files_per_session: 16,
            max_open_sockets_per_session: 16,
            session_idle_timeout_ms: 60_000,
            takeover_policy: THINS_TAKEOVER_SAME_IP,
            clients: vec![ClientEntryConfig {
                ip: Ipv4Addr::new(127, 0, 0, 1),
                root_dir: None,
                read_only: None,
                max_sessions: None,
            }],
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedClientPolicy {
    pub root_dir: PathBuf,
    pub read_only: bool,
}

impl ServerConfig {
    pub fn from_cli_args() -> Result<Self, String> {
        let mut args = std::env::args().skip(1);
        let mut config_path: Option<String> = None;

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-c" | "--config" => {
                    let path = args
                        .next()
                        .ok_or_else(|| "Expected file path after --config".to_string())?;
                    config_path = Some(path);
                }
                "-h" | "--help" => {
                    return Err("Usage: thinsrv [--config <path.toml>]".to_string());
                }
                other if !other.starts_with('-') && config_path.is_none() => {
                    config_path = Some(other.to_string());
                }
                other => {
                    return Err(format!("Unknown argument: {other}"));
                }
            }
        }

        match config_path {
            Some(path) => {
                let raw = fs::read_to_string(&path)
                    .map_err(|e| format!("Failed to read config '{path}': {e}"))?;
                toml::from_str(&raw)
                    .map_err(|e| format!("Failed to parse TOML in '{path}': {e}"))
            }
            None => Ok(Self::default()),
        }
    }

    pub fn advertise_port(&self) -> u16 {
        self.bind_addr
            .rsplit_once(':')
            .and_then(|(_, p)| p.parse::<u16>().ok())
            .unwrap_or(9000)
    }

    pub fn to_policy_config(&self) -> PolicyConfig {
        let allowed_ips = self.clients.iter().map(|c| c.ip).collect();
        PolicyConfig {
            allowed_ips,
            enforce_allowlist: self.enforce_allowlist,
            max_sessions: self.max_sessions,
            max_tabs_per_session: self.max_tabs_per_session,
            max_elems_per_tab: self.max_elems_per_tab,
            max_open_files_per_session: self.max_open_files_per_session,
            max_open_sockets_per_session: self.max_open_sockets_per_session,
            session_idle_timeout_ms: self.session_idle_timeout_ms,
            takeover_policy: self.takeover_policy,
        }
    }

    pub fn client_map(&self) -> HashMap<Ipv4Addr, ResolvedClientPolicy> {
        let mut map = HashMap::new();
        for c in &self.clients {
            map.insert(
                c.ip,
                ResolvedClientPolicy {
                    root_dir: c
                        .root_dir
                        .clone()
                        .unwrap_or_else(|| self.default_root_dir.clone()),
                    read_only: c.read_only.unwrap_or(self.default_read_only),
                },
            );
        }
        map
    }
}