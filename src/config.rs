use std::collections::HashMap;
use std::fs;
use std::net::Ipv4Addr;
use std::path::PathBuf;

use serde::Deserialize;

use crate::ninep::endpoints::{
    EndpointKind, EndpointMode, DEFAULT_COMMAND_TIMEOUT_MS, DEFAULT_MAX_OUTPUT_BYTES,
};
use crate::ninep::proto::DEFAULT_MSIZE;
use crate::policy::guard::{PolicyConfig, THINS_TAKEOVER_SAME_IP};

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct NinePEndpointConfig {
    pub path: String,
    pub kind: EndpointKind,
    pub handler: Option<String>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub mode: EndpointMode,
    pub timeout_ms: u64,
    pub max_output_bytes: usize,
    pub description: Option<String>,
    pub read_only: Option<bool>,
    pub allowed_ips: Option<Vec<Ipv4Addr>>,
}

impl Default for NinePEndpointConfig {
    fn default() -> Self {
        Self {
            path: String::new(),
            kind: EndpointKind::Builtin,
            handler: None,
            command: None,
            args: Vec::new(),
            mode: EndpointMode::ExecOnRead,
            timeout_ms: DEFAULT_COMMAND_TIMEOUT_MS,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            description: None,
            read_only: None,
            allowed_ips: None,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct NinePConfig {
    pub enabled: bool,
    pub bind_addr: String,
    pub root_dir: Option<PathBuf>,
    pub read_only: Option<bool>,
    pub enforce_allowlist: Option<bool>,
    pub msize: u32,
    pub endpoints: Vec<NinePEndpointConfig>,
}

impl Default for NinePConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bind_addr: "127.0.0.1:5640".to_string(),
            root_dir: None,
            read_only: None,
            enforce_allowlist: None,
            msize: DEFAULT_MSIZE,
            endpoints: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GitProjectConfig {
    pub project: String,
    pub allow: Vec<String>,
}

impl Default for GitProjectConfig {
    fn default() -> Self {
        Self {
            project: String::new(),
            allow: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ClientEntryConfig {
    pub ip: Ipv4Addr,
    pub root_dir: Option<PathBuf>,
    pub read_only: Option<bool>,
    pub max_sessions: Option<usize>,
    pub git: Vec<GitProjectConfig>,
}

impl Default for ClientEntryConfig {
    fn default() -> Self {
        Self {
            ip: Ipv4Addr::new(127, 0, 0, 1),
            root_dir: None,
            read_only: None,
            max_sessions: None,
            git: Vec::new(),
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
    pub start_minimized: bool,
    pub ninep: NinePConfig,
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
            max_tabs_per_session: 64,
            max_elems_per_tab: 128,
            max_open_files_per_session: 16,
            max_open_sockets_per_session: 16,
            session_idle_timeout_ms: 60_000,
            takeover_policy: THINS_TAKEOVER_SAME_IP,
            start_minimized: false,
            ninep: NinePConfig::default(),
            clients: vec![ClientEntryConfig {
                ip: Ipv4Addr::new(127, 0, 0, 1),
                root_dir: None,
                read_only: None,
                max_sessions: None,
                git: Vec::new(),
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
        Self::from_args(std::env::args().skip(1))
    }

    pub fn from_args<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut args = args.into_iter().map(Into::into);
        let mut config_path: Option<String> = None;
        let mut start_minimized = false;

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "-c" | "--config" => {
                    let path = args
                        .next()
                        .ok_or_else(|| "Expected file path after --config".to_string())?;
                    config_path = Some(path);
                }
                "--minimized" => {
                    start_minimized = true;
                }
                "-h" | "--help" => {
                    return Err("Usage: thinsrv [--config <path.toml>] [--minimized]".to_string());
                }
                other if !other.starts_with('-') && config_path.is_none() => {
                    config_path = Some(other.to_string());
                }
                other => {
                    return Err(format!("Unknown argument: {other}"));
                }
            }
        }

        let mut cfg = match config_path {
            Some(path) => {
                let raw = fs::read_to_string(&path)
                    .map_err(|e| format!("Failed to read config '{path}': {e}"))?;
                toml::from_str(&raw)
                    .map_err(|e| format!("Failed to parse TOML in '{path}': {e}"))?
            }
            None => Self::default(),
        };

        if start_minimized {
            cfg.start_minimized = true;
        }

        Ok(cfg)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cli_minimized_flag() {
        let default_cfg = ServerConfig::from_args(Vec::<String>::new()).unwrap();
        assert!(!default_cfg.start_minimized);

        let min_cfg = ServerConfig::from_args(["--minimized"]).unwrap();
        assert!(min_cfg.start_minimized);

        let help_err = ServerConfig::from_args(["--help"]).unwrap_err();
        assert!(help_err.contains("--minimized"));
    }

    #[test]
    fn test_toml_start_minimized_and_cli_override() {
        let parsed: ServerConfig = toml::from_str("start_minimized = true\n").unwrap();
        assert!(parsed.start_minimized);

        let parsed_default: ServerConfig = toml::from_str("server_name = \"Test\"\n").unwrap();
        assert!(!parsed_default.start_minimized);
    }
}