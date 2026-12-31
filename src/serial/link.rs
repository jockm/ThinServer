//! ThinServer protocol-over-serial link manager (SLIP + CRC-16/CCITT, 8N1, auto-reconnect).
//!
//! Each configured `[[serial_links]]` entry is assigned a reserved synthetic IPv4 address
//! (`127.127.0.1..=254`, port `1`). Decoded inbound frames are delivered to `ServerCore`
//! as `InboundDatagram`s with that synthetic source address, and outbound packets aimed
//! at that synthetic IP are framed and written back out the matching serial port.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serialport::{DataBits, FlowControl, Parity, StopBits};

use crate::config::SerialLinkConfig;
use crate::net::udp::InboundDatagram;
use crate::serial::framing::{slip_encode_frame, SlipDecoder};

pub const SERIAL_SYNTHETIC_PORT: u16 = 1;
const RECONNECT_DELAY: Duration = Duration::from_millis(1000);
const READ_TIMEOUT: Duration = Duration::from_millis(20);

struct SerialLinkHandle {
    tx: Sender<Vec<u8>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for SerialLinkHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Manages outbound serial link channels and (when started) background worker threads.
pub struct SerialLinkManager {
    links: HashMap<Ipv4Addr, SerialLinkHandle>,
    inbound_rx: Receiver<InboundDatagram>,
    inbound_tx: Sender<InboundDatagram>,
}

impl Default for SerialLinkManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SerialLinkManager {
    pub fn new() -> Self {
        let (inbound_tx, inbound_rx) = mpsc::channel();
        Self {
            links: HashMap::new(),
            inbound_rx,
            inbound_tx,
        }
    }

    /// Registers a synthetic IP backed by a channel (used for headless routing tests
    /// without opening an OS serial port). Returns the receiver for SLIP-encoded frames.
    pub fn register_mock_link(&mut self, synthetic_ip: Ipv4Addr) -> Receiver<Vec<u8>> {
        let (tx, rx) = mpsc::channel();
        self.links.insert(
            synthetic_ip,
            SerialLinkHandle {
                tx,
                stop: Arc::new(AtomicBool::new(false)),
                handle: None,
            },
        );
        rx
    }

    /// Spawns a background worker thread for a configured `[[serial_links]]` entry.
    pub fn spawn_link(
        &mut self,
        synthetic_ip: Ipv4Addr,
        cfg: &SerialLinkConfig,
    ) {
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let inbound_tx = self.inbound_tx.clone();
        let device = cfg.device.clone();
        let baud_rate = cfg.baud_rate;
        let label = cfg
            .name
            .clone()
            .unwrap_or_else(|| format!("{synthetic_ip}"));

        let handle = thread::Builder::new()
            .name(format!("thinsrv-serlink-{label}"))
            .spawn(move || {
                run_link_loop(synthetic_ip, &device, baud_rate, rx, inbound_tx, stop_flag);
            })
            .ok();

        self.links.insert(
            synthetic_ip,
            SerialLinkHandle { tx, stop, handle },
        );
    }

    /// Returns true if `ip` belongs to a configured serial link.
    pub fn contains_ip(&self, ip: Ipv4Addr) -> bool {
        self.links.contains_key(&ip)
    }

    /// SLIP+CRC-16 encodes `raw` and queues it to the serial link for `ip`.
    /// Returns `true` if `ip` is a serial link (whether or not the queue accepted it).
    pub fn send_raw(&self, ip: Ipv4Addr, raw: &[u8]) -> bool {
        let Some(link) = self.links.get(&ip) else {
            return false;
        };
        let frame = slip_encode_frame(raw);
        let _ = link.tx.send(frame);
        true
    }

    /// Drains all decoded inbound ThinServer packets received from serial links.
    pub fn drain_inbound(&self) -> Vec<InboundDatagram> {
        let mut out = Vec::new();
        while let Ok(dgram) = self.inbound_rx.try_recv() {
            out.push(dgram);
        }
        out
    }
}

fn open_serial_8n1(device: &str, baud_rate: u32) -> serialport::Result<Box<dyn serialport::SerialPort>> {
    serialport::new(device, baud_rate)
        .data_bits(DataBits::Eight)
        .parity(Parity::None)
        .stop_bits(StopBits::One)
        .flow_control(FlowControl::None)
        .timeout(READ_TIMEOUT)
        .open()
}

fn sleep_interruptible(stop: &AtomicBool, dur: Duration) {
    let step = Duration::from_millis(50);
    let mut elapsed = Duration::ZERO;
    while elapsed < dur && !stop.load(Ordering::Relaxed) {
        let wait = step.min(dur - elapsed);
        thread::sleep(wait);
        elapsed += wait;
    }
}

fn run_link_loop(
    synthetic_ip: Ipv4Addr,
    device: &str,
    baud_rate: u32,
    tx_rx: Receiver<Vec<u8>>,
    inbound_tx: Sender<InboundDatagram>,
    stop: Arc<AtomicBool>,
) {
    let src = SocketAddrV4::new(synthetic_ip, SERIAL_SYNTHETIC_PORT);
    let mut read_buf = [0u8; 512];
    let mut decoder;
    let mut logged_err = false;

    while !stop.load(Ordering::Relaxed) {
        while tx_rx.try_recv().is_ok() {}

        let mut port = match open_serial_8n1(device, baud_rate) {
            Ok(p) => {
                if logged_err {
                    eprintln!("thinsrv: serial link {synthetic_ip} reconnected on {device} @ {baud_rate}");
                }
                logged_err = false;
                decoder = SlipDecoder::new();
                p
            }
            Err(e) => {
                if !logged_err {
                    eprintln!("thinsrv: serial link {synthetic_ip} waiting for {device} @ {baud_rate}: {e}");
                    logged_err = true;
                }
                sleep_interruptible(&stop, RECONNECT_DELAY);
                continue;
            }
        };

        let mut disconnected = false;
        while !stop.load(Ordering::Relaxed) {
            while let Ok(frame) = tx_rx.try_recv() {
                if let Err(e) = port.write_all(&frame) {
                    eprintln!("thinsrv: serial link {synthetic_ip} ({device}) write error: {e}");
                    disconnected = true;
                    break;
                }
            }
            if disconnected {
                break;
            }

            match port.read(&mut read_buf) {
                Ok(n) if n > 0 => {
                    for raw in decoder.push_slice(&read_buf[..n]) {
                        let _ = inbound_tx.send(InboundDatagram { src, raw });
                    }
                }
                Ok(_) => {}
                Err(ref e)
                    if e.kind() == io::ErrorKind::TimedOut
                        || e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => {
                    eprintln!("thinsrv: serial link {synthetic_ip} ({device}) read error: {e}");
                    disconnected = true;
                    break;
                }
            }
        }

        if disconnected {
            logged_err = true;
            sleep_interruptible(&stop, RECONNECT_DELAY);
        }
    }
}
