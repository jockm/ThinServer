//! Opt-in host-side git operations (`THINS_CAP_GIT`, Step 29).
//!
//! Runs `git` directly (never through a shell) with hooks, `core.fsmonitor`,
//! external/textconv diff, submodule recursion, and interactive prompts disabled.
//! All jobs run off the network thread, serialized per project, with a 120 s
//! timeout and a 4 MiB output cap.

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::Ipv4Addr;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::ServerConfig;
use crate::fs::sandbox::{is_git_component, path_contains_git};
use crate::proto::constants::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitPermission {
    Read,
    Commit,
    Remote,
}

impl GitPermission {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "read" => Some(Self::Read),
            "commit" => Some(Self::Commit),
            "remote" => Some(Self::Remote),
            _ => None,
        }
    }
}

pub fn required_permission(op: u16) -> Result<GitPermission, u16> {
    match op {
        THINS_GIT_OP_STATUS
        | THINS_GIT_OP_DIFF
        | THINS_GIT_OP_LOG
        | THINS_GIT_OP_SHOW
        | THINS_GIT_OP_BRANCHES => Ok(GitPermission::Read),
        THINS_GIT_OP_STAGE
        | THINS_GIT_OP_UNSTAGE
        | THINS_GIT_OP_COMMIT
        | THINS_GIT_OP_SWITCH
        | THINS_GIT_OP_DISCARD => Ok(GitPermission::Commit),
        THINS_GIT_OP_PULL | THINS_GIT_OP_PUSH => Ok(GitPermission::Remote),
        _ => Err(THINS_ERR_BAD_PACKET),
    }
}

#[derive(Debug, Clone)]
pub struct ClientGitGrant {
    pub project_dir: PathBuf,
    pub allow_read: bool,
    pub allow_commit: bool,
    pub allow_remote: bool,
}

impl ClientGitGrant {
    pub fn allows(&self, perm: GitPermission) -> bool {
        match perm {
            GitPermission::Read => self.allow_read,
            GitPermission::Commit => self.allow_commit,
            GitPermission::Remote => self.allow_remote,
        }
    }
}

/// Returns true if `repo` contains a `.git` directory or file.
pub fn has_git_dir(repo: &Path) -> bool {
    repo.join(".git").exists()
}

/// Validates that `project` stays strictly inside canonicalized `root_dir` and
/// does not traverse `.git` or parent directories.
pub fn validate_project_path(root_dir: &Path, project: &str) -> Result<PathBuf, u16> {
    if project.is_empty() || project.contains('\0') {
        return Err(THINS_ERR_ACCESS_DENIED);
    }
    let rel = Path::new(project);
    if rel.is_absolute() {
        return Err(THINS_ERR_ACCESS_DENIED);
    }
    let mut clean = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                if seg.to_str().is_some_and(is_git_component) {
                    return Err(THINS_ERR_ACCESS_DENIED);
                }
                clean.push(seg);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(THINS_ERR_ACCESS_DENIED);
            }
        }
    }
    let canon_root = fs::canonicalize(root_dir).map_err(|_| THINS_ERR_ACCESS_DENIED)?;
    let candidate = if clean.as_os_str().is_empty() {
        canon_root.clone()
    } else {
        canon_root.join(&clean)
    };
    let canon_proj = fs::canonicalize(&candidate).map_err(|_| THINS_ERR_ACCESS_DENIED)?;
    if !canon_proj.starts_with(&canon_root) {
        return Err(THINS_ERR_ACCESS_DENIED);
    }
    if let Ok(rel_canon) = canon_proj.strip_prefix(&canon_root) {
        if path_contains_git(rel_canon) {
            return Err(THINS_ERR_ACCESS_DENIED);
        }
    }
    Ok(canon_proj)
}

/// Rejects empty branch names, leading `-`, NUL, or `..` sequences.
pub fn validate_branch_name(name: &str) -> Result<(), u16> {
    if name.is_empty()
        || name.starts_with('-')
        || name.contains('\0')
        || name.contains("..")
        || name.contains('\n')
        || name.contains('\r')
    {
        return Err(THINS_ERR_BAD_PACKET);
    }
    Ok(())
}

