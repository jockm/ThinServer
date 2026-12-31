//! Direct serial console worker thread (8N1, no flow control, auto-reconnect).

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serialport::{DataBits, FlowControl, Parity, StopBits};

use crate::config::SerialConsoleConfig;

const RECONNECT_DELAY: Duration = Duration::from_millis(1000);
const READ_TIMEOUT: Duration = Duration::from_millis(50);

/// Events delivered from a direct serial console worker to the UI thread.
#[derive(Debug, Clone)]
pub enum SerialConsoleEvent {
    Connected,
    Disconnected(String),
    Rx(Vec<u8>),
}

/// Handle to a running background thread servicing a single direct serial console.
pub struct DirectSerialWorker {
    pub name: String,
    pub device: String,
    pub baud_rate: u32,
    pub connected: bool,
    tx_to_port: Sender<Vec<u8>>,
    evt_rx: Receiver<SerialConsoleEvent>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl DirectSerialWorker {
    pub fn spawn(cfg: &SerialConsoleConfig, on_change: Arc<dyn Fn() + Send + Sync>) -> Self {
        let (tx_to_port, port_tx_rx) = mpsc::channel::<Vec<u8>>();
        let (evt_tx, evt_rx) = mpsc::channel::<SerialConsoleEvent>();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);

        let device = cfg.device.clone();
        let baud_rate = cfg.baud_rate;
        let name = cfg.name.clone();

        let thread_device = device.clone();
        let handle = thread::Builder::new()
            .name(format!("thinsrv-sercon-{name}"))
            .spawn(move || {
                run_console_loop(
                    &thread_device,
                    baud_rate,
                    port_tx_rx,
                    evt_tx,
                    stop_flag,
                    on_change,
                );
            })
            .ok();

        Self {
            name,
            device,
            baud_rate,
            connected: false,
            tx_to_port,
            evt_rx,
            stop,
            handle,
        }
    }

    pub fn send(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            let _ = self.tx_to_port.send(bytes);
        }
    }

    pub fn drain_events(&mut self) -> Vec<SerialConsoleEvent> {
        let mut out = Vec::new();
        while let Ok(evt) = self.evt_rx.try_recv() {
            match &evt {
                SerialConsoleEvent::Connected => self.connected = true,
                SerialConsoleEvent::Disconnected(_) => self.connected = false,
                SerialConsoleEvent::Rx(_) => {}
            }
            out.push(evt);
        }
        out
    }
}

impl Drop for DirectSerialWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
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

fn run_console_loop(
    device: &str,
    baud_rate: u32,
    port_tx_rx: Receiver<Vec<u8>>,
    evt_tx: Sender<SerialConsoleEvent>,
    stop: Arc<AtomicBool>,
    on_change: Arc<dyn Fn() + Send + Sync>,
) {
    let mut read_buf = [0u8; 512];
    let mut last_err: Option<String> = None;

    while !stop.load(Ordering::Relaxed) {
        // Drop stale outbound bytes while disconnected.
        while port_tx_rx.try_recv().is_ok() {}

        let mut port = match open_serial_8n1(device, baud_rate) {
            Ok(p) => {
                last_err = None;
                let _ = evt_tx.send(SerialConsoleEvent::Connected);
                on_change();
                p
            }
            Err(e) => {
                let msg = format!("{e}");
                if last_err.as_deref() != Some(&msg) {
                    last_err = Some(msg.clone());
                    let _ = evt_tx.send(SerialConsoleEvent::Disconnected(msg));
                    on_change();
                }
                sleep_interruptible(&stop, RECONNECT_DELAY);
                continue;
            }
        };

        let mut disconnect_reason: Option<String> = None;
        while !stop.load(Ordering::Relaxed) {
            while let Ok(chunk) = port_tx_rx.try_recv() {
                if let Err(e) = port.write_all(&chunk) {
                    disconnect_reason = Some(format!("write error: {e}"));
                    break;
                }
            }
            if disconnect_reason.is_some() {
                break;
            }

            match port.read(&mut read_buf) {
                Ok(n) if n > 0 => {
                    let _ = evt_tx.send(SerialConsoleEvent::Rx(read_buf[..n].to_vec()));
                    on_change();
                }
                Ok(_) => {}
                Err(ref e)
                    if e.kind() == io::ErrorKind::TimedOut
                        || e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => {
                    disconnect_reason = Some(format!("read error: {e}"));
                    break;
                }
            }
        }

        if let Some(reason) = disconnect_reason {
            last_err = Some(reason.clone());
            let _ = evt_tx.send(SerialConsoleEvent::Disconnected(reason));
            on_change();
            sleep_interruptible(&stop, RECONNECT_DELAY);
        }
    }
}
