use std::collections::HashSet;
use std::fs;
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use thinsrv::fs::sandbox::{is_git_component, FsSandbox};
use thinsrv::ninep::proto::*;
use thinsrv::ninep::{EndpointRegistry, NinePServer};
use thinsrv::proto::constants::*;

fn make_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_git_block_{label}_{nanos}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn rpc(stream: &mut TcpStream, tag: u16, msg: &Tmessage) -> Rmessage {
    write_tmessage(stream, tag, msg).unwrap();
    let (rtag, rmsg) = read_rmessage(stream, MAX_MSIZE).unwrap();
    assert_eq!(rtag, tag);
    rmsg
}

fn decode_dir_names(data: &[u8]) -> Vec<String> {
    let mut cur = Cursor::new(data);
    let mut names = Vec::new();
    while !cur.is_empty() {
        let stat = Stat::decode(&mut cur).unwrap();
        names.push(stat.name);
    }
    names
}

#[test]
fn test_is_git_component_matching() {
    for blocked in [
        ".git", ".GIT", ".Git", ".git.", ".git ", ".GIT..", "git~1", "GIT~1", "GIT~12", "Git~0.",
    ] {
        assert!(is_git_component(blocked), "expected blocked: {blocked:?}");
    }
    for allowed in [
        ".gitignore",
        ".gitattributes",
        ".github",
        ".gitmodules",
        "my.git",
        "git~",
        "git~a",
        "git_dir",
        "readme.md",
    ] {
        assert!(!is_git_component(allowed), "expected allowed: {allowed:?}");
    }
}

