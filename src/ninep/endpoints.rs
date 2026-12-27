//! Virtual 9P2000 endpoint registry: built-in Rust functions and external programs.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::config::NinePEndpointConfig;

pub const DEFAULT_COMMAND_TIMEOUT_MS: u64 = 5_000;
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EndpointKind {
    #[default]
    Builtin,
    Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EndpointMode {
    #[default]
    ExecOnRead,
    StdinStdout,
}

#[derive(Debug, Clone)]
pub struct EndpointContext {
    pub server_name: String,
    pub uptime_ms: u64,
    pub endpoint_count: usize,
    pub active_udp_sessions: usize,
}

/// A handler mapped to a virtual 9P2000 file path.
pub trait EndpointHandler: Send + Sync {
    fn read(&self, ctx: &EndpointContext, offset: u64, count: u32) -> Result<Vec<u8>, String>;

    fn write(&self, _ctx: &EndpointContext, _offset: u64, _data: &[u8]) -> Result<u32, String> {
        Err("endpoint is read-only".to_string())
    }

    fn is_writable(&self) -> bool {
        false
    }

    fn mode(&self) -> u32 {
        if self.is_writable() {
            0o660
        } else {
            0o444
        }
    }

    fn length(&self) -> u64 {
        0
    }
}

/// Wraps a pure Rust read-only function as a 9P2000 endpoint.
pub struct FnEndpoint<F> {
    func: F,
}

impl<F> FnEndpoint<F>
where
    F: Fn(&EndpointContext) -> Result<Vec<u8>, String> + Send + Sync,
{
    pub fn new(func: F) -> Self {
        Self { func }
    }
}

impl<F> EndpointHandler for FnEndpoint<F>
where
    F: Fn(&EndpointContext) -> Result<Vec<u8>, String> + Send + Sync,
{
    fn read(&self, ctx: &EndpointContext, offset: u64, count: u32) -> Result<Vec<u8>, String> {
        let data = (self.func)(ctx)?;
        Ok(slice_bytes(&data, offset, count))
    }
}

/// Built-in `"status"` endpoint reporting server health and counts.
pub struct StatusEndpoint;

impl EndpointHandler for StatusEndpoint {
    fn read(&self, ctx: &EndpointContext, offset: u64, count: u32) -> Result<Vec<u8>, String> {
        let body = format!(
            "server={}\nversion={}\nuptime_ms={}\nendpoints={}\nactive_udp_sessions={}\n",
            ctx.server_name,
            env!("CARGO_PKG_VERSION"),
            ctx.uptime_ms,
            ctx.endpoint_count,
            ctx.active_udp_sessions,
        );
        Ok(slice_bytes(body.as_bytes(), offset, count))
    }
}

/// Built-in `"time"` endpoint returning UTC Unix timestamp (`secs.millis`).
pub struct TimeEndpoint;

impl EndpointHandler for TimeEndpoint {
    fn read(&self, _ctx: &EndpointContext, offset: u64, count: u32) -> Result<Vec<u8>, String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let body = format!("{}.{:03}\n", now.as_secs(), now.subsec_millis());
        Ok(slice_bytes(body.as_bytes(), offset, count))
    }
}

/// Built-in `"uptime"` endpoint returning uptime in milliseconds.
pub struct UptimeEndpoint;

impl EndpointHandler for UptimeEndpoint {
    fn read(&self, ctx: &EndpointContext, offset: u64, count: u32) -> Result<Vec<u8>, String> {
        let body = format!("{}\n", ctx.uptime_ms);
        Ok(slice_bytes(body.as_bytes(), offset, count))
    }
}

/// Built-in `"echo"` endpoint: writes are stored in memory and returned on read.
#[derive(Default)]
pub struct EchoEndpoint {
    buf: Mutex<Vec<u8>>,
}

impl EndpointHandler for EchoEndpoint {
    fn read(&self, _ctx: &EndpointContext, offset: u64, count: u32) -> Result<Vec<u8>, String> {
        let guard = self.buf.lock().unwrap_or_else(|p| p.into_inner());
        Ok(slice_bytes(&guard, offset, count))
    }

