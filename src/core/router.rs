use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::fs::sandbox::ClientFsManager;
use crate::git::GitJobManager;
use crate::net::proxy::{NetProxyManager, THINS_NET_MAX_IO_BYTES};
use crate::policy::guard::PolicyGuard;
use crate::proto::codec::{
    decode_adv_element_record, decode_element_record, encode_adv_element_record,
    encode_element_record, encode_server_hello_resp, encode_time_get_resp, AdvElementRecord,
    Cursor, ElementRecord, Header, ServerHelloResp, TimeGetResp, Writer,
};
use crate::proto::constants::*;
use crate::state::session::{SessionStore, THINS_TAB_FLAG_CLEAR_EXISTING, THINS_TAB_FLAG_SELECT_NOW};
use crate::ui::framebuffer::{
    decode_fb_fill, decode_fb_flip, decode_fb_open, decode_fb_palette, decode_fb_rect,
    encode_fb_input, encode_fb_open_resp, FbInputEvent, FbOpenResp, FramebufferState,
};
use crate::ui::types::{TabLayoutMode, UiEvent};

pub fn advertised_capabilities() -> u16 {
    THINS_CAP_FILE_OPS
        | THINS_CAP_TIME
        | THINS_CAP_LONG_NAMES
        | THINS_CAP_META
        | THINS_CAP_HELLO
        | THINS_CAP_NET_PROXY
        | THINS_CAP_CONSOLE
        | THINS_CAP_UI_LAYOUT
        | THINS_CAP_CODE
        | THINS_CAP_DOCK
        | THINS_CAP_ITEMS
        | THINS_CAP_FB
        | THINS_CAP_UI_ADVANCED
}

pub struct OutboundPacket {
    pub dest: SocketAddrV4,
    pub header: Header,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct ConsoleSessionState {
    pub attached: bool,
    pub reset_requested: bool,
    pub inbound_to_ui: Vec<Vec<u8>>,
}

pub struct PacketRouter<'a> {
    pub policy: &'a mut PolicyGuard,
    pub sessions: &'a mut SessionStore,
    pub fs: &'a mut ClientFsManager,
    pub server_name: &'a str,
    pub advertise_port: u16,
    pub consoles: &'a mut HashMap<u16, ConsoleSessionState>,
    pub net_proxy: Option<&'a mut NetProxyManager>,
    pub git: Option<&'a mut GitJobManager>,
    pub framebuffers: Option<&'a mut HashMap<u16, FramebufferState>>,
}

impl<'a> PacketRouter<'a> {
    pub fn new(
        policy: &'a mut PolicyGuard,
        sessions: &'a mut SessionStore,
        fs: &'a mut ClientFsManager,
        consoles: &'a mut HashMap<u16, ConsoleSessionState>,
    ) -> Self {
        Self {
            policy,
            sessions,
            fs,
            server_name: "ThinServer",
            advertise_port: 9000,
            consoles,
            net_proxy: None,
            git: None,
            framebuffers: None,
        }
    }

    pub fn with_server_info(
        policy: &'a mut PolicyGuard,
        sessions: &'a mut SessionStore,
        fs: &'a mut ClientFsManager,
        server_name: &'a str,
        advertise_port: u16,
        consoles: &'a mut HashMap<u16, ConsoleSessionState>,
    ) -> Self {
        Self {
            policy,
            sessions,
            fs,
            server_name,
            advertise_port,
            consoles,
            net_proxy: None,
            git: None,
            framebuffers: None,
        }
    }

    pub fn with_net_proxy(mut self, net_proxy: &'a mut NetProxyManager) -> Self {
        self.net_proxy = Some(net_proxy);
        self
    }

    pub fn with_git(mut self, git: &'a mut GitJobManager) -> Self {
        self.git = Some(git);
        self
    }

    pub fn with_framebuffers(
        mut self,
        framebuffers: &'a mut HashMap<u16, FramebufferState>,
    ) -> Self {
        self.framebuffers = Some(framebuffers);
        self
    }

    fn caps_for_ip(&self, ip: Ipv4Addr) -> u16 {
        let mut caps = advertised_capabilities();
        if self.git.as_ref().is_some_and(|g| g.client_has_git(ip)) {
            caps |= THINS_CAP_GIT;
        }
        caps
    }

    pub fn prune_expired_sessions(&mut self, now_ms: u64) {
        let expired = self.policy.prune_expired(now_ms);
        for &sid in &expired {
            self.fs.close_all_for_session_everywhere(sid);
            self.consoles.remove(&sid);
            if let Some(fbs) = self.framebuffers.as_deref_mut() {
                fbs.remove(&sid);
            }
            if let Some(g) = self.git.as_deref_mut() {
                g.close_all_for_session(sid);
            }
            if let Some(np) = self.net_proxy.as_deref_mut() {
                np.close_all_for_session(sid);
            }
        }
        self.sessions.remove_sessions(&expired);
    }

    pub fn take_console_rx_for_ui(&mut self, session_id: u16) -> (bool, bool, Vec<Vec<u8>>) {
        match self.consoles.get_mut(&session_id) {
            Some(state) => {
                let reset = std::mem::take(&mut state.reset_requested);
                let chunks = std::mem::take(&mut state.inbound_to_ui);
                (state.attached, reset, chunks)
            }
            None => (false, false, Vec::new()),
        }
    }

    pub fn encode_console_rx(
        session_id: u16,
        seq: u16,
        data: &[u8],
    ) -> Result<(Header, Vec<u8>), u16> {
        if data.is_empty() || data.len() + 4 > THINS_MAX_PAYLOAD_BYTES {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }
        let mut w = Writer::new(4 + data.len() + 2);
        w.write_u16(data.len() as u16);
        w.write_u16(0);
        w.write_padded_bytes(data);
        let payload = w.into_bytes();

        let hdr = Header {
            version: THINS_PROTO_VER,
            msg_type: THINS_MSG_CONSOLE_RX,
            flags: THINS_FLAG_ACK_REQ,
            session_id,
            seq,
            payload_len: payload.len() as u16,
            status: THINS_OK,
        };
        Ok((hdr, payload))
    }

