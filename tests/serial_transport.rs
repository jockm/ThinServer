use std::net::{Ipv4Addr, SocketAddrV4};

use thinsrv::config::ServerConfig;
use thinsrv::core::server::ServerCore;
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::net::udp::{InboundDatagram, UdpBridge};
use thinsrv::policy::guard::PolicyGuard;
use thinsrv::proto::codec::Header;
use thinsrv::proto::constants::*;
use thinsrv::serial::framing::{
    crc16_ccitt, slip_encode_frame, SlipDecoder, SLIP_END, SLIP_ESC, SLIP_MAX_FRAME_BYTES,
};
use thinsrv::serial::link::SERIAL_SYNTHETIC_PORT;
use thinsrv::state::session::SessionStore;

#[test]
fn slip_crc16_roundtrip_and_escaping() {
    // Known CRC-16/CCITT-FALSE vector: "123456789" -> 0x29B1
    assert_eq!(crc16_ccitt(b"123456789"), 0x29B1);

    let pkt = vec![0x01, SLIP_END, 0x02, SLIP_ESC, 0xDC, 0xDD, 0x00, 0xFF];
    let frame = slip_encode_frame(&pkt);
    assert_eq!(frame.first().copied(), Some(SLIP_END));
    assert_eq!(frame.last().copied(), Some(SLIP_END));

    // Stream byte-by-byte with leading boot garbage flushed by the opening SLIP_END.
    let mut dec = SlipDecoder::new();
    let mut stream = vec![0xAA, 0xBB, 0xCC, SLIP_END];
    stream.extend_from_slice(&frame);
    let mut got = Vec::new();
    for b in stream {
        if let Some(p) = dec.push_byte(b) {
            got.push(p);
        }
    }
    assert_eq!(got, vec![pkt]);
    assert_eq!(dec.framing_errors, 0);
    assert_eq!(dec.overflow_errors, 0);
}

#[test]
fn slip_decoder_rejects_corrupt_truncated_bad_escape_and_overflow() {
    let pkt = b"thinserver-packet".to_vec();
    let mut bad_crc = slip_encode_frame(&pkt);
    // Flip a byte inside the payload.
    bad_crc[3] ^= 0x01;

    let mut dec = SlipDecoder::new();
    assert!(dec.push_slice(&bad_crc).is_empty());
    assert_eq!(dec.crc_errors, 1);

    // Truncated (1 byte before END)
    assert!(dec.push_slice(&[SLIP_END, 0x42, SLIP_END]).is_empty());
    assert_eq!(dec.framing_errors, 1);

    // Invalid escape sequence followed by a valid frame should resync cleanly.
    let mut resync = vec![SLIP_END, SLIP_ESC, 0x01, 0x02, SLIP_END];
    resync.extend_from_slice(&slip_encode_frame(&pkt));
    let decoded = dec.push_slice(&resync);
    assert_eq!(decoded, vec![pkt.clone()]);
    assert_eq!(dec.framing_errors, 2);

    // Oversized frame is dropped and next valid frame succeeds.
    let mut huge = vec![SLIP_END];
    huge.resize(1 + SLIP_MAX_FRAME_BYTES + 10, 0x41);
    huge.push(SLIP_END);
    huge.extend_from_slice(&slip_encode_frame(&pkt));
    let decoded = dec.push_slice(&huge);
    assert_eq!(decoded, vec![pkt]);
    assert_eq!(dec.overflow_errors, 1);
}

#[test]
fn config_validates_serial_port_conflicts() {
    let ok_toml = r#"
[[serial_consoles]]
name = "FPGA UART"
device = "/dev/ttyUSB0"
baud_rate = 115200

[[serial_links]]
name = "TinyBoard"
device = "/dev/ttyUSB1"
baud_rate = 57600
read_only = true
"#;
    let cfg: ServerConfig = toml::from_str(ok_toml).unwrap();
    assert!(cfg.validate_serial().is_ok());
    let links = cfg.serial_link_ips();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].0, Ipv4Addr::new(127, 127, 0, 1));
    assert!(cfg.to_policy_config().allowed_ips.contains(&links[0].0));
    assert!(cfg.client_map().get(&links[0].0).unwrap().read_only);

    // Conflict between console and link.
    let cross_conflict = r#"