    fn write(&self, _ctx: &EndpointContext, offset: u64, data: &[u8]) -> Result<u32, String> {
        let mut guard = self.buf.lock().unwrap_or_else(|p| p.into_inner());
        let off = offset as usize;
        if off == 0 {
            guard.clear();
            guard.extend_from_slice(data);
        } else {
            if off > guard.len() {
                guard.resize(off, 0);
            }
            let end = off + data.len();
            if end > guard.len() {
                guard.resize(end, 0);
            }
            guard[off..end].copy_from_slice(data);
        }
        Ok(data.len() as u32)
    }

    fn is_writable(&self) -> bool {
        true
    }

    fn length(&self) -> u64 {
        let guard = self.buf.lock().unwrap_or_else(|p| p.into_inner());
        guard.len() as u64
    }
}

/// External program endpoint (executed directly without a shell).
pub struct CommandEndpoint {
    command: String,
    args: Vec<String>,
    mode: EndpointMode,
    timeout: Duration,
    max_output_bytes: usize,
    stdin_buf: Mutex<Vec<u8>>,
}

impl CommandEndpoint {
    pub fn new(
        command: String,
        args: Vec<String>,
        mode: EndpointMode,
        timeout_ms: u64,
        max_output_bytes: usize,
    ) -> Result<Self, String> {
        if command.trim().is_empty() {
            return Err("command endpoint requires a non-empty 'command'".to_string());
        }
        Ok(Self {
            command,
            args,
            mode,
            timeout: Duration::from_millis(timeout_ms.max(50)),
            max_output_bytes: max_output_bytes.max(1024),
            stdin_buf: Mutex::new(Vec::new()),
        })
    }

    fn execute(&self, stdin_data: Option<&[u8]>) -> Result<Vec<u8>, String> {
        let mut cmd = Command::new(&self.command);
        cmd.args(&self.args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if stdin_data.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn '{}': {e}", self.command))?;

        if let (Some(data), Some(mut stdin)) = (stdin_data, child.stdin.take()) {
            let _ = stdin.write_all(data);
            drop(stdin);
        }

        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(format!("command '{}' timed out", self.command));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(format!("error waiting for '{}': {e}", self.command)),
            }
        };

        let mut stdout = Vec::new();
        if let Some(mut out) = child.stdout.take() {
            let mut limited = out.by_ref().take(self.max_output_bytes as u64);
            let _ = limited.read_to_end(&mut stdout);
        }

        if !status.success() {
            let mut stderr = Vec::new();
            if let Some(mut err) = child.stderr.take() {
                let mut limited = err.by_ref().take(1024);
                let _ = limited.read_to_end(&mut stderr);
            }
            let msg = String::from_utf8_lossy(&stderr).trim().to_string();
            if msg.is_empty() {
                return Err(format!("command '{}' exited with {status}", self.command));
            }
            return Err(format!(
                "command '{}' failed ({status}): {msg}",
                self.command
            ));
        }

        Ok(stdout)
    }
}

impl EndpointHandler for CommandEndpoint {
    fn read(&self, _ctx: &EndpointContext, offset: u64, count: u32) -> Result<Vec<u8>, String> {
        let stdin_opt = match self.mode {
            EndpointMode::ExecOnRead => None,
            EndpointMode::StdinStdout => {
                let guard = self.stdin_buf.lock().unwrap_or_else(|p| p.into_inner());
                Some(guard.clone())
            }
        };
        let output = self.execute(stdin_opt.as_deref())?;
        Ok(slice_bytes(&output, offset, count))
    }

    fn write(&self, _ctx: &EndpointContext, offset: u64, data: &[u8]) -> Result<u32, String> {
        if self.mode != EndpointMode::StdinStdout {
            return Err("exec_on_read command endpoint is read-only".to_string());
        }
        let mut guard = self.stdin_buf.lock().unwrap_or_else(|p| p.into_inner());
        if offset == 0 {
            guard.clear();
            guard.extend_from_slice(data);
        } else {
            let off = offset as usize;
            if off > guard.len() {
                guard.resize(off, 0);
            }
            let end = off + data.len();
            if end > guard.len() {
                guard.resize(end, 0);
            }
            guard[off..end].copy_from_slice(data);
        }
        Ok(data.len() as u32)
    }

