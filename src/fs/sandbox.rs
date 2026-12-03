use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use crate::proto::codec::Writer;
use crate::config::ServerConfig;
use crate::proto::constants::*;

pub const THINS_OPEN_READ: u16 = 1 << 0;
pub const THINS_OPEN_WRITE: u16 = 1 << 1;
pub const THINS_OPEN_CREATE: u16 = 1 << 2;
pub const THINS_OPEN_TRUNC: u16 = 1 << 3;

pub const THINS_ENTRY_FILE: u16 = 1;
pub const THINS_ENTRY_DIR: u16 = 2;

pub const THINS_LIST_FLAG_DIRS_ONLY: u16 = 1 << 0;
pub const THINS_LIST_FLAG_FILES_ONLY: u16 = 1 << 1;
pub const THINS_LIST_RESP_HAS_MORE: u16 = 1 << 0;

struct OpenFileEntry {
    session_id: u16,
    file: File,
    writable: bool,
}

#[derive(Debug, Clone)]
pub struct StatInfo {
    pub entry_type: u16,
    pub attr_flags: u16,
    pub size: u32,
}

#[derive(Debug, Clone)]
pub struct ListPage {
    pub next_idx: u16,
    pub entry_count: u16,
    pub list_status: u16,
    pub encoded_entries: Vec<u8>,
}

pub struct FsSandbox {
    root: PathBuf,
    read_only: bool,
    next_handle: u16,
    handles: HashMap<u16, OpenFileEntry>,
}

impl FsSandbox {
    pub fn new(root_dir: impl AsRef<Path>, read_only: bool) -> Result<Self, u16> {
        fs::create_dir_all(&root_dir).map_err(|_| THINS_ERR_IO_ERROR)?;
        let root = fs::canonicalize(&root_dir).map_err(|_| THINS_ERR_IO_ERROR)?;
        Ok(Self {
            root,
            read_only,
            next_handle: 1,
            handles: HashMap::new(),
        })
    }

    pub fn open_file_count_for_session(&self, session_id: u16) -> usize {
        self.handles
            .values()
            .filter(|h| h.session_id == session_id)
            .count()
    }

    pub fn close_all_for_session(&mut self, session_id: u16) {
        self.handles.retain(|_, h| h.session_id != session_id);
    }

