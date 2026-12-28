//! 9P2000 TCP server bridging a root-jailed host directory and virtual endpoints.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::{NinePConfig, ServerConfig};
use crate::core::server::{lock_core, ServerCore};
use crate::fs::sandbox::{is_git_component, path_contains_git, rel_path_contains_git};
use crate::ninep::endpoints::{normalize_virtual_path, EndpointContext, EndpointRegistry};
use crate::ninep::proto::*;

const RREAD_HEADER_OVERHEAD: u32 = 11; // size[4] + type[1] + tag[2] + count[4]
const ACCEPT_POLL_MS: u64 = 15;

pub struct NinePServer {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    local_addr: SocketAddr,
}

impl NinePServer {
    pub fn start(
        ninep_cfg: &NinePConfig,
        server_cfg: &ServerConfig,
        registry: Arc<EndpointRegistry>,
        core: Option<Arc<Mutex<ServerCore>>>,
    ) -> Result<Self, String> {
        let root_dir = ninep_cfg
            .root_dir
            .clone()
            .unwrap_or_else(|| server_cfg.default_root_dir.clone());
        let read_only = ninep_cfg.read_only.unwrap_or(server_cfg.default_read_only);
        let enforce_allowlist = ninep_cfg
            .enforce_allowlist
            .unwrap_or(server_cfg.enforce_allowlist);
        let allowed_ips: HashSet<Ipv4Addr> = server_cfg.clients.iter().map(|c| c.ip).collect();
        let msize = ninep_cfg.msize.clamp(MIN_MSIZE, MAX_MSIZE);

        Self::spawn(
            &ninep_cfg.bind_addr,
            root_dir,
            read_only,
            allowed_ips,
            enforce_allowlist,
            msize,
            server_cfg.server_name.clone(),
            registry,
            core,
        )
        .map_err(|e| format!("failed to start 9P2000 server on '{}': {e}", ninep_cfg.bind_addr))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        bind_addr: &str,
        root_dir: PathBuf,
        read_only: bool,
        allowed_ips: HashSet<Ipv4Addr>,
        enforce_allowlist: bool,
        max_msize: u32,
        server_name: String,
        registry: Arc<EndpointRegistry>,
        core: Option<Arc<Mutex<ServerCore>>>,
    ) -> io::Result<Self> {
        fs::create_dir_all(&root_dir)?;
        let canonical_root = fs::canonicalize(&root_dir)?;

        let listener = TcpListener::bind(bind_addr)?;
        let local_addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;

        if !local_addr.ip().is_loopback()
            && !enforce_allowlist
            && registry.has_unrestricted_command_endpoints()
        {
            eprintln!(
                "WARNING: 9P2000 server on {local_addr} has enforce_allowlist=false and \
                 command endpoint(s) without per-endpoint allowed_ips."
            );
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let shared = Arc::new(SharedState {
            root_dir: canonical_root,
            read_only,
            allowed_ips,
            enforce_allowlist,
            max_msize: max_msize.clamp(MIN_MSIZE, MAX_MSIZE),
            server_name,
            started_at: Instant::now(),
            registry,
            core,
        });

        let handle = thread::Builder::new()
            .name("thinsrv-9p".to_string())
            .spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, peer)) => {
                            if !shared.is_ip_allowed(peer.ip()) {
                                drop(stream);
                                continue;
                            }
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_nodelay(true);
                            let st = Arc::clone(&shared);
                            let _ = thread::Builder::new()
                                .name("thinsrv-9p-conn".to_string())
                                .spawn(move || handle_connection(stream, peer.ip(), st));
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(ACCEPT_POLL_MS));
                        }
                        Err(_) => {
                            thread::sleep(Duration::from_millis(ACCEPT_POLL_MS));
                        }
                    }
                }
            })?;

        Ok(Self {
            stop,
            handle: Some(handle),
            local_addr,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for NinePServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct SharedState {
    root_dir: PathBuf,
    read_only: bool,
    allowed_ips: HashSet<Ipv4Addr>,
    enforce_allowlist: bool,
    max_msize: u32,
    server_name: String,
    started_at: Instant,
    registry: Arc<EndpointRegistry>,
    core: Option<Arc<Mutex<ServerCore>>>,
}

impl SharedState {
    fn is_ip_allowed(&self, ip: IpAddr) -> bool {
        if !self.enforce_allowlist {
            return true;
        }
        match ip {
            IpAddr::V4(v4) => self.allowed_ips.contains(&v4),
            IpAddr::V6(v6) => v6
                .to_ipv4_mapped()
                .map(|v4| self.allowed_ips.contains(&v4))
                .unwrap_or(false),
        }
    }

    fn endpoint_context(&self) -> EndpointContext {
        let active_udp_sessions = self
            .core
            .as_ref()
            .map(|c| lock_core(c).sessions.sessions.len())
            .unwrap_or(0);
        EndpointContext {
            server_name: self.server_name.clone(),
            uptime_ms: self.started_at.elapsed().as_millis() as u64,
            endpoint_count: self.registry.len(),
            active_udp_sessions,
        }
    }

    fn resolve_real_path(&self, rel: &str) -> Result<PathBuf, String> {
        let clean = normalize_virtual_path(rel)?;
        if rel_path_contains_git(&clean) {
            return Err("access denied: .git access is blocked".to_string());
        }
        let candidate = if clean.is_empty() {
            self.root_dir.clone()
        } else {
            self.root_dir.join(&clean)
        };
        if candidate.exists() {
            let canon = fs::canonicalize(&candidate).map_err(|e| format!("stat failed: {e}"))?;
            if !canon.starts_with(&self.root_dir) {
                return Err("access denied: path escapes root".to_string());
            }
            if let Ok(canon_rel) = canon.strip_prefix(&self.root_dir) {
                if path_contains_git(canon_rel) {
                    return Err("access denied: .git access is blocked".to_string());
                }
            }
            return Ok(canon);
        }
        if let Some(parent) = candidate.parent() {
            if parent.exists() {
                let canon_parent =
                    fs::canonicalize(parent).map_err(|e| format!("stat failed: {e}"))?;
                if !canon_parent.starts_with(&self.root_dir) {
                    return Err("access denied: path escapes root".to_string());
                }
                if let Ok(canon_rel) = canon_parent.strip_prefix(&self.root_dir) {
                    if path_contains_git(canon_rel) {
                        return Err("access denied: .git access is blocked".to_string());
                    }
                }
            }
        }
        Ok(candidate)
    }

    fn stat_path(&self, rel: &str) -> Result<Stat, String> {
        if rel_path_contains_git(rel) {
            return Err("access denied: .git access is blocked".to_string());
        }
        let name = if rel.is_empty() {
            "/".to_string()
        } else {
            rel.rsplit('/').next().unwrap_or(rel).to_string()
        };

        if let Some(ep) = self.registry.get(rel) {
            let now = now_unix_secs();
            let mode = if self.registry.is_read_only(rel) {
                0o444
            } else {
                ep.mode()
            };
            return Ok(Stat {
                stype: 0,
                dev: 0,
                qid: Qid::file(qid_hash(rel), 0),
                mode,
                atime: now,
                mtime: now,
                length: ep.length(),
                name,
                uid: "thinsrv".to_string(),
                gid: "thinsrv".to_string(),
                muid: "thinsrv".to_string(),
            });
        }

        if rel.is_empty() {
            let meta = fs::metadata(&self.root_dir).map_err(|e| format!("stat failed: {e}"))?;
            return Ok(stat_from_metadata("/", "", &meta, true));
        }

        if let Ok(full) = self.resolve_real_path(rel) {
            if full.exists() {
                let meta = fs::metadata(&full).map_err(|e| format!("stat failed: {e}"))?;
                return Ok(stat_from_metadata(&name, rel, &meta, meta.is_dir()));
            }
        }

        if self.registry.is_virtual_dir(rel) {
            let now = now_unix_secs();
            return Ok(Stat {
                stype: 0,
                dev: 0,
                qid: Qid::dir(qid_hash(rel), 0),
                mode: DMDIR | 0o555,
                atime: now,
                mtime: now,
                length: 0,
                name,
                uid: "thinsrv".to_string(),
                gid: "thinsrv".to_string(),
                muid: "thinsrv".to_string(),
            });
        }

        Err("file not found".to_string())
    }

    fn path_exists(&self, rel: &str) -> Result<(bool, bool), String> {
        // Returns (is_dir, is_virtual_endpoint)
        if rel.is_empty() {
            return Ok((true, false));
        }
        if rel_path_contains_git(rel) {
            return Err("access denied: .git access is blocked".to_string());
        }
        if self.registry.get(rel).is_some() {
            return Ok((false, true));
        }
        match self.resolve_real_path(rel) {
            Ok(full) => {
                if full.exists() {
                    return Ok((full.is_dir(), false));
                }
            }
            Err(e) if e.contains(".git") => return Err(e),
            Err(_) => {}
        }
        if self.registry.is_virtual_dir(rel) {
            return Ok((true, false));
        }
        Err("file not found".to_string())
    }

    fn read_dir_stats(&self, rel: &str) -> Result<Vec<u8>, String> {
        if rel_path_contains_git(rel) {
            return Err("access denied: .git access is blocked".to_string());
        }
        let mut entries: BTreeMap<String, Stat> = BTreeMap::new();

        // Real filesystem entries (if directory exists on disk)
        if let Ok(full) = self.resolve_real_path(rel) {
            if full.is_dir() {
                let rd = fs::read_dir(&full).map_err(|e| format!("read_dir failed: {e}"))?;
                for item in rd {
                    let entry = item.map_err(|e| format!("read_dir entry failed: {e}"))?;
                    let name = entry.file_name().to_string_lossy().to_string();
                    if is_git_component(&name) {
                        continue;
                    }
                    let child_rel = join_rel(rel, &name);
                    if let Ok(meta) = entry.metadata() {
                        entries.insert(
                            name.clone(),
                            stat_from_metadata(&name, &child_rel, &meta, meta.is_dir()),
                        );
                    }
                }
            }
        }

        // Virtual entries overlay (virtual endpoints override real files of the same name)
        for child in self.registry.list_children(rel) {
            if child.is_dir && entries.get(&child.name).map(|s| s.qid.is_dir()).unwrap_or(false) {
                continue;
            }
            let child_rel = join_rel(rel, &child.name);
            let now = now_unix_secs();
            let stat = if child.is_dir {
                Stat {
                    stype: 0,
                    dev: 0,
                    qid: Qid::dir(qid_hash(&child_rel), 0),
                    mode: DMDIR | 0o555,
                    atime: now,
                    mtime: now,
                    length: 0,
                    name: child.name.clone(),
                    uid: "thinsrv".to_string(),
                    gid: "thinsrv".to_string(),
                    muid: "thinsrv".to_string(),
                }
            } else {
                let ep = child.handler.as_ref();
                let mode = if self.registry.is_read_only(&child_rel) {
                    0o444
                } else {
                    ep.map(|h| h.mode()).unwrap_or(0o444)
                };
                Stat {
                    stype: 0,
                    dev: 0,
                    qid: Qid::file(qid_hash(&child_rel), 0),
                    mode,
                    atime: now,
                    mtime: now,
                    length: ep.map(|h| h.length()).unwrap_or(0),
                    name: child.name.clone(),
                    uid: "thinsrv".to_string(),
                    gid: "thinsrv".to_string(),
                    muid: "thinsrv".to_string(),
                }
            };
            entries.insert(child.name, stat);
        }

        let mut buf = Vec::new();
        for stat in entries.into_values() {
            buf.extend_from_slice(&stat.encode());
        }
        Ok(buf)
    }
}

struct FidState {
    path: String,
    is_dir: bool,
    is_virtual_ep: bool,
    opened: bool,
    open_mode: u8,
    file: Option<File>,
    dir_snapshot: Option<Vec<u8>>,
    virtual_snapshot: Option<Vec<u8>>,
}

struct ConnState {
    msize: u32,
    peer_ip: IpAddr,
    fids: BTreeMap<u32, FidState>,
    shared: Arc<SharedState>,
}

impl ConnState {
    fn new(peer_ip: IpAddr, shared: Arc<SharedState>) -> Self {
        Self {
            msize: shared.max_msize,
            peer_ip,
            fids: BTreeMap::new(),
            shared,
        }
    }

    fn iounit(&self) -> u32 {
        self.msize.saturating_sub(RREAD_HEADER_OVERHEAD).max(1)
    }

    fn handle(&mut self, msg: Tmessage) -> Rmessage {
        match self.dispatch(msg) {
            Ok(resp) => resp,
            Err(ename) => Rmessage::Error { ename },
        }
    }

    fn dispatch(&mut self, msg: Tmessage) -> Result<Rmessage, String> {
        match msg {
            Tmessage::Version { msize, version } => {
                if !version.starts_with("9P2000") {
                    return Ok(Rmessage::Version {
                        msize: self.shared.max_msize,
                        version: "unknown".to_string(),
                    });
                }
                let negotiated = msize.min(self.shared.max_msize).max(MIN_MSIZE);
                self.msize = negotiated;
                self.fids.clear();
                Ok(Rmessage::Version {
                    msize: negotiated,
                    version: NINEP_VERSION.to_string(),
                })
            }

            Tmessage::Auth { .. } => Err("authentication not required".to_string()),

            Tmessage::Attach { fid, afid, .. } => {
                if afid != NOFID {
                    return Err("authentication not supported".to_string());
                }
                if self.fids.contains_key(&fid) {
                    return Err("fid already in use".to_string());
                }
                let qid = Qid::dir(qid_hash(""), 0);
                self.fids.insert(
                    fid,
                    FidState {
                        path: String::new(),
                        is_dir: true,
                        is_virtual_ep: false,
                        opened: false,
                        open_mode: 0,
                        file: None,
                        dir_snapshot: None,
                        virtual_snapshot: None,
                    },
                );
                Ok(Rmessage::Attach { qid })
            }

            Tmessage::Flush { .. } => Ok(Rmessage::Flush),

            Tmessage::Walk {
                fid,
                newfid,
                wnames,
            } => {
                let (mut cur_path, mut cur_is_dir, mut cur_is_vep, opened) = {
                    let f = self
                        .fids
                        .get(&fid)
                        .ok_or_else(|| "unknown fid".to_string())?;
                    (f.path.clone(), f.is_dir, f.is_virtual_ep, f.opened)
                };
                if opened {
                    return Err("cannot walk an open fid".to_string());
                }
                if newfid != fid && self.fids.contains_key(&newfid) {
                    return Err("newfid already in use".to_string());
                }

                if wnames.is_empty() {
                    if newfid != fid {
                        self.fids.insert(
                            newfid,
                            FidState {
                                path: cur_path,
                                is_dir: cur_is_dir,
                                is_virtual_ep: cur_is_vep,
                                opened: false,
                                open_mode: 0,
                                file: None,
                                dir_snapshot: None,
                                virtual_snapshot: None,
                            },
                        );
                    }
                    return Ok(Rmessage::Walk { wqids: Vec::new() });
                }

                let mut wqids = Vec::with_capacity(wnames.len());
                for (idx, seg) in wnames.iter().enumerate() {
                    if seg.contains('/') || seg.contains('\\') || seg.contains('\0') {
                        if idx == 0 {
                            return Err("invalid path element".to_string());
                        }
                        break;
                    }
                    if !cur_is_dir {
                        if idx == 0 {
                            return Err("not a directory".to_string());
                        }
                        break;
                    }
                    let next_path = match seg.as_str() {
                        "." => cur_path.clone(),
                        ".." => parent_rel(&cur_path),
                        name => join_rel(&cur_path, name),
                    };
                    match self.shared.path_exists(&next_path) {
                        Ok((is_dir, is_vep)) => {
                            let qid = if is_dir {
                                Qid::dir(qid_hash(&next_path), 0)
                            } else {
                                Qid::file(qid_hash(&next_path), 0)
                            };
                            wqids.push(qid);
                            cur_path = next_path;
                            cur_is_dir = is_dir;
                            cur_is_vep = is_vep;
                        }
                        Err(e) => {
                            if idx == 0 {
                                return Err(e);
                            }
                            break;
                        }
                    }
                }

                if wqids.len() == wnames.len() {
                    self.fids.insert(
                        newfid,
                        FidState {
                            path: cur_path,
                            is_dir: cur_is_dir,
                            is_virtual_ep: cur_is_vep,
                            opened: false,
                            open_mode: 0,
                            file: None,
                            dir_snapshot: None,
                            virtual_snapshot: None,
                        },
                    );
                }

                Ok(Rmessage::Walk { wqids })
            }

            Tmessage::Open { fid, mode } => {
                let shared = Arc::clone(&self.shared);
                let f = self
                    .fids
                    .get_mut(&fid)
                    .ok_or_else(|| "unknown fid".to_string())?;
                if f.opened {
                    return Err("fid already open".to_string());
                }

                let access = mode & 0x03;
                let wants_write = access == OWRITE || access == ORDWR;
                let wants_trunc = (mode & OTRUNC) != 0;

                if f.is_dir {
                    if wants_write || wants_trunc {
                        return Err("cannot open directory for writing".to_string());
                    }
                    let snap = shared.read_dir_stats(&f.path)?;
                    f.dir_snapshot = Some(snap);
                    f.opened = true;
                    f.open_mode = mode;
                    return Ok(Rmessage::Open {
                        qid: Qid::dir(qid_hash(&f.path), 0),
                        iounit: self.msize.saturating_sub(RREAD_HEADER_OVERHEAD).max(1),
                    });
                }

                if f.is_virtual_ep {
                    if !shared.registry.allows_ip(&f.path, self.peer_ip) {
                        return Err("access denied: client IP not allowed for endpoint".to_string());
                    }
                    let ep = shared
                        .registry
                        .get(&f.path)
                        .ok_or_else(|| "endpoint not found".to_string())?;
                    if wants_write && (shared.registry.is_read_only(&f.path) || !ep.is_writable()) {
                        return Err("endpoint is read-only".to_string());
                    }
                    f.virtual_snapshot = None;
                    f.opened = true;
                    f.open_mode = mode;
                    return Ok(Rmessage::Open {
                        qid: Qid::file(qid_hash(&f.path), 0),
                        iounit: self.msize.saturating_sub(RREAD_HEADER_OVERHEAD).max(1),
                    });
                }

                // Real file
                if (wants_write || wants_trunc) && shared.read_only {
                    return Err("filesystem is read-only".to_string());
                }
                let full = shared.resolve_real_path(&f.path)?;
                let mut opts = OpenOptions::new();
                match access {
                    OREAD | OEXEC => {
                        opts.read(true);
                    }
                    OWRITE => {
                        opts.write(true);
                    }
                    ORDWR => {
                        opts.read(true).write(true);
                    }
                    _ => return Err("unsupported open mode".to_string()),
                }
                if wants_trunc {
                    opts.truncate(true);
                }
                let file = opts.open(&full).map_err(|e| format!("open failed: {e}"))?;
                f.file = Some(file);
                f.opened = true;
                f.open_mode = mode;
                Ok(Rmessage::Open {
                    qid: Qid::file(qid_hash(&f.path), 0),
                    iounit: self.msize.saturating_sub(RREAD_HEADER_OVERHEAD).max(1),
                })
            }

            Tmessage::Create {
                fid,
                name,
                perm,
                mode,
            } => {
                if self.shared.read_only {
                    return Err("filesystem is read-only".to_string());
                }
                if name.is_empty()
                    || name == "."
                    || name == ".."
                    || name.contains('/')
                    || name.contains('\\')
                    || name.contains('\0')
                {
                    return Err("invalid file name".to_string());
                }
                let shared = Arc::clone(&self.shared);
                let iounit = self.iounit();
                let f = self
                    .fids
                    .get_mut(&fid)
                    .ok_or_else(|| "unknown fid".to_string())?;
                if f.opened {
                    return Err("fid already open".to_string());
                }
                if !f.is_dir {
                    return Err("cannot create inside a non-directory".to_string());
                }
                let child_rel = join_rel(&f.path, &name);
                if shared.registry.get(&child_rel).is_some() {
                    return Err("name conflicts with virtual endpoint".to_string());
                }
                let full = shared.resolve_real_path(&child_rel)?;
                let is_dir = (perm & DMDIR) != 0;
                if is_dir {
                    fs::create_dir(&full).map_err(|e| format!("mkdir failed: {e}"))?;
                    f.path = child_rel.clone();
                    f.is_dir = true;
                    f.is_virtual_ep = false;
                    f.dir_snapshot = Some(Vec::new());
                    f.opened = true;
                    f.open_mode = mode;
                    Ok(Rmessage::Create {
                        qid: Qid::dir(qid_hash(&child_rel), 0),
                        iounit,
                    })
                } else {
                    let access = mode & 0x03;
                    let file = OpenOptions::new()
                        .create_new(true)
                        .read(access == OREAD || access == ORDWR || access == OEXEC)
                        .write(true)
                        .open(&full)
                        .map_err(|e| format!("create failed: {e}"))?;
                    f.path = child_rel.clone();
                    f.is_dir = false;
                    f.is_virtual_ep = false;
                    f.file = Some(file);
                    f.opened = true;
                    f.open_mode = mode;
                    Ok(Rmessage::Create {
                        qid: Qid::file(qid_hash(&child_rel), 0),
                        iounit,
                    })
                }
            }

            Tmessage::Read { fid, offset, count } => {
                let max_count = count.min(self.iounit());
                let shared = Arc::clone(&self.shared);
                let f = self
                    .fids
                    .get_mut(&fid)
                    .ok_or_else(|| "unknown fid".to_string())?;
                if !f.opened {
                    return Err("fid not open".to_string());
                }

                if f.is_dir {
                    let snap = f
                        .dir_snapshot
                        .as_deref()
                        .ok_or_else(|| "directory not open".to_string())?;
                    return Ok(Rmessage::Read {
                        data: slice_dir_entries(snap, offset as usize, max_count as usize),
                    });
                }

                if f.is_virtual_ep {
                    if !shared.registry.allows_ip(&f.path, self.peer_ip) {
                        return Err("access denied: client IP not allowed for endpoint".to_string());
                    }
                    let ep = shared
                        .registry
                        .get(&f.path)
                        .ok_or_else(|| "endpoint not found".to_string())?;
                    let ctx = shared.endpoint_context();
                    if offset == 0 || f.virtual_snapshot.is_none() {
                        let full = ep.read(&ctx, 0, u32::MAX)?;
                        f.virtual_snapshot = Some(full);
                    }
                    let data = f
                        .virtual_snapshot
                        .as_deref()
                        .map(|buf| {
                            let off = offset as usize;
                            if off >= buf.len() {
                                Vec::new()
                            } else {
                                let end = off.saturating_add(max_count as usize).min(buf.len());
                                buf[off..end].to_vec()
                            }
                        })
                        .unwrap_or_default();
                    return Ok(Rmessage::Read { data });
                }

                let file = f.file.as_mut().ok_or_else(|| "file not open".to_string())?;
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| format!("seek failed: {e}"))?;
                let mut buf = vec![0u8; max_count as usize];
                let n = file
                    .read(&mut buf)
                    .map_err(|e| format!("read failed: {e}"))?;
                buf.truncate(n);
                Ok(Rmessage::Read { data: buf })
            }

            Tmessage::Write { fid, offset, data } => {
                let shared = Arc::clone(&self.shared);
                let f = self
                    .fids
                    .get_mut(&fid)
                    .ok_or_else(|| "unknown fid".to_string())?;
                if !f.opened {
                    return Err("fid not open".to_string());
                }
                if f.is_dir {
                    return Err("cannot write to directory".to_string());
                }

                if f.is_virtual_ep {
                    if !shared.registry.allows_ip(&f.path, self.peer_ip) {
                        return Err("access denied: client IP not allowed for endpoint".to_string());
                    }
                    if shared.registry.is_read_only(&f.path) {
                        return Err("endpoint is read-only".to_string());
                    }
                    let ep = shared
                        .registry
                        .get(&f.path)
                        .ok_or_else(|| "endpoint not found".to_string())?;
                    let ctx = shared.endpoint_context();
                    let written = ep.write(&ctx, offset, &data)?;
                    // Invalidate cached read snapshot so next read reflects the write.
                    f.virtual_snapshot = None;
                    return Ok(Rmessage::Write { count: written });
                }

                if shared.read_only {
                    return Err("filesystem is read-only".to_string());
                }
                let file = f.file.as_mut().ok_or_else(|| "file not open".to_string())?;
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| format!("seek failed: {e}"))?;
                let n = file
                    .write(&data)
                    .map_err(|e| format!("write failed: {e}"))?;
                Ok(Rmessage::Write { count: n as u32 })
            }

            Tmessage::Clunk { fid } => {
                if self.fids.remove(&fid).is_none() {
                    return Err("unknown fid".to_string());
                }
                Ok(Rmessage::Clunk)
            }

            Tmessage::Remove { fid } => {
                // Per 9P2000 spec, Tremove always clunks the fid even on error.
                let f = self
                    .fids
                    .remove(&fid)
                    .ok_or_else(|| "unknown fid".to_string())?;
                if self.shared.read_only {
                    return Err("filesystem is read-only".to_string());
                }
                if f.is_virtual_ep || f.path.is_empty() {
                    return Err("cannot remove virtual endpoint or root".to_string());
                }
                let full = self.shared.resolve_real_path(&f.path)?;
                if f.is_dir {
                    fs::remove_dir(&full).map_err(|e| format!("rmdir failed: {e}"))?;
                } else {
                    fs::remove_file(&full).map_err(|e| format!("remove failed: {e}"))?;
                }
                Ok(Rmessage::Remove)
            }

            Tmessage::Stat { fid } => {
                let path = self
                    .fids
                    .get(&fid)
                    .ok_or_else(|| "unknown fid".to_string())?
                    .path
                    .clone();
                let stat = self.shared.stat_path(&path)?;
                Ok(Rmessage::Stat { stat })
            }

            Tmessage::Wstat { fid, stat } => {
                if self.shared.read_only {
                    return Err("filesystem is read-only".to_string());
                }
                let shared = Arc::clone(&self.shared);
                let f = self
                    .fids
                    .get_mut(&fid)
                    .ok_or_else(|| "unknown fid".to_string())?;
                if f.is_virtual_ep || f.path.is_empty() {
                    return Err("cannot wstat virtual endpoint or root".to_string());
                }
                let full = shared.resolve_real_path(&f.path)?;

                if stat.length != u64::MAX && !f.is_dir {
                    let file = OpenOptions::new()
                        .write(true)
                        .open(&full)
                        .map_err(|e| format!("wstat open failed: {e}"))?;
                    file.set_len(stat.length)
                        .map_err(|e| format!("truncate failed: {e}"))?;
                }

                if !stat.name.is_empty() {
                    if stat.name.contains('/')
                        || stat.name.contains('\\')
                        || stat.name.contains('\0')
                        || stat.name == "."
                        || stat.name == ".."
                    {
                        return Err("invalid rename target".to_string());
                    }
                    let parent = parent_rel(&f.path);
                    let new_rel = join_rel(&parent, &stat.name);
                    if new_rel != f.path {
                        let new_full = shared.resolve_real_path(&new_rel)?;
                        fs::rename(&full, &new_full)
                            .map_err(|e| format!("rename failed: {e}"))?;
                        f.path = new_rel;
                    }
                }

                Ok(Rmessage::Wstat)
            }
        }
    }
}