    fn is_writable(&self) -> bool {
        self.mode == EndpointMode::StdinStdout
    }
}

#[derive(Clone)]
pub struct VirtualChild {
    pub name: String,
    pub is_dir: bool,
    pub handler: Option<Arc<dyn EndpointHandler>>,
}

type BuiltinFactory = Arc<dyn Fn() -> Arc<dyn EndpointHandler> + Send + Sync>;

#[derive(Debug, Clone, Default)]
pub struct EndpointAcl {
    pub read_only: bool,
    pub allowed_ips: Option<HashSet<Ipv4Addr>>,
}

impl EndpointAcl {
    pub fn allows_ip(&self, ip: IpAddr) -> bool {
        let Some(allowed) = &self.allowed_ips else {
            return true;
        };
        match ip {
            IpAddr::V4(v4) => allowed.contains(&v4),
            IpAddr::V6(v6) => v6
                .to_ipv4_mapped()
                .map(|v4| allowed.contains(&v4))
                .unwrap_or(false),
        }
    }
}

/// Registry of virtual 9P2000 endpoints keyed by normalized relative path (e.g. `"ctl/echo"`).
#[derive(Default)]
pub struct EndpointRegistry {
    endpoints: BTreeMap<String, Arc<dyn EndpointHandler>>,
    acls: BTreeMap<String, EndpointAcl>,
    command_paths: BTreeSet<String>,
    virtual_dirs: BTreeSet<String>,
    factories: HashMap<String, BuiltinFactory>,
}

impl EndpointRegistry {
    pub fn new() -> Self {
        let mut reg = Self::default();
        reg.register_factory("status", || Arc::new(StatusEndpoint));
        reg.register_factory("time", || Arc::new(TimeEndpoint));
        reg.register_factory("uptime", || Arc::new(UptimeEndpoint));
        reg.register_factory("echo", || Arc::new(EchoEndpoint::default()));
        reg
    }

    /// Register a factory for a named built-in handler referenced by `handler = "<name>"` in TOML.
    pub fn register_factory<F>(&mut self, name: impl Into<String>, factory: F)
    where
        F: Fn() -> Arc<dyn EndpointHandler> + Send + Sync + 'static,
    {
        self.factories.insert(name.into(), Arc::new(factory));
    }

    /// Register an endpoint directly at a normalized relative path.
    pub fn register_endpoint(
        &mut self,
        raw_path: &str,
        handler: Arc<dyn EndpointHandler>,
    ) -> Result<(), String> {
        self.register_endpoint_with_acl(raw_path, handler, EndpointAcl::default())
    }

    /// Register an endpoint with an explicit per-endpoint ACL.
    pub fn register_endpoint_with_acl(
        &mut self,
        raw_path: &str,
        handler: Arc<dyn EndpointHandler>,
        acl: EndpointAcl,
    ) -> Result<(), String> {
        let path = normalize_virtual_path(raw_path)?;
        if path.is_empty() {
            return Err("endpoint path cannot be root".to_string());
        }
        if self.virtual_dirs.contains(&path) {
            return Err(format!("endpoint path '{path}' conflicts with a directory"));
        }
        let parts: Vec<&str> = path.split('/').collect();
        for i in 1..parts.len() {
            let parent = parts[..i].join("/");
            if self.endpoints.contains_key(&parent) {
                return Err(format!(
                    "endpoint path '{path}' conflicts with existing endpoint '{parent}'"
                ));
            }
            self.virtual_dirs.insert(parent);
        }
        self.acls.insert(path.clone(), acl);
        self.endpoints.insert(path, handler);
        Ok(())
    }