[[serial_consoles]]
name = "Console"
device = "/dev/ttyUSB0"
baud_rate = 115200

[[serial_links]]
device = "/dev/ttyUSB0"
baud_rate = 115200
"#;
    let cfg: ServerConfig = toml::from_str(cross_conflict).unwrap();
    let err = cfg.validate_serial().unwrap_err();
    assert!(err.contains("more than once"));

    // Conflict within consoles.
    let dup_console = r#"
[[serial_consoles]]
name = "A"
device = "/dev/ttyUSB2"
baud_rate = 9600

[[serial_consoles]]
name = "B"
device = "/dev/ttyUSB2"
baud_rate = 115200
"#;
    let cfg: ServerConfig = toml::from_str(dup_console).unwrap();
    assert!(cfg.validate_serial().is_err());

    // Empty device / zero baud.
    let empty_dev: ServerConfig =
        toml::from_str("[[serial_links]]\ndevice = \"\"\nbaud_rate = 115200\n").unwrap();
    assert!(empty_dev.validate_serial().is_err());

    let zero_baud: ServerConfig =
        toml::from_str("[[serial_consoles]]\ndevice = \"/dev/ttyUSB9\"\nbaud_rate = 0\n").unwrap();
    assert!(zero_baud.validate_serial().is_err());
}

#[cfg(unix)]
#[test]
fn config_catches_symlink_alias_conflict() {
    use std::os::unix::fs::symlink;
    let dir = std::env::temp_dir().join(format!("thinsrv_ser_sym_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let real = dir.join("ttyREAL");
    let alias = dir.join("ttyALIAS");
    std::fs::write(&real, b"").unwrap();
    symlink(&real, &alias).unwrap();

    let toml_str = format!(
        "[[serial_consoles]]\ndevice = {:?}\nbaud_rate = 115200\n[[serial_links]]\ndevice = {:?}\nbaud_rate = 115200\n",
        real.to_string_lossy(),
        alias.to_string_lossy(),
    );
    let cfg: ServerConfig = toml::from_str(&toml_str).unwrap();
    let res = cfg.validate_serial();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(res.is_err(), "expected symlink alias to be rejected");
}

#[test]
fn server_core_routes_serial_link_replies_over_slip_channel() {
    let dir = std::env::temp_dir().join(format!("thinsrv_ser_route_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let toml_str = format!(
        r#"
default_root_dir = {:?}
enforce_allowlist = true

[[serial_links]]
name = "MockFPGA"
device = "/dev/ttyMOCK0"
baud_rate = 115200
"#,
        dir.to_string_lossy()
    );
    let cfg: ServerConfig = toml::from_str(&toml_str).unwrap();
    let serial_ip = cfg.serial_link_ips()[0].0;

    let policy = PolicyGuard::new(cfg.to_policy_config());
    let sessions = SessionStore::new();
    let fs = ClientFsManager::from_config(&cfg).unwrap();
    let udp = UdpBridge::bind("127.0.0.1:0").unwrap();
    let mut core = ServerCore::new(policy, sessions, fs, udp, "SerialTest".into(), 9000);
    let rx = core.serial_links.register_mock_link(serial_ip);

    let hello = Header {
        version: THINS_PROTO_VER,
        msg_type: THINS_MSG_SERVER_HELLO,
        flags: 0,
        session_id: 0,
        seq: 1,
        payload_len: 0,
        status: THINS_OK,
    };
    let raw_req = hello.encode(&[]).unwrap();
    core.handle_inbound(&InboundDatagram {
        src: SocketAddrV4::new(serial_ip, SERIAL_SYNTHETIC_PORT),
        raw: raw_req,
    });

    let frame = rx.try_recv().expect("expected SLIP frame reply on serial link");
    let mut dec = SlipDecoder::new();
    let decoded = dec.push_slice(&frame);
    assert_eq!(decoded.len(), 1);
    let (resp_hdr, _) = Header::decode(&decoded[0]).unwrap();
    assert_eq!(resp_hdr.msg_type, THINS_MSG_SERVER_HELLO_RESP);
    assert_eq!(resp_hdr.status, THINS_OK);

    let _ = std::fs::remove_dir_all(&dir);
}