fn handle_connection(mut stream: TcpStream, peer_ip: IpAddr, shared: Arc<SharedState>) {
    let mut conn = ConnState::new(peer_ip, shared);
    loop {
        let max_size = conn.msize.max(MIN_MSIZE);
        let frame = match read_tmessage(&mut stream, max_size) {
            Ok(Some(f)) => f,
            Ok(None) => break,
            Err(e) => {
                let _ = write_rmessage(
                    &mut stream,
                    NOTAG,
                    &Rmessage::Error {
                        ename: format!("protocol error: {e}"),
                    },
                );
                break;
            }
        };
        let (tag, msg) = frame;
        let reply = conn.handle(msg);
        if write_rmessage(&mut stream, tag, &reply).is_err() {
            break;
        }
    }
}

/// Slices directory bytes along whole `Stat` record boundaries (per 9P2000 spec).
fn slice_dir_entries(all: &[u8], offset: usize, max_count: usize) -> Vec<u8> {
    let mut pos = 0usize;
    let mut out = Vec::new();
    while pos + 2 <= all.len() {
        let rec_inner = u16::from_le_bytes([all[pos], all[pos + 1]]) as usize;
        let rec_len = 2 + rec_inner;
        if pos + rec_len > all.len() {
            break;
        }
        if pos >= offset {
            if out.len() + rec_len > max_count {
                break;
            }
            out.extend_from_slice(&all[pos..pos + rec_len]);
        }
        pos += rec_len;
    }
    out
}