    /// Register endpoints declared in TOML configuration.
    pub fn register_from_config(&mut self, configs: &[NinePEndpointConfig]) -> Result<(), String> {
        for cfg in configs {
            let is_command = cfg.kind == EndpointKind::Command;
            let handler: Arc<dyn EndpointHandler> = match cfg.kind {
                EndpointKind::Builtin => {
                    let name = cfg.handler.as_deref().ok_or_else(|| {
                        format!(
                            "builtin endpoint '{}' requires 'handler' field",
                            cfg.path
                        )
                    })?;
                    let factory = self.factories.get(name).ok_or_else(|| {
                        format!(
                            "unknown builtin handler '{name}' for endpoint '{}'",
                            cfg.path
                        )
                    })?;
                    factory()
                }
                EndpointKind::Command => {
                    let command = cfg.command.clone().ok_or_else(|| {
                        format!(
                            "command endpoint '{}' requires 'command' field",
                            cfg.path
                        )
                    })?;
                    Arc::new(CommandEndpoint::new(
                        command,
                        cfg.args.clone(),
                        cfg.mode,
                        cfg.timeout_ms,
                        cfg.max_output_bytes,
                    )?)
                }
            };
            let acl = EndpointAcl {
                read_only: cfg.read_only.unwrap_or(false),
                allowed_ips: cfg
                    .allowed_ips
                    .as_ref()
                    .map(|ips| ips.iter().copied().collect()),
            };
            let norm = normalize_virtual_path(&cfg.path)?;
            self.register_endpoint_with_acl(&cfg.path, handler, acl)?;
            if is_command {
                self.command_paths.insert(norm);
            }
        }
        Ok(())
    }

    pub fn get_acl(&self, path: &str) -> Option<&EndpointAcl> {
        self.acls.get(path)
    }

    pub fn is_read_only(&self, path: &str) -> bool {
        self.acls.get(path).map(|a| a.read_only).unwrap_or(false)
    }

    pub fn allows_ip(&self, path: &str, ip: IpAddr) -> bool {
        self.acls
            .get(path)
            .map(|a| a.allows_ip(ip))
            .unwrap_or(true)
    }

    pub fn has_unrestricted_command_endpoints(&self) -> bool {
        self.command_paths.iter().any(|p| {
            self.acls
                .get(p)
                .map(|a| a.allowed_ips.is_none())
                .unwrap_or(true)
        })
    }

    pub fn len(&self) -> usize {
        self.endpoints.len()
    }

    pub fn is_empty(&self) -> bool {
        self.endpoints.is_empty()
    }

    pub fn get(&self, path: &str) -> Option<Arc<dyn EndpointHandler>> {
        self.endpoints.get(path).cloned()
    }

    pub fn is_virtual_dir(&self, path: &str) -> bool {
        if path.is_empty() {
            return !self.endpoints.is_empty();
        }
        self.virtual_dirs.contains(path)
    }

    /// Direct virtual children (files and synthesized subdirectories) of `dir_path`.
    pub fn list_children(&self, dir_path: &str) -> Vec<VirtualChild> {
        let mut seen: BTreeMap<String, VirtualChild> = BTreeMap::new();
        let prefix = if dir_path.is_empty() {
            String::new()
        } else {
            format!("{dir_path}/")
        };

        for (ep_path, handler) in &self.endpoints {
            let Some(rest) = ep_path.strip_prefix(&prefix) else {
                continue;
            };
            if let Some((first, _)) = rest.split_once('/') {
                seen.entry(first.to_string()).or_insert(VirtualChild {
                    name: first.to_string(),
                    is_dir: true,
                    handler: None,
                });
            } else {
                seen.insert(
                    rest.to_string(),
                    VirtualChild {
                        name: rest.to_string(),
                        is_dir: false,
                        handler: Some(Arc::clone(handler)),
                    },
                );
            }
        }

        seen.into_values().collect()
    }
}

pub fn normalize_virtual_path(raw: &str) -> Result<String, String> {
    if raw.contains('\0') || raw.contains('\\') {
        return Err(format!("invalid characters in endpoint path '{raw}'"));
    }
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(format!("parent traversal not allowed in endpoint path '{raw}'"));
        }
        parts.push(seg);
    }
    Ok(parts.join("/"))
}

pub fn slice_bytes(data: &[u8], offset: u64, count: u32) -> Vec<u8> {
    let off = offset as usize;
    if off >= data.len() {
        return Vec::new();
    }
    let end = off.saturating_add(count as usize).min(data.len());
    data[off..end].to_vec()
}