#[test]
fn test_fs_sandbox_blocks_all_git_ops() {
    let root = make_temp_dir("sandbox");
    fs::create_dir_all(root.join(".git/hooks")).unwrap();
    fs::write(root.join(".git/config"), b"[core]\n").unwrap();
    fs::create_dir_all(root.join("sub/.git")).unwrap();
    fs::write(root.join("sub/.git/HEAD"), b"ref: refs/heads/main\n").unwrap();
    fs::write(root.join(".gitignore"), b"target/\n").unwrap();
    fs::write(root.join("hello.txt"), b"hello").unwrap();

    let mut sb = FsSandbox::new(&root, false).unwrap();

    for path in [
        ".git",
        ".GIT",
        ".git.",
        "GIT~1",
        ".git/config",
        ".GIT/config",
        "sub/.git",
        "sub/.git/HEAD",
        "sub/.GIT/HEAD",
        "sub/GIT~1/config",
    ] {
        assert_eq!(
            sb.open(1, path, THINS_OPEN_READ, 16),
            Err(THINS_ERR_ACCESS_DENIED),
            "open read {path}"
        );
        assert_eq!(
            sb.open(1, path, THINS_OPEN_WRITE, 16),
            Err(THINS_ERR_ACCESS_DENIED),
            "open write {path}"
        );
        assert_eq!(
            sb.open(1, path, THINS_OPEN_WRITE | THINS_OPEN_CREATE, 16),
            Err(THINS_ERR_ACCESS_DENIED),
            "open create {path}"
        );
        assert_eq!(
            sb.stat(path).unwrap_err(),
            THINS_ERR_ACCESS_DENIED,
            "stat {path}"
        );
        assert_eq!(
            sb.delete(path, false),
            Err(THINS_ERR_ACCESS_DENIED),
            "delete file {path}"
        );
        assert_eq!(
            sb.delete(path, true),
            Err(THINS_ERR_ACCESS_DENIED),
            "delete dir {path}"
        );
        assert_eq!(
            sb.create_dir(path, false),
            Err(THINS_ERR_ACCESS_DENIED),
            "create_dir {path}"
        );
        assert_eq!(
            sb.set_meta(path, THINS_META_ATTR, THINS_ATTR_READONLY, 0),
            Err(THINS_ERR_ACCESS_DENIED),
            "set_meta {path}"
        );
        assert_eq!(
            sb.rename("hello.txt", path, true),
            Err(THINS_ERR_ACCESS_DENIED),
            "rename to {path}"
        );
        assert_eq!(
            sb.rename(path, "escaped.txt", true),
            Err(THINS_ERR_ACCESS_DENIED),
            "rename from {path}"
        );
    }

    assert_eq!(
        sb.list_paginated(".git", 0, 16, 0).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );

    // Non-.git siblings like `.gitignore` remain accessible.
    let (h, _) = sb.open(1, ".gitignore", THINS_OPEN_READ, 16).unwrap();
    sb.close(1, h).unwrap();

    // Directory listing hides `.git` while keeping `.gitignore` and `hello.txt`.
    let page = sb
        .list_paginated(".", 0, 16, THINS_LIST_FLAG_LONG_NAMES)
        .unwrap();
    let encoded = String::from_utf8_lossy(&page.encoded_entries);
    assert!(encoded.contains(".gitignore"));
    assert!(encoded.contains("hello.txt"));
    assert!(!encoded.contains(".git\0") && !encoded.contains(".git\u{0}"));
    // Exact check using entry count: `.gitignore`, `hello.txt`, `sub`.
    assert_eq!(page.entry_count, 3);

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(root.join(".git/config"), root.join("sneaky_link")).unwrap();
        assert_eq!(
            sb.open(1, "sneaky_link", THINS_OPEN_READ, 16),
            Err(THINS_ERR_ACCESS_DENIED)
        );
        assert_eq!(
            sb.stat("sneaky_link").unwrap_err(),
            THINS_ERR_ACCESS_DENIED
        );
        assert_eq!(
            sb.delete("sneaky_link", false),
            Err(THINS_ERR_ACCESS_DENIED)
        );
        assert_eq!(
            sb.set_meta("sneaky_link", THINS_META_ATTR, THINS_ATTR_READONLY, 0),
            Err(THINS_ERR_ACCESS_DENIED)
        );
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_ninep_blocks_all_git_ops() {
    let root = make_temp_dir("ninep");
    fs::create_dir_all(root.join(".git")).unwrap();
    fs::write(root.join(".git/config"), b"[core]\n").unwrap();
    fs::write(root.join(".gitignore"), b"target/\n").unwrap();
    fs::write(root.join("hello.txt"), b"hello").unwrap();

    let reg = Arc::new(EndpointRegistry::new());
    let srv = NinePServer::spawn(
        "127.0.0.1:0",
        root.clone(),
        false,
        HashSet::new(),
        false,
        DEFAULT_MSIZE,
        "ThinServer".to_string(),
        reg,
        None,
    )
    .unwrap();

    let mut stream = TcpStream::connect(srv.local_addr()).unwrap();

    match rpc(
        &mut stream,
        1,
        &Tmessage::Version {
            msize: DEFAULT_MSIZE,
            version: NINEP_VERSION.to_string(),
        },
    ) {
        Rmessage::Version { .. } => {}
        other => panic!("unexpected: {other:?}"),
    }

    match rpc(
        &mut stream,
        2,
        &Tmessage::Attach {
            fid: 1,
            afid: NOFID,
            uname: "tester".to_string(),
            aname: String::new(),
        },
    ) {
        Rmessage::Attach { .. } => {}
        other => panic!("unexpected: {other:?}"),
    }

    // Walk to .git, .GIT, .git., GIT~1 must fail with access denied.
    for (idx, name) in [".git", ".GIT", ".git.", "GIT~1"].iter().enumerate() {
        let resp = rpc(
            &mut stream,
            10 + idx as u16,
            &Tmessage::Walk {
                fid: 1,
                newfid: 100 + idx as u32,
                wnames: vec![name.to_string()],
            },
        );
        match resp {
            Rmessage::Error { ename } => assert!(
                ename.to_lowercase().contains("access denied"),
                "expected access denied for {name}, got: {ename}"
            ),
            other => panic!("expected error walking to {name}, got {other:?}"),
        }
    }

    // Create .git or .GIT must fail with access denied.
    for (idx, name) in [".git", ".GIT", "GIT~1"].iter().enumerate() {
        rpc(
            &mut stream,
            20 + idx as u16,
            &Tmessage::Walk {
                fid: 1,
                newfid: 20,
                wnames: vec![],
            },
        );
        let resp = rpc(
            &mut stream,
            30 + idx as u16,
            &Tmessage::Create {
                fid: 20,
                name: name.to_string(),
                perm: 0o644,
                mode: OWRITE,
            },
        );
        match resp {
            Rmessage::Error { ename } => assert!(
                ename.to_lowercase().contains("access denied"),
                "expected access denied creating {name}, got: {ename}"
            ),
            other => panic!("expected error creating {name}, got {other:?}"),
        }
        let _ = rpc(&mut stream, 40 + idx as u16, &Tmessage::Clunk { fid: 20 });
    }

    // Rename hello.txt -> .git via Wstat must fail.
    match rpc(
        &mut stream,
        50,
        &Tmessage::Walk {
            fid: 1,
            newfid: 30,
            wnames: vec!["hello.txt".to_string()],
        },
    ) {
        Rmessage::Walk { wqids } => assert_eq!(wqids.len(), 1),
        other => panic!("unexpected: {other:?}"),
    }
    let rename_stat = Stat {
        stype: 0,
        dev: 0,
        qid: Qid::file(0, 0),
        mode: u32::MAX,
        atime: u32::MAX,
        mtime: u32::MAX,
        length: u64::MAX,
        name: ".git".to_string(),
        uid: String::new(),
        gid: String::new(),
        muid: String::new(),
    };
    match rpc(
        &mut stream,
        51,
        &Tmessage::Wstat {
            fid: 30,
            stat: rename_stat,
        },
    ) {
        Rmessage::Error { ename } => {
            assert!(ename.to_lowercase().contains("access denied"), "{ename}")
        }
        other => panic!("expected error renaming to .git, got {other:?}"),
    }
    let _ = rpc(&mut stream, 52, &Tmessage::Clunk { fid: 30 });

    // Listing root hides `.git` while keeping `.gitignore` and `hello.txt`.
    rpc(
        &mut stream,
        60,
        &Tmessage::Walk {
            fid: 1,
            newfid: 40,
            wnames: vec![],
        },
    );
    rpc(
        &mut stream,
        61,
        &Tmessage::Open {
            fid: 40,
            mode: OREAD,
        },
    );
    let data = match rpc(
        &mut stream,
        62,
        &Tmessage::Read {
            fid: 40,
            offset: 0,
            count: 4096,
        },
    ) {
        Rmessage::Read { data } => data,
        other => panic!("unexpected: {other:?}"),
    };
    let names = decode_dir_names(&data);
    assert!(names.contains(&".gitignore".to_string()));
    assert!(names.contains(&"hello.txt".to_string()));
    assert!(!names.contains(&".git".to_string()));

    srv.stop();
    let _ = fs::remove_dir_all(&root);
}