fn join_rel(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_string()
    } else {
        format!("{base}/{name}")
    }
}

fn parent_rel(rel: &str) -> String {
    match rel.rsplit_once('/') {
        Some((p, _)) => p.to_string(),
        None => String::new(),
    }
}

fn stat_from_metadata(name: &str, rel: &str, meta: &fs::Metadata, is_dir: bool) -> Stat {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs().min(u32::MAX as u64) as u32)
        .unwrap_or(0);
    let atime = meta
        .accessed()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs().min(u32::MAX as u64) as u32)
        .unwrap_or(mtime);
    let qid = if is_dir {
        Qid::dir(qid_hash(rel), mtime)
    } else {
        Qid::file(qid_hash(rel), mtime)
    };
    let mode = if is_dir { DMDIR | 0o755 } else { 0o644 };
    Stat {
        stype: 0,
        dev: 0,
        qid,
        mode,
        atime,
        mtime,
        length: if is_dir { 0 } else { meta.len() },
        name: name.to_string(),
        uid: "thinsrv".to_string(),
        gid: "thinsrv".to_string(),
        muid: "thinsrv".to_string(),
    }
}

fn now_unix_secs() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .min(u32::MAX as u64) as u32
}

fn qid_hash(rel: &str) -> u64 {
    // Deterministic FNV-1a 64-bit hash for stable Qid paths.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in rel.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}
