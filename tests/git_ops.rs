use std::collections::HashMap;
use std::fs;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use thinsrv::config::ServerConfig;
use thinsrv::core::router::{ConsoleSessionState, PacketRouter};
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::git::{
    validate_branch_name, validate_project_path, ClientGitGrant, GitJobManager,
};
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::{Cursor, Header, Writer};
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_git_ops_{tag}_{nanos}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn init_test_repo(dir: &PathBuf) {
    let run = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    };
    run(&["init"]);
    run(&["config", "user.email", "test@thinsrv.local"]);
    run(&["config", "user.name", "ThinServer Test"]);
}

fn wait_for_job(mgr: &GitJobManager, sid: u16, job_id: u16) -> thinsrv::git::GitReadResult {
    for _ in 0..400 {
        let res = mgr.read(sid, job_id, 0, 960).unwrap();
        if res.state != THINS_GIT_STATE_RUNNING {
            return res;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("git job {job_id} timed out");
}

#[test]
fn test_git_toml_parsing_and_path_validation() {
    let default_cfg = ServerConfig::default();
    assert!(default_cfg.clients[0].git.is_empty());

    let parsed: ServerConfig = toml::from_str(
        r#"
[[clients]]
ip = "192.168.1.50"

[[clients.git]]
project = "myrepo"
allow = ["read", "commit"]
"#,
    )
    .unwrap();
    assert_eq!(parsed.clients[0].git.len(), 1);
    assert_eq!(parsed.clients[0].git[0].project, "myrepo");
    assert_eq!(parsed.clients[0].git[0].allow, vec!["read", "commit"]);

    let root = unique_temp_dir("val");
    fs::create_dir_all(root.join("repo")).unwrap();
    assert!(validate_project_path(&root, "repo").is_ok());
    assert_eq!(
        validate_project_path(&root, "../outside"),
        Err(THINS_ERR_ACCESS_DENIED)
    );
    assert_eq!(
        validate_project_path(&root, "/etc"),
        Err(THINS_ERR_ACCESS_DENIED)
    );
    assert_eq!(
        validate_project_path(&root, "repo/.git"),
        Err(THINS_ERR_ACCESS_DENIED)
    );

    assert!(validate_branch_name("feature/test").is_ok());
    assert_eq!(validate_branch_name("-b"), Err(THINS_ERR_BAD_PACKET));
    assert_eq!(validate_branch_name("--orphan"), Err(THINS_ERR_BAD_PACKET));
    assert_eq!(validate_branch_name("a..b"), Err(THINS_ERR_BAD_PACKET));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_git_permissions_hook_disabled_and_dash_dash_filename() {
    let root = unique_temp_dir("sec");
    let repo = root.join("proj");
    fs::create_dir_all(&repo).unwrap();
    init_test_repo(&repo);

    // Install a pre-commit hook that creates a marker file if executed.
    let marker = root.join("hook_ran");
    let hook = repo.join(".git/hooks/pre-commit");
    fs::write(
        &hook,
        format!("#!/bin/sh\ntouch {}\nexit 1\n", marker.display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&hook).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&hook, perms).unwrap();
    }

    // File literally named `--force`.
    fs::write(repo.join("--force"), b"hello\n").unwrap();

    let allowed_ip = Ipv4Addr::new(127, 0, 0, 1);
    let other_ip = Ipv4Addr::new(127, 0, 0, 2);
    let mut mgr = GitJobManager::new();
    mgr.register_grant(
        allowed_ip,
        "proj".to_string(),
        ClientGitGrant {
            project_dir: repo.clone(),
            allow_read: true,
            allow_commit: true,
            allow_remote: false,
        },
    );

    // Unconfigured client IP is denied.
    assert_eq!(
        mgr.open(other_ip, 1, "proj", THINS_GIT_OP_STATUS, 0),
        Err(THINS_ERR_ACCESS_DENIED)
    );
    // Remote op denied when allow_remote is false.
    assert_eq!(
        mgr.open(allowed_ip, 1, "proj", THINS_GIT_OP_PUSH, 0),
        Err(THINS_ERR_ACCESS_DENIED)
    );

    // Stage `--force` safely after `--`.
    let stage_id = mgr
        .open(allowed_ip, 1, "proj", THINS_GIT_OP_STAGE, 0)
        .unwrap();
    mgr.write(1, stage_id, b"--force\0").unwrap();
    mgr.run(1, stage_id).unwrap();
    let res = wait_for_job(&mgr, 1, stage_id);
    assert_eq!(res.state, THINS_GIT_STATE_ENDED);
    assert_eq!(res.exit_code, 0, "stage stderr: {}", String::from_utf8_lossy(&res.data));
    mgr.close(1, stage_id).unwrap();

    // Commit must succeed and MUST NOT execute `.git/hooks/pre-commit`.
    let commit_id = mgr
        .open(allowed_ip, 1, "proj", THINS_GIT_OP_COMMIT, 0)
        .unwrap();
    mgr.write(1, commit_id, b"add --force file\n").unwrap();
    mgr.run(1, commit_id).unwrap();
    let res = wait_for_job(&mgr, 1, commit_id);
    assert_eq!(res.exit_code, 0, "commit failed: {}", String::from_utf8_lossy(&res.data));
    assert!(!marker.exists(), "repo hook must NOT execute");
    mgr.close(1, commit_id).unwrap();

    // STATUS output is offset-idempotent and readable twice.
    let st_id = mgr
        .open(allowed_ip, 1, "proj", THINS_GIT_OP_STATUS, 0)
        .unwrap();
    mgr.run(1, st_id).unwrap();
    let r1 = wait_for_job(&mgr, 1, st_id);
    let r2 = mgr.read(1, st_id, 0, 960).unwrap();
    assert_eq!(r1.data, r2.data);
    assert!(r1.eof);
    mgr.close(1, st_id).unwrap();

    // Up to 4 concurrent jobs per session; 5th returns QUOTA_EXCEEDED.
    let mut ids = Vec::new();
    for _ in 0..THINS_GIT_MAX_JOBS_PER_SESSION {
        ids.push(mgr.open(allowed_ip, 1, "proj", THINS_GIT_OP_STATUS, 0).unwrap());
    }
    assert_eq!(
        mgr.open(allowed_ip, 1, "proj", THINS_GIT_OP_STATUS, 0),
        Err(THINS_ERR_QUOTA_EXCEEDED)
    );
    for id in ids {
        mgr.close(1, id).unwrap();
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_router_git_cap_per_client() {
    let root = unique_temp_dir("router");
    let repo = root.join("proj");
    fs::create_dir_all(&repo).unwrap();
    init_test_repo(&repo);

    let git_ip = Ipv4Addr::new(127, 0, 0, 1);
    let plain_ip = Ipv4Addr::new(127, 0, 0, 2);
    let mut pcfg = PolicyConfig::default();
    pcfg.enforce_allowlist = true;
    pcfg.allowed_ips.insert(git_ip);
    pcfg.allowed_ips.insert(plain_ip);
    let mut pol = PolicyGuard::new(pcfg);
    let mut sessions = SessionStore::new();
    let mut scfg = ServerConfig::default();
    scfg.default_root_dir = root.clone();
    scfg.clients[0].root_dir = Some(root.clone());
    let mut fs_mgr = ClientFsManager::from_config(&scfg).unwrap();
    let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut git = GitJobManager::new();
    git.register_grant(
        git_ip,
        "proj".to_string(),
        ClientGitGrant {
            project_dir: repo.clone(),
            allow_read: true,
            allow_commit: false,
            allow_remote: false,
        },
    );

    let mut router =
        PacketRouter::new(&mut pol, &mut sessions, &mut fs_mgr, &mut consoles).with_git(&mut git);

    let open_session = |r: &mut PacketRouter<'_>, ip: Ipv4Addr, sid: u16| -> u16 {
        let mut w = Writer::new(16);
        w.write_u16(0);
        w.write_u16(640);
        w.write_u16(480);
        w.write_u16(3);
        w.write_padded_bytes(b"App");
        let h = Header {
            version: THINS_PROTO_VER,
            msg_type: THINS_MSG_SESSION_OPEN,
            flags: 0,
            session_id: sid,
            seq: 1,
            payload_len: 0,
            status: 0,
        };
        let src = SocketAddrV4::new(ip, 5000);
        let out = r.handle_datagram(src, &h.encode(&w.into_bytes()).unwrap(), 10);
        assert_eq!(out[0].header.msg_type, THINS_MSG_SESSION_OPEN_RESP);
        let mut c = Cursor::new(&out[0].payload);
        let _max_tabs = c.read_u16().unwrap();
        let _max_elems = c.read_u16().unwrap();
        let _ver = c.read_u16().unwrap();
        c.read_u16().unwrap()
    };

    assert_ne!(open_session(&mut router, git_ip, 1) & THINS_CAP_GIT, 0);
    assert_eq!(open_session(&mut router, plain_ip, 2) & THINS_CAP_GIT, 0);

    let _ = fs::remove_dir_all(&root);
}