    fn resolve_path(&self, rel_path: &str, allow_missing_leaf: bool) -> Result<PathBuf, u16> {
        if rel_path.is_empty() || rel_path.len() > THINS_MAX_PATH_BYTES || rel_path.contains('\0') {
            return Err(THINS_ERR_ACCESS_DENIED);
        }

        let rel = Path::new(rel_path);
        if rel.is_absolute() {
            return Err(THINS_ERR_ACCESS_DENIED);
        }

        let mut clean_rel = PathBuf::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(part) => clean_rel.push(part),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(THINS_ERR_ACCESS_DENIED);
                }
            }
        }

        let candidate = self.root.join(&clean_rel);

        if let Ok(canon) = fs::canonicalize(&candidate) {
            if !canon.starts_with(&self.root) {
                return Err(THINS_ERR_ACCESS_DENIED);
            }
            return Ok(canon);
        }

        if allow_missing_leaf {
            if let Some(parent) = candidate.parent() {
                if let Ok(canon_parent) = fs::canonicalize(parent) {
                    if !canon_parent.starts_with(&self.root) {
                        return Err(THINS_ERR_ACCESS_DENIED);
                    }
                    if let Some(name) = candidate.file_name() {
                        return Ok(canon_parent.join(name));
                    }
                }
            }
        }

        Err(THINS_ERR_NOT_FOUND)
    }

    pub fn open(
        &mut self,
        session_id: u16,
        rel_path: &str,
        open_flags: u16,
        max_open_files: usize,
    ) -> Result<(u16, u32), u16> {
        if self.open_file_count_for_session(session_id) >= max_open_files {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }

        let want_read = (open_flags & THINS_OPEN_READ) != 0 || open_flags == 0;
        let want_write = (open_flags & THINS_OPEN_WRITE) != 0;
        let want_create = (open_flags & THINS_OPEN_CREATE) != 0;
        let want_trunc = (open_flags & THINS_OPEN_TRUNC) != 0;

        if (want_write || want_create || want_trunc) && self.read_only {
            return Err(THINS_ERR_ACCESS_DENIED);
        }

        let target = self.resolve_path(rel_path, want_create)?;

        let mut opts = OpenOptions::new();
        opts.read(want_read);
        if want_write {
            opts.write(true);
        }
        if want_create {
            opts.create(true);
        }
        if want_trunc {
            opts.truncate(true);
        }

        let file = opts.open(&target).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => THINS_ERR_NOT_FOUND,
            std::io::ErrorKind::PermissionDenied => THINS_ERR_ACCESS_DENIED,
            _ => THINS_ERR_IO_ERROR,
        })?;

        let meta = file.metadata().map_err(|_| THINS_ERR_IO_ERROR)?;
        if meta.is_dir() {
            return Err(THINS_ERR_ACCESS_DENIED);
        }

        let size_u32 = u32::try_from(meta.len()).unwrap_or(u32::MAX);

        let mut handle = self.next_handle;
        for _ in 0..u16::MAX {
            if handle == 0 {
                handle = 1;
            }
            if !self.handles.contains_key(&handle) {
                break;
            }
            handle = handle.wrapping_add(1);
        }
        if self.handles.contains_key(&handle) {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }
        self.next_handle = handle.wrapping_add(1);
        if self.next_handle == 0 {
            self.next_handle = 1;
        }

        self.handles.insert(
            handle,
            OpenFileEntry {
                session_id,
                file,
                writable: want_write,
            },
        );

        Ok((handle, size_u32))
    }

    pub fn close(&mut self, session_id: u16, handle: u16) -> Result<(), u16> {
        match self.handles.get(&handle) {
            Some(entry) if entry.session_id == session_id => {
                self.handles.remove(&handle);
                Ok(())
            }
            _ => Err(THINS_ERR_BAD_HANDLE),
        }
    }

    pub fn stat(&self, rel_path: &str) -> Result<StatInfo, u16> {
        let target = self.resolve_path(rel_path, false)?;
        let meta = fs::metadata(&target).map_err(|_| THINS_ERR_IO_ERROR)?;
        let entry_type = if meta.is_dir() {
            THINS_ENTRY_DIR
        } else if meta.is_file() {
            THINS_ENTRY_FILE
        } else {
            return Err(THINS_ERR_ACCESS_DENIED);
        };
        let attr_flags = if self.read_only || meta.permissions().readonly() {
            1 << 0
        } else {
            0
        };
        let size = if entry_type == THINS_ENTRY_FILE {
            u32::try_from(meta.len()).unwrap_or(u32::MAX)
        } else {
            0
        };
        Ok(StatInfo {
            entry_type,
            attr_flags,
            size,
        })
    }

    pub fn read(
        &mut self,
        session_id: u16,
        handle: u16,
        offset: u32,
        req_len: u16,
    ) -> Result<(Vec<u8>, bool), u16> {
        let entry = self
            .handles
            .get_mut(&handle)
            .filter(|e| e.session_id == session_id)
            .ok_or(THINS_ERR_BAD_HANDLE)?;

        let cap = (req_len as usize).min(THINS_MAX_PAYLOAD_BYTES.saturating_sub(16));
        entry
            .file
            .seek(SeekFrom::Start(offset as u64))
            .map_err(|_| THINS_ERR_IO_ERROR)?;

        let mut buf = vec![0u8; cap];
        let mut total = 0usize;
        while total < cap {
            match entry.file.read(&mut buf[total..]) {
                Ok(0) => break,
                Ok(n) => total += n,
                Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(THINS_ERR_IO_ERROR),
            }
        }
        buf.truncate(total);
        let eof = total < cap;
        Ok((buf, eof))
    }

    pub fn write(
        &mut self,
        session_id: u16,
        handle: u16,
        offset: u32,
        data: &[u8],
    ) -> Result<u16, u16> {
        if self.read_only {
            return Err(THINS_ERR_ACCESS_DENIED);
        }
        let entry = self
            .handles
            .get_mut(&handle)
            .filter(|e| e.session_id == session_id)
            .ok_or(THINS_ERR_BAD_HANDLE)?;

        if !entry.writable {
            return Err(THINS_ERR_ACCESS_DENIED);
        }

        entry
            .file
            .seek(SeekFrom::Start(offset as u64))
            .map_err(|_| THINS_ERR_IO_ERROR)?;

        let mut total = 0usize;
        while total < data.len() {
            match entry.file.write(&data[total..]) {
                Ok(0) => return Err(THINS_ERR_IO_ERROR),
                Ok(n) => total += n,
                Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err(THINS_ERR_IO_ERROR),
            }
        }

        u16::try_from(total).map_err(|_| THINS_ERR_QUOTA_EXCEEDED)
    }

    pub fn list_paginated(
        &self,
        rel_path: &str,
        start_idx: u16,
        max_entries: u16,
        list_flags: u16,
    ) -> Result<ListPage, u16> {
        let dir_path = self.resolve_path(rel_path, false)?;
        let meta = fs::metadata(&dir_path).map_err(|_| THINS_ERR_IO_ERROR)?;
        if !meta.is_dir() {
            return Err(THINS_ERR_ACCESS_DENIED);
        }

        let dirs_only = (list_flags & THINS_LIST_FLAG_DIRS_ONLY) != 0;
        let files_only = (list_flags & THINS_LIST_FLAG_FILES_ONLY) != 0;

        let mut names_and_types: Vec<(String, u16, u32)> = Vec::new();
        let entries = fs::read_dir(&dir_path).map_err(|_| THINS_ERR_IO_ERROR)?;

        for item in entries {
            let entry = item.map_err(|_| THINS_ERR_IO_ERROR)?;
            let ft = entry.file_type().map_err(|_| THINS_ERR_IO_ERROR)?;
            let (etype, size) = if ft.is_dir() {
                (THINS_ENTRY_DIR, 0)
            } else if ft.is_file() {
                let sz = entry
                    .metadata()
                    .map(|m| u32::try_from(m.len()).unwrap_or(u32::MAX))
                    .unwrap_or(0);
                (THINS_ENTRY_FILE, sz)
            } else {
                continue;
            };

            if dirs_only && etype != THINS_ENTRY_DIR {
                continue;
            }
            if files_only && etype != THINS_ENTRY_FILE {
                continue;
            }

            let name = entry.file_name().to_string_lossy().into_owned();
            names_and_types.push((name, etype, size));
        }

        names_and_types.sort_by(|a, b| a.0.cmp(&b.0));

        let start = start_idx as usize;
        let requested_cap = (max_entries as usize).min(THINS_MAX_LIST_ENTRIES_PER_MSG);
        let max_by_payload = THINS_MAX_PAYLOAD_BYTES / THINS_LIST_ENTRY_BYTES;
        let page_cap = requested_cap.min(max_by_payload);

        let mut writer = Writer::new(page_cap * THINS_LIST_ENTRY_BYTES);
        let mut written = 0u16;
        let mut idx = start;

        while idx < names_and_types.len() && (written as usize) < page_cap {
            let (ref name, etype, size) = names_and_types[idx];
            let attr_flags: u16 = if self.read_only { 1 << 0 } else { 0 };

            writer.write_u16(etype);
            writer.write_u16(attr_flags);
            writer.write_u32_words(size);

            let mut name_buf = [0u8; THINS_LIST_ENTRY_NAME_BYTES];
            let raw = name.as_bytes();
            let copy_len = raw.len().min(THINS_LIST_ENTRY_NAME_BYTES);
            name_buf[..copy_len].copy_from_slice(&raw[..copy_len]);
            writer.buf.extend_from_slice(&name_buf);

            written += 1;
            idx += 1;
        }

        let has_more = idx < names_and_types.len();
        let next_idx = u16::try_from(idx).unwrap_or(u16::MAX);

        Ok(ListPage {
            next_idx,
            entry_count: written,
            list_status: if has_more { THINS_LIST_RESP_HAS_MORE } else { 0 },
            encoded_entries: writer.into_bytes(),
        })
    }
}

pub struct ClientFsManager {
    per_ip: HashMap<Ipv4Addr, FsSandbox>,
    default_fs: FsSandbox,
}

impl ClientFsManager {
    pub fn from_config(cfg: &ServerConfig) -> Result<Self, u16> {
        let default_fs = FsSandbox::new(&cfg.default_root_dir, cfg.default_read_only)?;
        let mut per_ip = HashMap::new();
        for (ip, resolved) in cfg.client_map() {
            let sb = FsSandbox::new(&resolved.root_dir, resolved.read_only)?;
            per_ip.insert(ip, sb);
        }
        Ok(Self { per_ip, default_fs })
    }

    pub fn for_ip_mut(&mut self, ip: Ipv4Addr) -> &mut FsSandbox {
        self.per_ip.get_mut(&ip).unwrap_or(&mut self.default_fs)
    }

    pub fn close_all_for_session_everywhere(&mut self, session_id: u16) {
        self.default_fs.close_all_for_session(session_id);
        for sb in self.per_ip.values_mut() {
            sb.close_all_for_session(session_id);
        }
    }

    pub fn close_all_for_session(&mut self, ip: Ipv4Addr, session_id: u16) {
        self.for_ip_mut(ip).close_all_for_session(session_id);
    }
}
