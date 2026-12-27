use std::collections::HashSet;
use std::fs;
use std::net::{Ipv4Addr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use thinsrv::config::ServerConfig;
use thinsrv::ninep::endpoints::{EndpointMode, FnEndpoint};
use thinsrv::ninep::proto::*;
use thinsrv::ninep::{EndpointRegistry, NinePServer};

fn make_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_9p_{label}_{nanos}"));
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
fn test_ninep_toml_config_parsing() {
    let raw = r#"
[ninep]
enabled = true
bind_addr = "127.0.0.1:5640"
msize = 4096

[[ninep.endpoints]]
path = "sys/status"
kind = "builtin"
handler = "status"

[[ninep.endpoints]]
path = "bin/cat_upper"
kind = "command"
command = "tr"
args = ["a-z", "A-Z"]
mode = "stdin_stdout"
timeout_ms = 2000
"#;
    let cfg: ServerConfig = toml::from_str(raw).unwrap();
    assert!(cfg.ninep.enabled);
    assert_eq!(cfg.ninep.msize, 4096);
    assert_eq!(cfg.ninep.endpoints.len(), 2);
    assert_eq!(cfg.ninep.endpoints[0].path, "sys/status");
    assert_eq!(cfg.ninep.endpoints[1].mode, EndpointMode::StdinStdout);
    assert_eq!(cfg.ninep.endpoints[1].timeout_ms, 2000);
}

#[test]
fn test_ninep_files_virtual_endpoints_and_commands() {
    let root = make_temp_dir("full");
    fs::write(root.join("seed.txt"), b"seed-data").unwrap();

    let mut reg = EndpointRegistry::new();
    reg.register_endpoint(
        "fn/greet",
        Arc::new(FnEndpoint::new(|ctx| {
            Ok(format!("hello from {}\n", ctx.server_name).into_bytes())
        })),
    )
    .unwrap();

    let toml_cfg = r#"
[[ninep.endpoints]]
path = "sys/status"
kind = "builtin"
handler = "status"

[[ninep.endpoints]]
path = "ctl/echo"
kind = "builtin"
handler = "echo"

[[ninep.endpoints]]
path = "bin/echo_arg"
kind = "command"
command = "echo"
args = ["hi-from-cmd"]
mode = "exec_on_read"

[[ninep.endpoints]]
path = "bin/upper"
kind = "command"
command = "tr"
args = ["a-z", "A-Z"]
mode = "stdin_stdout"
"#;
    let cfg: ServerConfig = toml::from_str(toml_cfg).unwrap();
    reg.register_from_config(&cfg.ninep.endpoints).unwrap();

    let mut allowed = HashSet::new();
    allowed.insert(Ipv4Addr::new(127, 0, 0, 1));

    let srv = NinePServer::spawn(
        "127.0.0.1:0",
        root.clone(),
        false,
        allowed,
        true,
        DEFAULT_MSIZE,
        "ThinTest".to_string(),
        Arc::new(reg),
        None,
    )
    .unwrap();

    let mut conn = TcpStream::connect(srv.local_addr()).unwrap();

    // Tversion
    match rpc(
        &mut conn,
        NOTAG,
        &Tmessage::Version {
            msize: 8192,
            version: NINEP_VERSION.to_string(),
        },
    ) {
        Rmessage::Version { msize, version } => {
            assert_eq!(msize, 8192);
            assert_eq!(version, NINEP_VERSION);
        }
        other => panic!("unexpected version reply: {other:?}"),
    }

    // Tauth returns Rerror (auth not yet enabled)
    match rpc(
        &mut conn,
        1,
        &Tmessage::Auth {
            afid: 99,
            uname: "tester".to_string(),
            aname: "".to_string(),
        },
    ) {
        Rmessage::Error { ename } => assert!(ename.contains("authentication")),
        other => panic!("expected Rerror for Tauth, got {other:?}"),
    }

    // Tattach
    match rpc(
        &mut conn,
        2,
        &Tmessage::Attach {
            fid: 1,
            afid: NOFID,
            uname: "tester".to_string(),
            aname: "".to_string(),
        },
    ) {
        Rmessage::Attach { qid } => assert!(qid.is_dir()),
        other => panic!("unexpected attach reply: {other:?}"),
    }

    // Walk + read root directory listing (merges real + virtual dirs)
    match rpc(
        &mut conn,
        3,
        &Tmessage::Walk {
            fid: 1,
            newfid: 2,
            wnames: vec![],
        },
    ) {
        Rmessage::Walk { wqids } => assert!(wqids.is_empty()),
        other => panic!("unexpected walk reply: {other:?}"),
    }
    assert!(matches!(
        rpc(&mut conn, 4, &Tmessage::Open { fid: 2, mode: OREAD }),
        Rmessage::Open { .. }
    ));
    let dir_bytes = match rpc(
        &mut conn,
        5,
        &Tmessage::Read {
            fid: 2,
            offset: 0,
            count: 4096,
        },
    ) {
        Rmessage::Read { data } => data,
        other => panic!("unexpected dir read: {other:?}"),
    };
    let names = decode_dir_names(&dir_bytes);
    for expected in ["bin", "ctl", "fn", "seed.txt", "sys"] {
        assert!(
            names.iter().any(|n| n == expected),
            "missing '{expected}' in {names:?}"
        );
    }
    assert!(matches!(
        rpc(&mut conn, 6, &Tmessage::Clunk { fid: 2 }),
        Rmessage::Clunk
    ));

    // Create, write, read, rename, and remove a real file
    assert!(matches!(
        rpc(
            &mut conn,
            7,
            &Tmessage::Walk {
                fid: 1,
                newfid: 3,
                wnames: vec![],
            },
        ),
        Rmessage::Walk { .. }
    ));
    assert!(matches!(
        rpc(
            &mut conn,
            8,
            &Tmessage::Create {
                fid: 3,
                name: "note.txt".to_string(),
                perm: 0o644,
                mode: ORDWR,
            },
        ),
        Rmessage::Create { .. }
    ));
    match rpc(
        &mut conn,
        9,
        &Tmessage::Write {
            fid: 3,
            offset: 0,
            data: b"hello 9p2000".to_vec(),
        },
    ) {
        Rmessage::Write { count } => assert_eq!(count, 12),
        other => panic!("unexpected write reply: {other:?}"),
    }
    match rpc(
        &mut conn,
        10,
        &Tmessage::Read {
            fid: 3,
            offset: 0,
            count: 64,
        },
    ) {
        Rmessage::Read { data } => assert_eq!(data, b"hello 9p2000"),
        other => panic!("unexpected read reply: {other:?}"),
    }
    assert!(matches!(
        rpc(&mut conn, 11, &Tmessage::Remove { fid: 3 }),
        Rmessage::Remove
    ));
    assert!(!root.join("note.txt").exists());

    // Built-in status endpoint
    assert!(matches!(
        rpc(
            &mut conn,
            12,
            &Tmessage::Walk {
                fid: 1,
                newfid: 4,
                wnames: vec!["sys".to_string(), "status".to_string()],
            },
        ),
        Rmessage::Walk { wqids } if wqids.len() == 2
    ));
    assert!(matches!(
        rpc(&mut conn, 13, &Tmessage::Open { fid: 4, mode: OREAD }),
        Rmessage::Open { .. }
    ));
    match rpc(
        &mut conn,
        14,
        &Tmessage::Read {
            fid: 4,
            offset: 0,
            count: 512,
        },
    ) {
        Rmessage::Read { data } => {
            let s = String::from_utf8(data).unwrap();
            assert!(s.contains("server=ThinTest"));
            assert!(s.contains("endpoints=5"));
        }
        other => panic!("unexpected status read: {other:?}"),
    }
    assert!(matches!(
        rpc(&mut conn, 15, &Tmessage::Clunk { fid: 4 }),
        Rmessage::Clunk
    ));

    // Built-in writable echo endpoint
    assert!(matches!(
        rpc(
            &mut conn,
            16,
            &Tmessage::Walk {
                fid: 1,
                newfid: 5,
                wnames: vec!["ctl".to_string(), "echo".to_string()],
            },
        ),
        Rmessage::Walk { wqids } if wqids.len() == 2
    ));
    assert!(matches!(
        rpc(&mut conn, 17, &Tmessage::Open { fid: 5, mode: ORDWR }),
        Rmessage::Open { .. }
    ));
    assert!(matches!(
        rpc(
            &mut conn,
            18,
            &Tmessage::Write {
                fid: 5,
                offset: 0,
                data: b"ping-pong".to_vec(),
            },
        ),
        Rmessage::Write { count: 9 }
    ));
    match rpc(
        &mut conn,
        19,
        &Tmessage::Read {
            fid: 5,
            offset: 0,
            count: 64,
        },
    ) {
        Rmessage::Read { data } => assert_eq!(data, b"ping-pong"),
        other => panic!("unexpected echo read: {other:?}"),
    }
    assert!(matches!(
        rpc(&mut conn, 20, &Tmessage::Clunk { fid: 5 }),
        Rmessage::Clunk
    ));

    // Custom Rust function endpoint
    assert!(matches!(
        rpc(
            &mut conn,
            21,
            &Tmessage::Walk {
                fid: 1,
                newfid: 6,
                wnames: vec!["fn".to_string(), "greet".to_string()],
            },
        ),
        Rmessage::Walk { wqids } if wqids.len() == 2
    ));
    assert!(matches!(
        rpc(&mut conn, 22, &Tmessage::Open { fid: 6, mode: OREAD }),
        Rmessage::Open { .. }
    ));
    match rpc(
        &mut conn,
        23,
        &Tmessage::Read {
            fid: 6,
            offset: 0,
            count: 64,
        },
    ) {
        Rmessage::Read { data } => assert_eq!(data, b"hello from ThinTest\n"),
        other => panic!("unexpected fn read: {other:?}"),
    }
    assert!(matches!(
        rpc(&mut conn, 24, &Tmessage::Clunk { fid: 6 }),
        Rmessage::Clunk
    ));

    // Command endpoint: exec_on_read
    assert!(matches!(
        rpc(
            &mut conn,
            25,
            &Tmessage::Walk {
                fid: 1,
                newfid: 7,
                wnames: vec!["bin".to_string(), "echo_arg".to_string()],
            },
        ),
        Rmessage::Walk { wqids } if wqids.len() == 2
    ));
    assert!(matches!(
        rpc(&mut conn, 26, &Tmessage::Open { fid: 7, mode: OREAD }),
        Rmessage::Open { .. }
    ));
    match rpc(
        &mut conn,
        27,
        &Tmessage::Read {
            fid: 7,
            offset: 0,
            count: 64,
        },
    ) {
        Rmessage::Read { data } => assert_eq!(data, b"hi-from-cmd\n"),
        other => panic!("unexpected cmd read: {other:?}"),
    }
    assert!(matches!(
        rpc(&mut conn, 28, &Tmessage::Clunk { fid: 7 }),
        Rmessage::Clunk
    ));

    // Command endpoint: stdin_stdout
    assert!(matches!(
        rpc(
            &mut conn,
            29,
            &Tmessage::Walk {
                fid: 1,
                newfid: 8,
                wnames: vec!["bin".to_string(), "upper".to_string()],
            },
        ),
        Rmessage::Walk { wqids } if wqids.len() == 2
    ));
    assert!(matches!(
        rpc(&mut conn, 30, &Tmessage::Open { fid: 8, mode: ORDWR }),
        Rmessage::Open { .. }
    ));
    assert!(matches!(
        rpc(
            &mut conn,
            31,
            &Tmessage::Write {
                fid: 8,
                offset: 0,
                data: b"thinserver".to_vec(),
            },
        ),
        Rmessage::Write { count: 10 }
    ));
    match rpc(
        &mut conn,
        32,
        &Tmessage::Read {
            fid: 8,
            offset: 0,
            count: 64,
        },
    ) {
        Rmessage::Read { data } => assert_eq!(data, b"THINSERVER"),
        other => panic!("unexpected upper read: {other:?}"),
    }
    assert!(matches!(
        rpc(&mut conn, 33, &Tmessage::Clunk { fid: 8 }),
        Rmessage::Clunk
    ));

    // Traversal with '..' clamps at root
    match rpc(
        &mut conn,
        34,
        &Tmessage::Walk {
            fid: 1,
            newfid: 9,
            wnames: vec!["..".to_string(), "..".to_string(), "seed.txt".to_string()],
        },
    ) {
        Rmessage::Walk { wqids } => assert_eq!(wqids.len(), 3),
        other => panic!("unexpected traversal walk: {other:?}"),
    }
    assert!(matches!(
        rpc(&mut conn, 35, &Tmessage::Clunk { fid: 9 }),
        Rmessage::Clunk
    ));

    drop(conn);
    srv.stop();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_ninep_read_only_enforcement() {
    let root = make_temp_dir("ro");
    let srv = NinePServer::spawn(
        "127.0.0.1:0",
        root.clone(),
        true,
        HashSet::new(),
        false,
        DEFAULT_MSIZE,
        "ThinRO".to_string(),
        Arc::new(EndpointRegistry::new()),
        None,
    )
    .unwrap();

    let mut conn = TcpStream::connect(srv.local_addr()).unwrap();
    let _ = rpc(
        &mut conn,
        NOTAG,
        &Tmessage::Version {
            msize: 8192,
            version: NINEP_VERSION.to_string(),
        },
    );
    let _ = rpc(
        &mut conn,
        1,
        &Tmessage::Attach {
            fid: 1,
            afid: NOFID,
            uname: "ro".to_string(),
            aname: "".to_string(),
        },
    );

    match rpc(
        &mut conn,
        2,
        &Tmessage::Create {
            fid: 1,
            name: "blocked.txt".to_string(),
            perm: 0o644,
            mode: OWRITE,
        },
    ) {
        Rmessage::Error { ename } => assert!(ename.contains("read-only")),
        other => panic!("expected read-only error, got {other:?}"),
    }

    drop(conn);
    srv.stop();
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_ninep_per_endpoint_acls() {
    let root = make_temp_dir("acl");
    let toml_cfg = r#"
[[ninep.endpoints]]
path = "ctl/ro_echo"
kind = "builtin"
handler = "echo"
read_only = true

[[ninep.endpoints]]
path = "sys/restricted"
kind = "builtin"
handler = "status"
allowed_ips = ["10.0.0.42"]

[[ninep.endpoints]]
path = "bin/unrestricted_cmd"
kind = "command"
command = "echo"
args = ["hi"]
"#;
    let cfg: ServerConfig = toml::from_str(toml_cfg).unwrap();
    let mut reg = EndpointRegistry::new();
    reg.register_from_config(&cfg.ninep.endpoints).unwrap();
    assert!(reg.has_unrestricted_command_endpoints());

    let srv = NinePServer::spawn(
        "127.0.0.1:0",
        root.clone(),
        false,
        HashSet::new(),
        false,
        DEFAULT_MSIZE,
        "ThinACL".to_string(),
        Arc::new(reg),
        None,
    )
    .unwrap();

    let mut conn = TcpStream::connect(srv.local_addr()).unwrap();
    let _ = rpc(
        &mut conn,
        NOTAG,
        &Tmessage::Version {
            msize: 8192,
            version: NINEP_VERSION.to_string(),
        },
    );
    let _ = rpc(
        &mut conn,
        1,
        &Tmessage::Attach {
            fid: 1,
            afid: NOFID,
            uname: "tester".to_string(),
            aname: "".to_string(),
        },
    );

    // read_only = true blocks write-open on writable echo endpoint.
    assert!(matches!(
        rpc(
            &mut conn,
            2,
            &Tmessage::Walk {
                fid: 1,
                newfid: 2,
                wnames: vec!["ctl".to_string(), "ro_echo".to_string()],
            },
        ),
        Rmessage::Walk { wqids } if wqids.len() == 2
    ));
    match rpc(&mut conn, 3, &Tmessage::Open { fid: 2, mode: ORDWR }) {
        Rmessage::Error { ename } => assert!(ename.contains("read-only")),
        other => panic!("expected read-only error, got {other:?}"),
    }
    assert!(matches!(
        rpc(&mut conn, 4, &Tmessage::Open { fid: 2, mode: OREAD }),
        Rmessage::Open { .. }
    ));
    assert!(matches!(
        rpc(&mut conn, 5, &Tmessage::Clunk { fid: 2 }),
        Rmessage::Clunk
    ));

    // allowed_ips blocks 127.0.0.1 when only 10.0.0.42 is allowed.
    assert!(matches!(
        rpc(
            &mut conn,
            6,
            &Tmessage::Walk {
                fid: 1,
                newfid: 3,
                wnames: vec!["sys".to_string(), "restricted".to_string()],
            },
        ),
        Rmessage::Walk { wqids } if wqids.len() == 2
    ));
    match rpc(&mut conn, 7, &Tmessage::Open { fid: 3, mode: OREAD }) {
        Rmessage::Error { ename } => assert!(ename.contains("access denied")),
        other => panic!("expected access denied error, got {other:?}"),
    }

    drop(conn);
    srv.stop();
    let _ = fs::remove_dir_all(&root);
}