    fn make_reply_header(req: &Header, msg_type: u8, status: u16, flags_extra: u16) -> Header {
        Header {
            version: THINS_PROTO_VER,
            msg_type,
            flags: THINS_FLAG_IS_REPLY | flags_extra,
            session_id: req.session_id,
            seq: req.seq,
            payload_len: 0,
            status,
        }
    }

    fn make_error_reply(src: SocketAddrV4, req: &Header, err_code: u16) -> OutboundPacket {
        OutboundPacket {
            dest: src,
            header: Self::make_reply_header(req, THINS_MSG_ERROR, err_code, 0),
            payload: Vec::new(),
        }
    }

    fn make_ack(src: SocketAddrV4, req: &Header) -> OutboundPacket {
        OutboundPacket {
            dest: src,
            header: Self::make_reply_header(req, THINS_MSG_ACK, THINS_OK, 0),
            payload: Vec::new(),
        }
    }

    pub fn handle_datagram(
        &mut self,
        src: SocketAddrV4,
        raw: &[u8],
        now_ms: u64,
    ) -> Vec<OutboundPacket> {
        let mut out = Vec::new();

        if let Err(err) = self.policy.check_ip(*src.ip()) {
            if let Ok((hdr, _)) = Header::decode(raw) {
                if hdr.msg_type == THINS_MSG_SERVER_HELLO {
                    return out;
                }
            }
            let dummy = Header {
                version: THINS_PROTO_VER,
                msg_type: THINS_MSG_ERROR,
                flags: THINS_FLAG_IS_REPLY,
                session_id: 0,
                seq: 0,
                payload_len: 0,
                status: err,
            };
            out.push(OutboundPacket {
                dest: src,
                header: dummy,
                payload: Vec::new(),
            });
            return out;
        }

        let (hdr, payload) = match Header::decode(raw) {
            Ok(pair) => pair,
            Err(err) => {
                let dummy = Header {
                    version: THINS_PROTO_VER,
                    msg_type: THINS_MSG_ERROR,
                    flags: THINS_FLAG_IS_REPLY,
                    session_id: 0,
                    seq: 0,
                    payload_len: 0,
                    status: err,
                };
                out.push(OutboundPacket {
                    dest: src,
                    header: dummy,
                    payload: Vec::new(),
                });
                return out;
            }
        };

        if hdr.msg_type == THINS_MSG_ACK {
            return out;
        }

        let ack_req = (hdr.flags & THINS_FLAG_ACK_REQ) != 0 && hdr.msg_type != THINS_MSG_SESSION_OPEN;

        match self.dispatch(src, &hdr, payload, now_ms) {
            Ok(Some(reply)) => {
                if ack_req && reply.header.msg_type != THINS_MSG_ACK {
                    out.push(Self::make_ack(src, &hdr));
                }
                out.push(reply);
            }
            Ok(None) => {
                if ack_req {
                    out.push(Self::make_ack(src, &hdr));
                }
            }
            Err(err_code) => out.push(Self::make_error_reply(src, &hdr, err_code)),
        }

        out
    }

