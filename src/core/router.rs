use std::net::SocketAddrV4;

use crate::fs::sandbox::{
    ClientFsManager, THINS_LIST_FLAG_DIRS_ONLY, THINS_LIST_FLAG_FILES_ONLY, THINS_OPEN_CREATE,
    THINS_OPEN_READ, THINS_OPEN_TRUNC, THINS_OPEN_WRITE,
};
use crate::policy::guard::PolicyGuard;
use crate::proto::codec::{
    decode_element_record, encode_element_record, Cursor, ElementRecord, Header, Writer,
};
use crate::proto::constants::*;
use crate::state::session::{SessionStore, THINS_TAB_FLAG_CLEAR_EXISTING, THINS_TAB_FLAG_SELECT_NOW};
use crate::ui::types::{TabLayoutMode, UiEvent};

pub struct OutboundPacket {
    pub dest: SocketAddrV4,
    pub header: Header,
    pub payload: Vec<u8>,
}

pub struct PacketRouter<'a> {
    pub policy: &'a mut PolicyGuard,
    pub sessions: &'a mut SessionStore,
    pub fs: &'a mut ClientFsManager,
}

impl<'a> PacketRouter<'a> {
    pub fn new(
        policy: &'a mut PolicyGuard,
        sessions: &'a mut SessionStore,
        fs: &'a mut ClientFsManager,
    ) -> Self {
        Self {
            policy,
            sessions,
            fs,
        }
    }

    pub fn prune_expired_sessions(&mut self, now_ms: u64) {
        let expired = self.policy.prune_expired(now_ms);
        for &sid in &expired {
            self.fs.close_all_for_session_everywhere(sid);
        }
        self.sessions.remove_sessions(&expired);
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

        if (hdr.flags & THINS_FLAG_ACK_REQ) != 0 && hdr.msg_type != THINS_MSG_SESSION_OPEN {
            out.push(Self::make_ack(src, &hdr));
        }

        match self.dispatch(src, &hdr, payload, now_ms) {
            Ok(Some(reply)) => out.push(reply),
            Ok(None) => {}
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
            THINS_MSG_SESSION_OPEN => {
                let mut c = Cursor::new(payload);
                let session_flags = c.read_u16()?;
                let width_hint = c.read_u16()?;
                let height_hint = c.read_u16()?;
                let title_len = c.read_u16()? as usize;
                if title_len > THINS_MAX_TEXT_BYTES {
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

                let mut w = Writer::new(8);
                w.write_u16(self.policy.config.max_tabs_per_session as u16);
                w.write_u16(self.policy.config.max_elems_per_tab as u16);
                w.write_u16(1u16);
                w.write_u16(0u16);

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
                if title_len > THINS_MAX_TEXT_BYTES {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let raw_title = c.read_padded_bytes(title_len)?;
                let title =
                    String::from_utf8(raw_title.to_vec()).map_err(|_| THINS_ERR_BAD_PACKET)?;

                sess.upsert_tab(
                    self.policy,
                    tab_id,
                    title,
                    tab_flags & !THINS_TAB_FLAG_SELECT_NOW,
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
                let mut records = Vec::with_capacity(elem_count);
                for _ in 0..elem_count {
                    records.push(decode_element_record(&mut c)?);
                }
                sess.set_display_list(self.policy, tab_id, layout_mode, layout_arg0, records)?;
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

                let mut w = Writer::new(8);
                w.write_u16(info.entry_type);
                w.write_u16(info.attr_flags);
                w.write_u32_words(info.size);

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

                let (data, eof) = self.fs.for_ip_mut(ip).read(hdr.session_id, handle, offset, req_len)?;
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

                let written = self.fs.for_ip_mut(ip).write(hdr.session_id, handle, offset, data)?;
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
                if (list_flags & !(THINS_LIST_FLAG_DIRS_ONLY | THINS_LIST_FLAG_FILES_ONLY)) != 0 {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let raw_path = c.read_padded_bytes(path_len)?;
                let path_str =
                    String::from_utf8(raw_path.to_vec()).map_err(|_| THINS_ERR_BAD_PACKET)?;

                let page = self
                    .fs
                    .for_ip_mut(ip).list_paginated(&path_str, start_idx, max_entries, list_flags)?;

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

    pub fn element_record_to_wire(rec: &ElementRecord) -> Result<Vec<u8>, u16> {
        let mut w = Writer::new(THINS_ELEM_FIXED_BYTES + rec.text.len() + 2);
        encode_element_record(&mut w, rec)?;
        Ok(w.into_bytes())
    }
}