/// Splits NUL- or newline-delimited data arguments (rejecting `.git` components).
fn parse_data_paths(input: &[u8]) -> Result<Vec<String>, u16> {
    let mut out = Vec::new();
    let sep = if input.contains(&0) { b'\0' } else { b'\n' };
    for chunk in input.split(|&b| b == sep) {
        if chunk.is_empty() {
            continue;
        }
        let s = std::str::from_utf8(chunk).map_err(|_| THINS_ERR_BAD_PACKET)?;
        if s.contains('\0') || Path::new(s).is_absolute() || path_contains_git(Path::new(s)) {
            return Err(THINS_ERR_ACCESS_DENIED);
        }
        out.push(s.to_string());
    }
    Ok(out)
}

fn empty_hooks_path() -> &'static str {
    if cfg!(windows) {
        "NUL"
    } else {
        "/dev/null"
    }
}

/// Terminates `child` and any descendant processes it spawned.
fn kill_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        const SIGKILL: i32 = 9;
        let pid = child.id() as i32;
        if pid > 0 {
            // Child was spawned with process_group(0), so -pid targets its group.
            unsafe {
                let _ = kill(-pid, SIGKILL);
            }
        }
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &child.id().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

/// Builds a hardened `git` command for a fixed `THINS_GIT_OP_*` operation.
/// Never invokes a shell; disables hooks, fsmonitor, ext-diff, textconv,
/// submodule recursion, and interactive prompts.
pub fn build_git_command(
    repo: &Path,
    op: u16,
    flags: u16,
    input: &[u8],
) -> Result<(Command, Option<Vec<u8>>), u16> {
    let _ = required_permission(op)?;
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .arg("-c")
        .arg(format!("core.hooksPath={}", empty_hooks_path()))
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-c")
        .arg("submodule.recurse=false")
        .arg("-c")
        .arg("diff.external=")
        .arg("-c")
        .arg("pager.diff=false")
        .env("GIT_DIR", repo.join(".git"))
        .env("GIT_WORK_TREE", repo)
        .env("GIT_LITERAL_PATHSPECS", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true")
        .env("GIT_PAGER", "cat")
        .env("GIT_ASKPASS", "true")
        .env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut stdin_data: Option<Vec<u8>> = None;

    match op {
        THINS_GIT_OP_STATUS => {
            cmd.args(["status", "--porcelain=v2", "--branch", "-z"]);
        }
        THINS_GIT_OP_DIFF => {
            cmd.args(["diff", "--no-ext-diff", "--no-textconv"]);
            if (flags & THINS_GIT_FLAG_STAGED) != 0 {
                cmd.arg("--cached");
            }
            let paths = parse_data_paths(input)?;
            if !paths.is_empty() {
                cmd.arg("--").args(paths);
            }
        }
        THINS_GIT_OP_LOG => {
            // Optional input: NUL- or newline-separated [count, rev].
            let sep = if input.contains(&0) { b'\0' } else { b'\n' };
            let mut parts = input
                .split(|&b| b == sep)
                .filter(|s| !s.is_empty());
            let count = parts
                .next()
                .and_then(|b| std::str::from_utf8(b).ok())
                .and_then(|s| s.trim().parse::<u32>().ok())
                .unwrap_or(100)
                .clamp(1, 10_000);
            cmd.args([
                "log",
                "--no-color",
                "-z",
                "-n",
                &count.to_string(),
                "--format=%H%x00%an%x00%at%x00%s",
            ]);
            if let Some(rev_bytes) = parts.next() {
                let rev = std::str::from_utf8(rev_bytes)
                    .map_err(|_| THINS_ERR_BAD_PACKET)?
                    .trim();
                if !rev.is_empty() {
                    validate_branch_name(rev)?;
                    cmd.arg(rev);
                }
            }
        }
        THINS_GIT_OP_SHOW => {
            cmd.args(["show", "--no-ext-diff", "--no-textconv", "--no-color"]);
            if input.contains(&0) {
                let mut parts = input.split(|&b| b == 0).filter(|s| !s.is_empty());
                let rev = parts
                    .next()
                    .ok_or(THINS_ERR_BAD_PACKET)
                    .and_then(|b| std::str::from_utf8(b).map_err(|_| THINS_ERR_BAD_PACKET))?
                    .trim();
                validate_branch_name(rev)?;
                if let Some(path_bytes) = parts.next() {
                    let path = std::str::from_utf8(path_bytes)
                        .map_err(|_| THINS_ERR_BAD_PACKET)?
                        .trim();
                    if path.is_empty()
                        || path.contains('\0')
                        || Path::new(path).is_absolute()
                        || path_contains_git(Path::new(path))
                    {
                        return Err(THINS_ERR_ACCESS_DENIED);
                    }
                    cmd.arg(format!("{rev}:{path}"));
                } else {
                    cmd.arg(rev);
                }
            } else {
                let spec = std::str::from_utf8(input)
                    .map_err(|_| THINS_ERR_BAD_PACKET)?
                    .trim();
                if let Some((rev, path)) = spec.split_once(':') {
                    validate_branch_name(rev)?;
                    if path.is_empty()
                        || Path::new(path).is_absolute()
                        || path_contains_git(Path::new(path))
                    {
                        return Err(THINS_ERR_ACCESS_DENIED);
                    }
                    cmd.arg(format!("{rev}:{path}"));
                } else if !spec.is_empty() {
                    validate_branch_name(spec)?;
                    cmd.arg(spec);
                }
            }
        }
        THINS_GIT_OP_BRANCHES => {
            cmd.args(["branch", "--no-color", "--list"]);
        }
        THINS_GIT_OP_STAGE => {
            let paths = parse_data_paths(input)?;
            if paths.is_empty() {
                return Err(THINS_ERR_BAD_PACKET);
            }
            cmd.arg("add").arg("--").args(paths);
        }
        THINS_GIT_OP_UNSTAGE => {
            let paths = parse_data_paths(input)?;
            if paths.is_empty() {
                return Err(THINS_ERR_BAD_PACKET);
            }
            cmd.args(["reset", "HEAD", "--"]).args(paths);
        }
        THINS_GIT_OP_COMMIT => {
            if input.is_empty() {
                return Err(THINS_ERR_BAD_PACKET);
            }
            cmd.args(["commit", "-F", "-"]);
            stdin_data = Some(input.to_vec());
        }
        THINS_GIT_OP_SWITCH => {
            let branch = std::str::from_utf8(input)
                .map_err(|_| THINS_ERR_BAD_PACKET)?
                .trim();
            validate_branch_name(branch)?;
            cmd.arg("switch");
            if (flags & THINS_GIT_FLAG_CREATE) != 0 {
                cmd.arg("-c");
            }
            cmd.arg("--").arg(branch);
        }
        THINS_GIT_OP_DISCARD => {
            let paths = parse_data_paths(input)?;
            if paths.is_empty() {
                return Err(THINS_ERR_BAD_PACKET);
            }
            cmd.args(["checkout", "--"]).args(paths);
        }
        THINS_GIT_OP_PULL => {
            cmd.args(["pull", "--ff-only", "--no-edit"]);
        }
        THINS_GIT_OP_PUSH => {
            // Never force push.
            cmd.arg("push");
        }
        _ => return Err(THINS_ERR_BAD_PACKET),
    }

    cmd.stdin(if stdin_data.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    Ok((cmd, stdin_data))
}

#[derive(Debug)]
struct JobShared {
    output: Vec<u8>,
    stderr: Vec<u8>,
    state: u16,
    exit_code: i32,
}

struct GitJob {
    session_id: u16,
    repo: PathBuf,
    op: u16,
    flags: u16,
    input: Vec<u8>,
    started: bool,
    cancelled: Arc<AtomicBool>,
    shared: Arc<Mutex<JobShared>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitReadResult {
    pub state: u16,
    pub exit_code: i32,
    pub data: Vec<u8>,
    pub eof: bool,
}

/// Manages per-client git project grants and up to 4 concurrent jobs per session.
#[derive(Default)]
pub struct GitJobManager {
    grants: HashMap<Ipv4Addr, HashMap<String, ClientGitGrant>>,
    project_locks: HashMap<PathBuf, Arc<Mutex<()>>>,
    next_job_id: u16,
    jobs: HashMap<u16, GitJob>,
}

impl GitJobManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads per-client `[[clients.git]]` grants from `ServerConfig`.
    /// Entries pointing outside `root_dir` or containing `.git` are ignored.
    pub fn from_config(cfg: &ServerConfig) -> Self {
        let mut mgr = Self::new();
        for client in &cfg.clients {
            if client.git.is_empty() {
                continue;
            }
            let root = client
                .root_dir
                .as_deref()
                .unwrap_or(&cfg.default_root_dir);
            for g in &client.git {
                let Ok(project_dir) = validate_project_path(root, &g.project) else {
                    eprintln!(
                        "thinsrv: ignoring git grant for {} project {:?}: invalid path",
                        client.ip, g.project
                    );
                    continue;
                };
                if !has_git_dir(&project_dir) {
                    eprintln!(
                        "thinsrv: ignoring git grant for {} project {:?}: missing .git at {}",
                        client.ip,
                        g.project,
                        project_dir.display()
                    );
                    continue;
                }
                let mut allow_read = false;
                let mut allow_commit = false;
                let mut allow_remote = false;
                for p in &g.allow {
                    match GitPermission::from_name(p) {
                        Some(GitPermission::Read) => allow_read = true,
                        Some(GitPermission::Commit) => allow_commit = true,
                        Some(GitPermission::Remote) => allow_remote = true,
                        None => {}
                    }
                }
                mgr.grants.entry(client.ip).or_default().insert(
                    g.project.clone(),
                    ClientGitGrant {
                        project_dir,
                        allow_read,
                        allow_commit,
                        allow_remote,
                    },
                );
            }
        }
        for (ip, link) in cfg.serial_link_ips() {
            if link.git.is_empty() {
                continue;
            }
            let root = link
                .root_dir
                .as_deref()
                .unwrap_or(&cfg.default_root_dir);
            for g in &link.git {
                let Ok(project_dir) = validate_project_path(root, &g.project) else {
                    eprintln!(
                        "thinsrv: ignoring git grant for serial link {} ({}) project {:?}: invalid path",
                        ip, link.device, g.project
                    );
                    continue;
                };
                if !has_git_dir(&project_dir) {
                    eprintln!(
                        "thinsrv: ignoring git grant for serial link {} ({}) project {:?}: missing .git at {}",
                        ip,
                        link.device,
                        g.project,
                        project_dir.display()
                    );
                    continue;
                }
                let mut allow_read = false;
                let mut allow_commit = false;
                let mut allow_remote = false;
                for p in &g.allow {
                    match GitPermission::from_name(p) {
                        Some(GitPermission::Read) => allow_read = true,
                        Some(GitPermission::Commit) => allow_commit = true,
                        Some(GitPermission::Remote) => allow_remote = true,
                        None => {}
                    }
                }
                mgr.grants.entry(ip).or_default().insert(
                    g.project.clone(),
                    ClientGitGrant {
                        project_dir,
                        allow_read,
                        allow_commit,
                        allow_remote,
                    },
                );
            }
        }
        mgr
    }

    /// Returns true if `ip` has at least one configured git project grant.
    pub fn client_has_git(&self, ip: Ipv4Addr) -> bool {
        self.grants.get(&ip).is_some_and(|m| !m.is_empty())
    }

    /// Directly registers a grant (useful in tests).
    pub fn register_grant(&mut self, ip: Ipv4Addr, name: String, grant: ClientGitGrant) {
        self.grants.entry(ip).or_default().insert(name, grant);
    }

    pub fn open_count_for_session(&self, session_id: u16) -> usize {
        self.jobs
            .values()
            .filter(|j| j.session_id == session_id)
            .count()
    }

    pub fn close_all_for_session(&mut self, session_id: u16) {
        self.jobs.retain(|_, j| {
            if j.session_id == session_id {
                j.cancelled.store(true, Ordering::Relaxed);
                false
            } else {
                true
            }
        });
    }

    fn alloc_job_id(&mut self) -> Result<u16, u16> {
        for _ in 0..u16::MAX {
            let id = if self.next_job_id == 0 {
                1
            } else {
                self.next_job_id
            };
            self.next_job_id = id.wrapping_add(1);
            if !self.jobs.contains_key(&id) {
                return Ok(id);
            }
        }
        Err(THINS_ERR_QUOTA_EXCEEDED)
    }

    /// Opens a git job after checking client grant and op permission (`GIT_OPEN`).
    pub fn open(
        &mut self,
        ip: Ipv4Addr,
        session_id: u16,
        project: &str,
        op: u16,
        flags: u16,
    ) -> Result<u16, u16> {
        let perm = required_permission(op)?;
        let grant = self
            .grants
            .get(&ip)
            .and_then(|m| m.get(project))
            .ok_or(THINS_ERR_ACCESS_DENIED)?;
        if !grant.allows(perm) {
            return Err(THINS_ERR_ACCESS_DENIED);
        }
        let repo = grant.project_dir.clone();
        if !has_git_dir(&repo) {
            eprintln!(
                "thinsrv: refusing GIT_OPEN for {} project {:?}: missing .git at {}",
                ip,
                project,
                repo.display()
            );
            return Err(THINS_ERR_ACCESS_DENIED);
        }
        if self.open_count_for_session(session_id) >= THINS_GIT_MAX_JOBS_PER_SESSION {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }
        let job_id = self.alloc_job_id()?;
        self.jobs.insert(
            job_id,
            GitJob {
                session_id,
                repo,
                op,
                flags,
                input: Vec::new(),
                started: false,
                cancelled: Arc::new(AtomicBool::new(false)),
                shared: Arc::new(Mutex::new(JobShared {
                    output: Vec::new(),
                    stderr: Vec::new(),
                    state: THINS_GIT_STATE_RUNNING,
                    exit_code: 0,
                })),
            },
        );
        Ok(job_id)
    }

    /// Appends input data (paths, branch name, or commit message) before `run`.
    pub fn write(&mut self, session_id: u16, job_id: u16, data: &[u8]) -> Result<(), u16> {
        let cur_len = self
            .jobs
            .get(&job_id)
            .filter(|j| j.session_id == session_id)
            .ok_or(THINS_ERR_BAD_HANDLE)?
            .input
            .len() as u32;
        self.write_at(session_id, job_id, cur_len, data)
    }

    /// Writes input data at an explicit byte `offset` before `run` (idempotent for out-of-order chunks).
    pub fn write_at(
        &mut self,
        session_id: u16,
        job_id: u16,
        offset: u32,
        data: &[u8],
    ) -> Result<(), u16> {
        let job = self
            .jobs
            .get_mut(&job_id)
            .filter(|j| j.session_id == session_id)
            .ok_or(THINS_ERR_BAD_HANDLE)?;
        if job.started {
            return Err(THINS_ERR_CONFLICT);
        }
        let off = offset as usize;
        let end = off.checked_add(data.len()).ok_or(THINS_ERR_BAD_PACKET)?;
        if end > THINS_GIT_MAX_OUTPUT_BYTES {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }
        if job.input.len() < end {
            job.input.resize(end, 0);
        }
        job.input[off..end].copy_from_slice(data);
        Ok(())
    }

    /// Starts executing the job on a background thread serialized per project.
    /// Repeated calls for an already-started job are a safe no-op (ACK).
    pub fn run(&mut self, session_id: u16, job_id: u16) -> Result<(), u16> {
        let (repo, op, flags, input, cancelled, shared) = {
            let job = self
                .jobs
                .get_mut(&job_id)
                .filter(|j| j.session_id == session_id)
                .ok_or(THINS_ERR_BAD_HANDLE)?;
            if job.started {
                return Ok(());
            }
            job.started = true;
            (
                job.repo.clone(),
                job.op,
                job.flags,
                std::mem::take(&mut job.input),
                Arc::clone(&job.cancelled),
                Arc::clone(&job.shared),
            )
        };

        let (mut cmd, stdin_data) = build_git_command(&repo, op, flags, &input)?;
        let project_lock = Arc::clone(
            self.project_locks
                .entry(repo)
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        );

        thread::Builder::new()
            .name("thinsrv-git".to_string())
            .spawn(move || {
                let _guard = project_lock.lock().unwrap_or_else(|e| e.into_inner());
                if cancelled.load(Ordering::Relaxed) {
                    let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
                    st.state = THINS_GIT_STATE_ENDED;
                    st.exit_code = -1;
                    return;
                }
                let mut child = match cmd.spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
                        st.output
                            .extend_from_slice(format!("git spawn failed: {e}\n").as_bytes());
                        st.state = THINS_GIT_STATE_ENDED;
                        st.exit_code = -1;
                        return;
                    }
                };
                if let (Some(bytes), Some(mut stdin)) = (stdin_data, child.stdin.take()) {
                    let _ = stdin.write_all(&bytes);
                    drop(stdin);
                }

                let stdout = child.stdout.take();
                let stderr = child.stderr.take();
                let shared_out = Arc::clone(&shared);
                let out_reader = stdout.map(|mut s| {
                    thread::spawn(move || {
                        let mut buf = [0u8; 4096];
                        loop {
                            match s.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    let mut st =
                                        shared_out.lock().unwrap_or_else(|p| p.into_inner());
                                    if st.output.len() + n > THINS_GIT_MAX_OUTPUT_BYTES {
                                        let keep =
                                            THINS_GIT_MAX_OUTPUT_BYTES.saturating_sub(st.output.len());
                                        st.output.extend_from_slice(&buf[..keep]);
                                        st.state = THINS_GIT_STATE_LIMIT;
                                        break;
                                    }
                                    st.output.extend_from_slice(&buf[..n]);
                                }
                            }
                        }
                    })
                });
                let shared_err = Arc::clone(&shared);
                let err_reader = stderr.map(|mut s| {
                    thread::spawn(move || {
                        let mut buf = [0u8; 4096];
                        loop {
                            match s.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    let mut st =
                                        shared_err.lock().unwrap_or_else(|p| p.into_inner());
                                    if st.stderr.len() + n > THINS_GIT_MAX_OUTPUT_BYTES {
                                        let keep =
                                            THINS_GIT_MAX_OUTPUT_BYTES.saturating_sub(st.stderr.len());
                                        st.stderr.extend_from_slice(&buf[..keep]);
                                        st.state = THINS_GIT_STATE_LIMIT;
                                        break;
                                    }
                                    st.stderr.extend_from_slice(&buf[..n]);
                                }
                            }
                        }
                    })
                });

                let started = Instant::now();
                let timeout = Duration::from_millis(THINS_GIT_TIMEOUT_MS);
                let mut timed_out = false;
                let exit_code = loop {
                    if cancelled.load(Ordering::Relaxed) {
                        kill_process_tree(&mut child);
                        let _ = child.wait();
                        break -1;
                    }
                    if started.elapsed() >= timeout {
                        timed_out = true;
                        kill_process_tree(&mut child);
                        let _ = child.wait();
                        break -1;
                    }
                    match child.try_wait() {
                        Ok(Some(status)) => break status.code().unwrap_or(-1),
                        Ok(None) => thread::sleep(Duration::from_millis(5)),
                        Err(_) => break -1,
                    }
                };

                if let Some(h) = out_reader {
                    let _ = h.join();
                }
                if let Some(h) = err_reader {
                    let _ = h.join();
                }

                let mut st = shared.lock().unwrap_or_else(|p| p.into_inner());
                if exit_code != 0 && !st.stderr.is_empty() {
                    let err_bytes = std::mem::take(&mut st.stderr);
                    if st.output.len() + err_bytes.len() <= THINS_GIT_MAX_OUTPUT_BYTES {
                        st.output.extend_from_slice(&err_bytes);
                    }
                } else {
                    st.stderr.clear();
                }
                if timed_out {
                    st.state = THINS_GIT_STATE_LIMIT;
                } else if st.state == THINS_GIT_STATE_RUNNING {
                    st.state = THINS_GIT_STATE_ENDED;
                }
                st.exit_code = exit_code;
            })
            .map_err(|_| THINS_ERR_IO_ERROR)?;

        Ok(())
    }

    /// Non-blocking, offset-idempotent read of job output (`GIT_READ`).
    pub fn read(
        &self,
        session_id: u16,
        job_id: u16,
        offset: u32,
        max_bytes: u16,
    ) -> Result<GitReadResult, u16> {
        let job = self
            .jobs
            .get(&job_id)
            .filter(|j| j.session_id == session_id)
            .ok_or(THINS_ERR_BAD_HANDLE)?;
        let st = job.shared.lock().unwrap_or_else(|p| p.into_inner());
        let off = offset as usize;
        let cap = (max_bytes as usize).min(THINS_GIT_MAX_READ_BYTES);
        let data = if off >= st.output.len() {
            Vec::new()
        } else {
            let end = off.saturating_add(cap).min(st.output.len());
            st.output[off..end].to_vec()
        };
        let done = st.state != THINS_GIT_STATE_RUNNING;
        let eof = done && off.saturating_add(data.len()) >= st.output.len();
        Ok(GitReadResult {
            state: st.state,
            exit_code: st.exit_code,
            data,
            eof,
        })
    }

    /// Cancels and removes a job (`GIT_CLOSE`).
    pub fn close(&mut self, session_id: u16, job_id: u16) -> Result<(), u16> {
        match self.jobs.get(&job_id) {
            Some(job) if job.session_id == session_id => {
                job.cancelled.store(true, Ordering::Relaxed);
                self.jobs.remove(&job_id);
                Ok(())
            }
            _ => Err(THINS_ERR_BAD_HANDLE),
        }
    }
}