    fn dispatch(
        &mut self,
        src: SocketAddrV4,
        hdr: &Header,
        payload: &[u8],
        now_ms: u64,
    ) -> Result<Option<OutboundPacket>, u16> {
        let ip = *src.ip();
        let port = src.port();

        match hdr.msg_type {
            THINS_MSG_SERVER_HELLO => {
                let resp_payload = encode_server_hello_resp(&ServerHelloResp {
                    proto_ver: THINS_PROTO_VER as u16,
                    capabilities: self.caps_for_ip(ip),
                    port: self.advertise_port,
                    server_name: self.server_name.to_string(),
                })?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_SERVER_HELLO_RESP, THINS_OK, 0),
                    payload: resp_payload,
                }))
            }

            THINS_MSG_TIME_GET => {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default();
                let secs_utc_u64 = now.as_secs();
                let secs_utc = secs_utc_u64.min(u32::MAX as u64) as u32;
                let millis = now.subsec_millis() as u16;
                let (tz_west, tz_minutes, dst) = host_timezone(secs_utc_u64);
                let resp_payload = encode_time_get_resp(&TimeGetResp {
                    secs_utc,
                    millis,
                    tz_west,
                    tz_minutes,
                    dst,
                });
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_TIME_GET_RESP, THINS_OK, 0),
                    payload: resp_payload,
                }))
            }

            THINS_MSG_SESSION_OPEN => {
                let mut c = Cursor::new(payload);
                let session_flags = c.read_u16()?;
                let width_hint = c.read_u16()?;
                let height_hint = c.read_u16()?;
                let title_len = c.read_u16()? as usize;
                if title_len > THINS_MAX_TITLE_BYTES {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let raw_title = c.read_padded_bytes(title_len)?;
                let mut title =
                    String::from_utf8(raw_title.to_vec()).map_err(|_| THINS_ERR_BAD_PACKET)?;
                if title.is_empty() {
                    title = format!("Session {}", hdr.session_id);
                }

                self.sessions.open_session(
                    self.policy,
                    ip,
                    port,
                    hdr.session_id,
                    session_flags,
                    width_hint,
                    height_hint,
                    title,
                    now_ms,
                )?;
                self.fs.close_all_for_session_everywhere(hdr.session_id);
                self.consoles.remove(&hdr.session_id);
                if let Some(fbs) = self.framebuffers.as_deref_mut() {
                    fbs.remove(&hdr.session_id);
                }
                if let Some(np) = self.net_proxy.as_deref_mut() {
                    np.close_all_for_session(hdr.session_id);
                }

                let mut w = Writer::new(8);
                w.write_u16(self.policy.config.max_tabs_per_session as u16);
                w.write_u16(self.policy.config.max_elems_per_tab as u16);
                w.write_u16(1u16);
                w.write_u16(self.caps_for_ip(ip));

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_SESSION_OPEN_RESP, THINS_OK, 0),
                    payload: w.into_bytes(),
                }))
            }

            THINS_MSG_SESSION_CLOSE => {
                self.sessions
                    .close_session(self.policy, ip, port, hdr.session_id, now_ms)?;
                self.fs.close_all_for_session(ip, hdr.session_id);
                self.consoles.remove(&hdr.session_id);
                if let Some(fbs) = self.framebuffers.as_deref_mut() {
                    fbs.remove(&hdr.session_id);
                }
                if let Some(np) = self.net_proxy.as_deref_mut() {
                    np.close_all_for_session(hdr.session_id);
                }
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_SESSION_PING => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_SESSION_PONG, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_TAB_SET => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let tab_id = c.read_u16()?;
                let tab_flags = c.read_u16()?;
                let layout_mode = TabLayoutMode::from_u16(c.read_u16()?);
                let layout_arg0 = c.read_u16()?;
                let title_len = c.read_u16()? as usize;
                if title_len > THINS_MAX_TITLE_BYTES {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let raw_title = c.read_padded_bytes(title_len)?;
                let title =
                    String::from_utf8(raw_title.to_vec()).map_err(|_| THINS_ERR_BAD_PACKET)?;

                sess.upsert_tab(
                    self.policy,
                    tab_id,
                    title,
                    tab_flags,
                    layout_mode,
                    layout_arg0,
                )?;
                if (tab_flags & THINS_TAB_FLAG_SELECT_NOW) != 0 {
                    sess.select_tab(tab_id)?;
                }
                if (tab_flags & THINS_TAB_FLAG_CLEAR_EXISTING) != 0 {
                    sess.clear_display_list(tab_id)?;
                }
                Ok(None)
            }

            THINS_MSG_TAB_SELECT => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let tab_id = c.read_u16()?;
                sess.select_tab(tab_id)?;
                Ok(None)
            }

            THINS_MSG_TAB_CLOSE => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let tab_id = c.read_u16()?;
                sess.close_tab(tab_id)?;
                Ok(None)
            }

            THINS_MSG_DISPLAY_SET => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let tab_id = c.read_u16()?;
                let layout_mode = TabLayoutMode::from_u16(c.read_u16()?);
                let layout_arg0 = c.read_u16()?;
                let elem_count = c.read_u16()? as usize;
                if elem_count > THINS_MAX_ELEMS_PER_MSG {
                    return Err(THINS_ERR_QUOTA_EXCEEDED);
                }
                let has_more = (hdr.flags & THINS_FLAG_MORE) != 0;
                if sess.ui_advanced && (has_more || sess.staged_display.is_some()) {
                    let mut parsed = Vec::with_capacity(elem_count);
                    for _ in 0..elem_count {
                        let rec = decode_element_record(&mut c)?;
                        let kind_res = crate::ui::types::UiElement::from_record(rec)
                            .map_err(|e| if e == THINS_ERR_BAD_PACKET { THINS_ERR_UNKNOWN_TYPE } else { e });
                        let elem = match kind_res {
                            Ok(e) => e,
                            Err(e) => {
                                sess.staged_display = None;
                                return Err(e);
                            }
                        };
                        parsed.push((elem.elem_id, elem));
                    }
                    sess.stage_and_maybe_commit_display(
                        tab_id,
                        layout_mode,
                        layout_arg0,
                        parsed,
                        payload.len(),
                        has_more,
                    )?;
                } else {
                    let mut records = Vec::with_capacity(elem_count);
                    for _ in 0..elem_count {
                        records.push(decode_element_record(&mut c)?);
                    }
                    sess.set_display_list(self.policy, tab_id, layout_mode, layout_arg0, records)?;
                }
                Ok(None)
            }

            THINS_MSG_ADV_DISPLAY_SET => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                if !sess.ui_advanced {
                    return Err(THINS_ERR_UNSUPPORTED_MSG);
                }
                let mut c = Cursor::new(payload);
                let tab_id = c.read_u16()?;
                let layout_mode = TabLayoutMode::from_u16(c.read_u16()?);
                let layout_arg0 = c.read_u16()?;
                let elem_count = c.read_u16()? as usize;
                let has_more = (hdr.flags & THINS_FLAG_MORE) != 0;
                let mut parsed = Vec::with_capacity(elem_count);
                for _ in 0..elem_count {
                    let rec = match decode_adv_element_record(&mut c) {
                        Ok(r) => r,
                        Err(e) => {
                            sess.staged_display = None;
                            return Err(e);
                        }
                    };
                    let elem = match crate::ui::types::UiElement::from_adv_record(rec) {
                        Ok(e) => e,
                        Err(e) => {
                            sess.staged_display = None;
                            return Err(e);
                        }
                    };
                    parsed.push((elem.elem_id, elem));
                }
                sess.stage_and_maybe_commit_display(
                    tab_id,
                    layout_mode,
                    layout_arg0,
                    parsed,
                    payload.len(),
                    has_more,
                )?;
                Ok(None)
            }

            THINS_MSG_ADV_ELEM_UPSERT => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                if !sess.ui_advanced {
                    return Err(THINS_ERR_UNSUPPORTED_MSG);
                }
                let mut c = Cursor::new(payload);
                let tab_id = c.read_u16()?;
                let rec = decode_adv_element_record(&mut c)?;
                sess.upsert_adv_element(tab_id, rec)?;
                Ok(None)
            }

            THINS_MSG_ADV_ELEM_UPDATE => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                if !sess.ui_advanced {
                    return Err(THINS_ERR_UNSUPPORTED_MSG);
                }
                let mut c = Cursor::new(payload);
                let tab_id = c.read_u16()?;
                let elem_id = c.read_u16()?;
                let update_mask = c.read_u16()?;
                let val = c.read_u32_words()?;
                let min_v = c.read_u32_words()?;
                let max_v = c.read_u32_words()?;
                let step = c.read_u32_words()?;
                let aux0 = c.read_u16()?;
                let aux1 = c.read_u16()?;
                let elem_flags = c.read_u16()?;
                let text_offset = c.read_u16()?;
                let text_total = c.read_u16()?;
                let text_len = c.read_u16()? as usize;
                if text_len > THINS_ADV_MAX_TEXT_BYTES {
                    return Err(THINS_ERR_QUOTA_EXCEEDED);
                }
                let text_bytes = if text_len > 0 {
                    c.read_padded_bytes(text_len)?
                } else {
                    &[]
                };
                let has_more = (hdr.flags & THINS_FLAG_MORE) != 0;
                sess.update_adv_element(
                    tab_id,
                    elem_id,
                    update_mask,
                    val,
                    min_v,
                    max_v,
                    step,
                    aux0,
                    aux1,
                    elem_flags,
                    text_offset,
                    text_total,
                    text_bytes,
                    has_more,
                )?;
                Ok(None)
            }

            THINS_MSG_DISPLAY_CLEAR => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let tab_id = c.read_u16()?;
                sess.clear_display_list(tab_id)?;
                Ok(None)
            }

            THINS_MSG_ELEM_UPSERT => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let tab_id = c.read_u16()?;
                let rec = decode_element_record(&mut c)?;
                sess.upsert_element(self.policy, tab_id, rec)?;
                Ok(None)
            }

            THINS_MSG_ELEM_UPDATE => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let tab_id = c.read_u16()?;
                let elem_id = c.read_u16()?;
                let update_mask = c.read_u16()?;
                let val = c.read_u32_words()?;
                let aux0 = c.read_u16()?;
                let aux1 = c.read_u16()?;
                let elem_flags = c.read_u16()?;
                let text_len = c.read_u16()? as usize;
                if text_len > THINS_MAX_TEXT_BYTES {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let text = if text_len > 0 {
                    let raw_t = c.read_padded_bytes(text_len)?;
                    Some(String::from_utf8(raw_t.to_vec()).map_err(|_| THINS_ERR_BAD_PACKET)?)
                } else {
                    None
                };

                sess.update_element(
                    tab_id,
                    elem_id,
                    update_mask,
                    val,
                    aux0,
                    aux1,
                    elem_flags,
                    text,
                )?;
                Ok(None)
            }

            THINS_MSG_ELEM_DELETE => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let tab_id = c.read_u16()?;
                let count = c.read_u16()? as usize;
                if count > THINS_MAX_ELEMS_PER_MSG {
                    return Err(THINS_ERR_QUOTA_EXCEEDED);
                }
                let mut ids = Vec::with_capacity(count);
                for _ in 0..count {
                    ids.push(c.read_u16()?);
                }
                sess.delete_elements(tab_id, &ids)?;
                Ok(None)
            }

            THINS_MSG_FILE_OPEN => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let open_flags = c.read_u16()?;
                let path_len = c.read_u16()? as usize;
                if path_len > THINS_MAX_PATH_BYTES {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let raw_path = c.read_padded_bytes(path_len)?;
                let path_str =
                    String::from_utf8(raw_path.to_vec()).map_err(|_| THINS_ERR_BAD_PACKET)?;

                let valid_mask =
                    THINS_OPEN_READ | THINS_OPEN_WRITE | THINS_OPEN_CREATE | THINS_OPEN_TRUNC;
                if (open_flags & !valid_mask) != 0 {
                    return Err(THINS_ERR_BAD_PACKET);
                }

                let (handle, size) = self.fs.for_ip_mut(ip).open(
                    hdr.session_id,
                    &path_str,
                    open_flags,
                    self.policy.config.max_open_files_per_session,
                )?;

                let mut w = Writer::new(8);
                w.write_u16(handle);
                w.write_u16(0);
                w.write_u32_words(size);

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_FILE_OPEN_RESP, THINS_OK, 0),
                    payload: w.into_bytes(),
                }))
            }

            THINS_MSG_FILE_CLOSE => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let handle = c.read_u16()?;
                self.fs.for_ip_mut(ip).close(hdr.session_id, handle)?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_FILE_STAT => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let path_len = c.read_u16()? as usize;
                if path_len > THINS_MAX_PATH_BYTES {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let raw_path = c.read_padded_bytes(path_len)?;
                let path_str =
                    String::from_utf8(raw_path.to_vec()).map_err(|_| THINS_ERR_BAD_PACKET)?;
                let info = self.fs.for_ip_mut(ip).stat(&path_str)?;

                let mut w = Writer::new(12);
                w.write_u16(info.entry_type);
                w.write_u16(info.attr_flags);
                w.write_u32_words(info.size);
                w.write_u32_words(info.mtime_secs);

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_FILE_STAT_RESP, THINS_OK, 0),
                    payload: w.into_bytes(),
                }))
            }

            THINS_MSG_FILE_READ => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let handle = c.read_u16()?;
                let req_len = c.read_u16()?;
                let offset = c.read_u32_words()?;

                let (data, eof) = self
                    .fs
                    .for_ip_mut(ip)
                    .read(hdr.session_id, handle, offset, req_len)?;
                let mut w = Writer::new(8 + data.len() + 2);
                w.write_u16(handle);
                w.write_u16(data.len() as u16);
                w.write_u32_words(offset);
                w.write_padded_bytes(&data);

                let flags_extra = if eof { THINS_FLAG_EOF } else { 0 };
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(
                        hdr,
                        THINS_MSG_FILE_READ_RESP,
                        THINS_OK,
                        flags_extra,
                    ),
                    payload: w.into_bytes(),
                }))
            }

            THINS_MSG_FILE_WRITE => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let handle = c.read_u16()?;
                let data_len = c.read_u16()? as usize;
                let offset = c.read_u32_words()?;
                let data = c.read_padded_bytes(data_len)?;

                let written = self
                    .fs
                    .for_ip_mut(ip)
                    .write(hdr.session_id, handle, offset, data)?;
                let mut w = Writer::new(8);
                w.write_u16(handle);
                w.write_u16(written);
                w.write_u32_words(offset);

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_FILE_WRITE_RESP, THINS_OK, 0),
                    payload: w.into_bytes(),
                }))
            }

            THINS_MSG_FILE_LIST => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let start_idx = c.read_u16()?;
                let max_entries = c.read_u16()?;
                let list_flags = c.read_u16()?;
                let path_len = c.read_u16()? as usize;
                if path_len > THINS_MAX_PATH_BYTES {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let allowed = THINS_LIST_FLAG_DIRS_ONLY
                    | THINS_LIST_FLAG_FILES_ONLY
                    | THINS_LIST_FLAG_LONG_NAMES;
                if (list_flags & !allowed) != 0 {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let raw_path = c.read_padded_bytes(path_len)?;
                let path_str =
                    String::from_utf8(raw_path.to_vec()).map_err(|_| THINS_ERR_BAD_PACKET)?;

                let page = self.fs.for_ip_mut(ip).list_paginated(
                    &path_str,
                    start_idx,
                    max_entries,
                    list_flags,
                )?;

                let mut w = Writer::new(6 + page.encoded_entries.len());
                w.write_u16(page.next_idx);
                w.write_u16(page.entry_count);
                w.write_u16(page.list_status);
                w.buf.extend_from_slice(&page.encoded_entries);

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_FILE_LIST_RESP, THINS_OK, 0),
                    payload: w.into_bytes(),
                }))
            }

            THINS_MSG_FILE_DELETE => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let delete_flags = c.read_u16()?;
                let path_len = c.read_u16()? as usize;
                if (delete_flags & !THINS_DELETE_DIR) != 0 {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let path_str = c.read_padded_string(path_len, THINS_MAX_PATH_BYTES)?;

                self.fs
                    .for_ip_mut(ip)
                    .delete(&path_str, (delete_flags & THINS_DELETE_DIR) != 0)?;

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_FILE_RENAME => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let rename_flags = c.read_u16()?;
                let from_len = c.read_u16()? as usize;
                let to_len = c.read_u16()? as usize;
                let _reserved = c.read_u16()?;
                if (rename_flags & !THINS_RENAME_REPLACE) != 0 {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let from_str = c.read_padded_string(from_len, THINS_MAX_PATH_BYTES)?;
                let to_str = c.read_padded_string(to_len, THINS_MAX_PATH_BYTES)?;

                self.fs.for_ip_mut(ip).rename(
                    &from_str,
                    &to_str,
                    (rename_flags & THINS_RENAME_REPLACE) != 0,
                )?;

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_DIR_CREATE => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let dir_flags = c.read_u16()?;
                let path_len = c.read_u16()? as usize;
                if (dir_flags & !THINS_DIR_PARENTS) != 0 {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let path_str = c.read_padded_string(path_len, THINS_MAX_PATH_BYTES)?;

                self.fs
                    .for_ip_mut(ip)
                    .create_dir(&path_str, (dir_flags & THINS_DIR_PARENTS) != 0)?;

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_FILE_SETMETA => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let meta_mask = c.read_u16()?;
                let attr_flags = c.read_u16()?;
                let mtime_secs = c.read_u32_words()?;
                let path_len = c.read_u16()? as usize;
                let path_str = c.read_padded_string(path_len, THINS_MAX_PATH_BYTES)?;

                self.fs
                    .for_ip_mut(ip)
                    .set_meta(&path_str, meta_mask, attr_flags, mtime_secs)?;

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_FB_OPEN => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = decode_fb_open(payload)?;
                let fbs = self
                    .framebuffers
                    .as_deref_mut()
                    .ok_or(THINS_ERR_UNSUPPORTED_MSG)?;
                let next_seq = fbs
                    .get(&hdr.session_id)
                    .map(|f| f.open_seq.wrapping_add(1))
                    .unwrap_or(1);
                let fb = FramebufferState::new(&msg, next_seq);
                let resp = FbOpenResp {
                    width: fb.width,
                    height: fb.height,
                    format: fb.format.to_u16(),
                    max_chunk_bytes: THINS_FB_MAX_DATA_BYTES as u16,
                    fb_id: 1,
                    flags: 0,
                };
                fbs.insert(hdr.session_id, fb);
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_FB_OPEN_RESP, THINS_OK, 0),
                    payload: encode_fb_open_resp(&resp),
                }))
            }

            THINS_MSG_FB_CLOSE => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                if let Some(fbs) = self.framebuffers.as_deref_mut() {
                    fbs.remove(&hdr.session_id);
                }
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_FB_RECT => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = decode_fb_rect(payload)?;
                let more = (hdr.flags & THINS_FLAG_MORE) != 0;
                let fbs = self
                    .framebuffers
                    .as_deref_mut()
                    .ok_or(THINS_ERR_UNSUPPORTED_MSG)?;
                let fb = fbs.get_mut(&hdr.session_id).ok_or(THINS_ERR_BAD_HANDLE)?;
                fb.apply_rect(&msg, more)?;
                Ok(None)
            }

            THINS_MSG_FB_FILL => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = decode_fb_fill(payload)?;
                let fbs = self
                    .framebuffers
                    .as_deref_mut()
                    .ok_or(THINS_ERR_UNSUPPORTED_MSG)?;
                let fb = fbs.get_mut(&hdr.session_id).ok_or(THINS_ERR_BAD_HANDLE)?;
                fb.apply_fill(&msg)?;
                Ok(None)
            }

            THINS_MSG_FB_PALETTE => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = decode_fb_palette(payload)?;
                let fbs = self
                    .framebuffers
                    .as_deref_mut()
                    .ok_or(THINS_ERR_UNSUPPORTED_MSG)?;
                let fb = fbs.get_mut(&hdr.session_id).ok_or(THINS_ERR_BAD_HANDLE)?;
                fb.apply_palette(&msg);
                Ok(None)
            }

            THINS_MSG_FB_FLIP => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let frame_no = decode_fb_flip(payload)?;
                let fbs = self
                    .framebuffers
                    .as_deref_mut()
                    .ok_or(THINS_ERR_UNSUPPORTED_MSG)?;
                let fb = fbs.get_mut(&hdr.session_id).ok_or(THINS_ERR_BAD_HANDLE)?;
                fb.flip(frame_no);
                Ok(None)
            }

            THINS_MSG_CONSOLE_ATTACH => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let reset_requested = if payload.len() >= 2 {
                    let mut c = Cursor::new(payload);
                    (c.read_u16()? & 1) != 0
                } else {
                    false
                };

                let entry = self.consoles.entry(hdr.session_id).or_default();
                entry.attached = true;
                entry.reset_requested = reset_requested;

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_CONSOLE_DETACH => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                if let Some(entry) = self.consoles.get_mut(&hdr.session_id) {
                    entry.attached = false;
                }
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_CONSOLE_TX => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let is_attached = self
                    .consoles
                    .get(&hdr.session_id)
                    .map(|c| c.attached)
                    .unwrap_or(false);
                if !is_attached {
                    return Err(THINS_ERR_BAD_HANDLE);
                }

                if payload.len() < 4 {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let mut c = Cursor::new(payload);
                let data_len = c.read_u16()? as usize;
                let _reserved = c.read_u16()?;
                if data_len == 0 || data_len > THINS_MAX_PAYLOAD_BYTES {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let data = c.read_padded_bytes(data_len)?;

                let entry = self.consoles.entry(hdr.session_id).or_default();
                entry.inbound_to_ui.push(data.to_vec());

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_CODE_LOAD => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = crate::ui::code_editor::decode_code_load(payload)?;
                let max_elem = sess.code_buffers.max_bytes_per_elem;
                let max_sess = sess.code_buffers.max_bytes_per_session;
                let other_bytes = sess
                    .code_buffers
                    .total_bytes()
                    .saturating_sub(
                        sess.code_buffers
                            .get(msg.tab_id, msg.elem_id)
                            .map(|b| b.allocated_bytes())
                            .unwrap_or(0),
                    );
                if other_bytes.saturating_add(msg.total as usize) > max_sess {
                    return Err(THINS_ERR_QUOTA_EXCEEDED);
                }
                let buf = sess.code_buffers.get_or_create(msg.tab_id, msg.elem_id);
                buf.apply_load_chunk(&msg, max_elem)?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_CODE_EDIT => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = crate::ui::code_editor::decode_code_edit(payload, hdr.flags)?;
                let max_elem = sess.code_buffers.max_bytes_per_elem;
                let buf = sess
                    .code_buffers
                    .get_mut(msg.tab_id, msg.elem_id)
                    .ok_or(THINS_ERR_BAD_ID)?;
                buf.apply_client_edit(&msg, now_ms, max_elem)?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_CODE_ACK => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = crate::ui::code_editor::decode_code_ack(payload)?;
                if let Some(buf) = sess.code_buffers.get_mut(msg.tab_id, msg.elem_id) {
                    buf.ack_edit(msg.generation, msg.edit_no);
                }
                Ok(None)
            }

            THINS_MSG_CODE_CHECK => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = crate::ui::code_editor::decode_code_check(payload)?;
                let buf = sess
                    .code_buffers
                    .get(msg.tab_id, msg.elem_id)
                    .ok_or(THINS_ERR_BAD_ID)?;
                let resp = buf.check_resp();
                let resp_payload = crate::ui::code_editor::encode_code_check_resp(&resp);
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_CODE_CHECK_RESP, THINS_OK, 0),
                    payload: resp_payload,
                }))
            }

            THINS_MSG_CODE_STYLE => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = crate::ui::code_editor::decode_code_style(payload)?;
                let buf = sess
                    .code_buffers
                    .get_mut(msg.tab_id, msg.elem_id)
                    .ok_or(THINS_ERR_BAD_ID)?;
                buf.apply_style(&msg)?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_CODE_MARK => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = crate::ui::code_editor::decode_code_mark(payload)?;
                let buf = sess
                    .code_buffers
                    .get_mut(msg.tab_id, msg.elem_id)
                    .ok_or(THINS_ERR_BAD_ID)?;
                buf.apply_mark(&msg)?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_CODE_VIEW => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = crate::ui::code_editor::decode_code_view(payload)?;
                let buf = sess
                    .code_buffers
                    .get_mut(msg.tab_id, msg.elem_id)
                    .ok_or(THINS_ERR_BAD_ID)?;
                buf.apply_view(&msg)?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_LAYOUT_SET => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let layout = crate::ui::dock::DockLayout::decode(payload)?;
                sess.set_dock_layout(layout);
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_MENU_SET => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = crate::ui::items::decode_menu_set(payload)?;
                sess.menus.set(msg);
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_LIST_ROWS => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = crate::ui::items::decode_list_rows(payload)?;
                let tree = sess.lists.get_or_create(msg.tab_id, msg.elem_id);
                tree.apply_rows(&msg)?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_LIST_REMOVE => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let msg = crate::ui::items::decode_list_remove(payload)?;
                if let Some(tree) = sess.lists.get_mut(msg.tab_id, msg.elem_id) {
                    tree.remove_subtrees(&msg.row_ids);
                }
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_KEYS_SET => {
                let sess = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let raw = crate::ui::items::decode_keys_set(payload)?;
                sess.shortcuts = raw
                    .into_iter()
                    .filter(|sc| !crate::ui::items::is_reserved_shortcut(sc))
                    .collect();
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_GIT_OPEN => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let op = c.read_u16()?;
                let flags = c.read_u16()?;
                let proj_len = c.read_u16()? as usize;
                let project = c.read_padded_string(proj_len, THINS_MAX_PATH_BYTES)?;
                let git = self.git.as_deref_mut().ok_or(THINS_ERR_ACCESS_DENIED)?;
                let job_id = git.open(ip, hdr.session_id, &project, op, flags)?;
                let mut w = Writer::new(4);
                w.write_u16(job_id);
                w.write_u16(0);
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_GIT_OPEN_RESP, THINS_OK, 0),
                    payload: w.into_bytes(),
                }))
            }

            THINS_MSG_GIT_WRITE => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let job_id = c.read_u16()?;
                let len = c.read_u16()? as usize;
                let offset = c.read_u32_words()?;
                let data = c.read_padded_bytes(len)?;
                let git = self.git.as_deref_mut().ok_or(THINS_ERR_ACCESS_DENIED)?;
                git.write_at(hdr.session_id, job_id, offset, data)?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_GIT_RUN => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let job_id = c.read_u16()?;
                let git = self.git.as_deref_mut().ok_or(THINS_ERR_ACCESS_DENIED)?;
                git.run(hdr.session_id, job_id)?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_GIT_READ => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let job_id = c.read_u16()?;
                let max_bytes = c.read_u16()?;
                let offset = c.read_u32_words()?;
                let git = self.git.as_deref().ok_or(THINS_ERR_ACCESS_DENIED)?;
                let res = git.read(hdr.session_id, job_id, offset, max_bytes)?;
                let mut w = Writer::new(12 + res.data.len() + 2);
                w.write_u16(job_id);
                w.write_u16(res.state);
                w.write_u32_words(res.exit_code as u32);
                w.write_u32_words(offset);
                w.write_u16(res.data.len() as u16);
                w.write_u16(0);
                w.write_padded_bytes(&res.data);
                let mut reply_hdr =
                    Self::make_reply_header(hdr, THINS_MSG_GIT_READ_RESP, THINS_OK, 0);
                if res.eof {
                    reply_hdr.flags |= THINS_FLAG_EOF;
                }
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: reply_hdr,
                    payload: w.into_bytes(),
                }))
            }

            THINS_MSG_GIT_CLOSE => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let job_id = c.read_u16()?;
                let git = self.git.as_deref_mut().ok_or(THINS_ERR_ACCESS_DENIED)?;
                git.close(hdr.session_id, job_id)?;
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_NET_OPEN => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let proto = c.read_u16()?;
                let remote_port = c.read_u16()?;
                let net_flags = c.read_u16()?;
                let host_len = c.read_u16()? as usize;
                let host = c.read_padded_string(host_len, THINS_MAX_HOST_BYTES)?;

                let max_sockets = self.policy.config.max_open_sockets_per_session;
                let net_proxy = self
                    .net_proxy
                    .as_deref_mut()
                    .ok_or(THINS_ERR_UNSUPPORTED_MSG)?;
                let handle = net_proxy.open(
                    hdr.session_id,
                    proto,
                    &host,
                    remote_port,
                    net_flags,
                    max_sockets,
                )?;

                let mut w = Writer::new(4);
                w.write_u16(handle);
                w.write_u16(0);

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_NET_OPEN_RESP, THINS_OK, 0),
                    payload: w.into_bytes(),
                }))
            }

            THINS_MSG_NET_CLOSE => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let handle = c.read_u16()?;

                let net_proxy = self
                    .net_proxy
                    .as_deref_mut()
                    .ok_or(THINS_ERR_UNSUPPORTED_MSG)?;
                net_proxy.close(hdr.session_id, handle)?;

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_ACK, THINS_OK, 0),
                    payload: Vec::new(),
                }))
            }

            THINS_MSG_NET_READ => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let handle = c.read_u16()?;
                let max_bytes = c.read_u16()?;

                let net_proxy = self
                    .net_proxy
                    .as_deref_mut()
                    .ok_or(THINS_ERR_UNSUPPORTED_MSG)?;
                let (data, eof) = net_proxy.read(hdr.session_id, handle, max_bytes)?;

                let mut w = Writer::new(4 + data.len() + 2);
                w.write_u16(handle);
                w.write_u16(data.len() as u16);
                w.write_padded_bytes(&data);

                let flags_extra = if eof { THINS_FLAG_EOF } else { 0 };
                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(
                        hdr,
                        THINS_MSG_NET_READ_RESP,
                        THINS_OK,
                        flags_extra,
                    ),
                    payload: w.into_bytes(),
                }))
            }

            THINS_MSG_NET_WRITE => {
                let _ = self
                    .sessions
                    .get_active_mut(self.policy, ip, port, hdr.session_id, now_ms)?;
                let mut c = Cursor::new(payload);
                let handle = c.read_u16()?;
                let data_len = c.read_u16()? as usize;
                if data_len > THINS_NET_MAX_IO_BYTES {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let data = c.read_padded_bytes(data_len)?;

                let net_proxy = self
                    .net_proxy
                    .as_deref_mut()
                    .ok_or(THINS_ERR_UNSUPPORTED_MSG)?;
                let written = net_proxy.write(hdr.session_id, handle, data)?;

                let mut w = Writer::new(4);
                w.write_u16(handle);
                w.write_u16(written);

                Ok(Some(OutboundPacket {
                    dest: src,
                    header: Self::make_reply_header(hdr, THINS_MSG_NET_WRITE_RESP, THINS_OK, 0),
                    payload: w.into_bytes(),
                }))
            }

            _ => Err(THINS_ERR_UNSUPPORTED_MSG),
        }
    }

    pub fn encode_ui_event(seq: u16, evt: &UiEvent) -> Result<(Header, Vec<u8>), u16> {
        let text_bytes = evt.text.as_bytes();
        if text_bytes.len() > THINS_MAX_TEXT_BYTES {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }

        let mut w = Writer::new(10 + text_bytes.len() + 2);
        w.write_u16(evt.tab_id);
        w.write_u16(evt.elem_id);
        w.write_u16(evt.evt_type);
        w.write_u32_words(evt.val);
        w.write_u16(text_bytes.len() as u16);
        w.write_padded_bytes(text_bytes);
        let payload = w.into_bytes();

        let hdr = Header {
            version: THINS_PROTO_VER,
            msg_type: THINS_MSG_UI_EVT,
            flags: THINS_FLAG_ACK_REQ,
            session_id: evt.session_id,
            seq,
            payload_len: payload.len() as u16,
            status: THINS_OK,
        };
        Ok((hdr, payload))
    }

    pub fn encode_fb_input(session_id: u16, seq: u16, evt: &FbInputEvent) -> (Header, Vec<u8>) {
        let payload = encode_fb_input(evt);
        let hdr = Header {
            version: THINS_PROTO_VER,
            msg_type: THINS_MSG_FB_INPUT,
            flags: 0,
            session_id,
            seq,
            payload_len: payload.len() as u16,
            status: THINS_OK,
        };
        (hdr, payload)
    }

    pub fn encode_ui_event_ext(
        seq: u16,
        evt: &UiEvent,
        dropped_events: u32,
    ) -> Result<(Header, Vec<u8>), u16> {
        let text_bytes = evt.text.as_bytes();
        // Payload overhead is 14 bytes (tab_id + elem_id + evt_type + val(4) + dropped(4) + text_len).
        let max_inline = THINS_MAX_PAYLOAD_BYTES.saturating_sub(14);
        let safe_len = text_bytes.len().min(max_inline);
        let mut safe_end = safe_len;
        while safe_end > 0 && !evt.text.is_char_boundary(safe_end) {
            safe_end -= 1;
        }
        let slice = &text_bytes[..safe_end];

        let mut w = Writer::new(14 + slice.len() + 2);
        w.write_u16(evt.tab_id);
        w.write_u16(evt.elem_id);
        w.write_u16(evt.evt_type);
        w.write_u32_words(evt.val);
        w.write_u32_words(dropped_events);
        w.write_u16(slice.len() as u16);
        w.write_padded_bytes(slice);
        let payload = w.into_bytes();

        let hdr = Header {
            version: THINS_PROTO_VER,
            msg_type: THINS_MSG_UI_EVT_EXT,
            flags: THINS_FLAG_ACK_REQ,
            session_id: evt.session_id,
            seq,
            payload_len: payload.len() as u16,
            status: THINS_OK,
        };
        Ok((hdr, payload))
    }

    pub fn element_record_to_wire(rec: &ElementRecord) -> Result<Vec<u8>, u16> {
        let mut w = Writer::new(THINS_ELEM_FIXED_BYTES + rec.text.len() + 2);
        encode_element_record(&mut w, rec)?;
        Ok(w.into_bytes())
    }

    pub fn adv_element_record_to_wire(rec: &AdvElementRecord) -> Result<Vec<u8>, u16> {
        let mut w = Writer::new(THINS_ADV_ELEM_FIXED_BYTES + rec.text.len() + 2);
        encode_adv_element_record(&mut w, rec)?;
        Ok(w.into_bytes())
    }
}

/// Returns `(tz_west, tz_minutes, dst)` for the host's local timezone at `secs_utc`.
fn host_timezone(secs_utc: u64) -> (u16, u16, u16) {
    #[cfg(unix)]
    {
        use std::ffi::{c_char, c_int, c_long};

        #[repr(C)]
        struct Tm {
            tm_sec: c_int,
            tm_min: c_int,
            tm_hour: c_int,
            tm_mday: c_int,
            tm_mon: c_int,
            tm_year: c_int,
            tm_wday: c_int,
            tm_yday: c_int,
            tm_isdst: c_int,
            tm_gmtoff: c_long,
            tm_zone: *const c_char,
        }

        extern "C" {
            fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
        }

        let t = secs_utc as i64;
        let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
        // SAFETY: `t` and `tm` are valid pointers for the duration of `localtime_r`.
        let ptr = unsafe { localtime_r(&t, tm.as_mut_ptr()) };
        if !ptr.is_null() {
            let tm = unsafe { tm.assume_init() };
            let offset_secs = tm.tm_gmtoff as i64;
            let tz_west = if offset_secs < 0 { 1 } else { 0 };
            let tz_minutes = (offset_secs.unsigned_abs() / 60).min(u16::MAX as u64) as u16;
            let dst = if tm.tm_isdst > 0 { 1 } else { 0 };
            return (tz_west, tz_minutes, dst);
        }
    }

    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTimeWin {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }

        #[repr(C)]
        struct TimeZoneInformation {
            bias: i32,
            standard_name: [u16; 32],
            standard_date: SystemTimeWin,
            standard_bias: i32,
            daylight_name: [u16; 32],
            daylight_date: SystemTimeWin,
            daylight_bias: i32,
        }

        #[link(name = "kernel32")]
        extern "system" {
            fn GetTimeZoneInformation(lp_time_zone_information: *mut TimeZoneInformation) -> u32;
        }

        let mut tzi = std::mem::MaybeUninit::<TimeZoneInformation>::zeroed();
        let ret = unsafe { GetTimeZoneInformation(tzi.as_mut_ptr()) };
        if ret != u32::MAX {
            let tzi = unsafe { tzi.assume_init() };
            // Windows Bias satisfies UTC = local + bias (in minutes).
            // TIME_ZONE_ID_DAYLIGHT == 2, TIME_ZONE_ID_STANDARD == 1.
            let (total_bias, dst) = match ret {
                2 => (tzi.bias + tzi.daylight_bias, 1),
                1 => (tzi.bias + tzi.standard_bias, 0),
                _ => (tzi.bias, 0),
            };
            let tz_west = if total_bias > 0 { 1 } else { 0 };
            let tz_minutes = total_bias.unsigned_abs().min(u16::MAX as u32) as u16;
            return (tz_west, tz_minutes, dst);
        }
    }

    let _ = secs_utc;
    (0, 0, 0)
}
