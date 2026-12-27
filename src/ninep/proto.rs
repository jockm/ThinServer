//! 9P2000 wire protocol codec (little-endian framing, Qids, Stats, T/R messages).

use std::io::{self, Read, Write};

pub const NINEP_VERSION: &str = "9P2000";
pub const DEFAULT_MSIZE: u32 = 8192;
pub const MIN_MSIZE: u32 = 256;
pub const MAX_MSIZE: u32 = 65_536;
pub const HEADER_SIZE: usize = 7; // size[4] type[1] tag[2]
pub const QID_SIZE: usize = 13; // type[1] version[4] path[8]
pub const NOFID: u32 = u32::MAX;
pub const NOTAG: u16 = u16::MAX;
pub const MAX_WELEM: usize = 16;

// Qid type bits
pub const QTDIR: u8 = 0x80;
pub const QTAPPEND: u8 = 0x40;
pub const QTEXCL: u8 = 0x20;
pub const QTAUTH: u8 = 0x08;
pub const QTTMP: u8 = 0x04;
pub const QTFILE: u8 = 0x00;

// Stat mode bits
pub const DMDIR: u32 = 0x8000_0000;
pub const DMAPPEND: u32 = 0x4000_0000;
pub const DMEXCL: u32 = 0x2000_0000;
pub const DMAUTH: u32 = 0x0800_0000;
pub const DMTMP: u32 = 0x0400_0000;

// Open mode flags
pub const OREAD: u8 = 0x00;
pub const OWRITE: u8 = 0x01;
pub const ORDWR: u8 = 0x02;
pub const OEXEC: u8 = 0x03;
pub const OTRUNC: u8 = 0x10;
pub const ORCLOSE: u8 = 0x40;

// 9P2000 message type bytes
pub const TVERSION: u8 = 100;
pub const RVERSION: u8 = 101;
pub const TAUTH: u8 = 102;
pub const RAUTH: u8 = 103;
pub const TATTACH: u8 = 104;
pub const RATTACH: u8 = 105;
pub const RERROR: u8 = 107;
pub const TFLUSH: u8 = 108;
pub const RFLUSH: u8 = 109;
pub const TWALK: u8 = 110;
pub const RWALK: u8 = 111;
pub const TOPEN: u8 = 112;
pub const ROPEN: u8 = 113;
pub const TCREATE: u8 = 114;
pub const RCREATE: u8 = 115;
pub const TREAD: u8 = 116;
pub const RREAD: u8 = 117;
pub const TWRITE: u8 = 118;
pub const RWRITE: u8 = 119;
pub const TCLUNK: u8 = 120;
pub const RCLUNK: u8 = 121;
pub const TREMOVE: u8 = 122;
pub const RREMOVE: u8 = 123;
pub const TSTAT: u8 = 124;
pub const RSTAT: u8 = 125;
pub const TWSTAT: u8 = 126;
pub const RWSTAT: u8 = 127;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Qid {
    pub qtype: u8,
    pub version: u32,
    pub path: u64,
}

impl Qid {
    pub fn file(path: u64, version: u32) -> Self {
        Self {
            qtype: QTFILE,
            version,
            path,
        }
    }

    pub fn dir(path: u64, version: u32) -> Self {
        Self {
            qtype: QTDIR,
            version,
            path,
        }
    }

    pub fn is_dir(&self) -> bool {
        (self.qtype & QTDIR) != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stat {
    pub stype: u16,
    pub dev: u32,
    pub qid: Qid,
    pub mode: u32,
    pub atime: u32,
    pub mtime: u32,
    pub length: u64,
    pub name: String,
    pub uid: String,
    pub gid: String,
    pub muid: String,
}

impl Stat {
    pub fn encode(&self) -> Vec<u8> {
        let mut inner = Vec::with_capacity(64 + self.name.len());
        put_u16(&mut inner, self.stype);
        put_u32(&mut inner, self.dev);
        put_qid(&mut inner, &self.qid);
        put_u32(&mut inner, self.mode);
        put_u32(&mut inner, self.atime);
        put_u32(&mut inner, self.mtime);
        put_u64(&mut inner, self.length);
        put_str(&mut inner, &self.name);
        put_str(&mut inner, &self.uid);
        put_str(&mut inner, &self.gid);
        put_str(&mut inner, &self.muid);

        let mut out = Vec::with_capacity(2 + inner.len());
        put_u16(&mut out, inner.len() as u16);
        out.extend_from_slice(&inner);
        out
    }

    pub fn decode(cur: &mut Cursor<'_>) -> Result<Self, String> {
        let size = cur.get_u16()? as usize;
        let sub_bytes = cur.get_bytes(size)?;
        let mut sub = Cursor::new(sub_bytes);
        let stype = sub.get_u16()?;
        let dev = sub.get_u32()?;
        let qid = sub.get_qid()?;
        let mode = sub.get_u32()?;
        let atime = sub.get_u32()?;
        let mtime = sub.get_u32()?;
        let length = sub.get_u64()?;
        let name = sub.get_str()?;
        let uid = sub.get_str()?;
        let gid = sub.get_str()?;
        let muid = sub.get_str()?;
        if !sub.is_empty() {
            return Err("trailing bytes in stat".to_string());
        }
        Ok(Self {
            stype,
            dev,
            qid,
            mode,
            atime,
            mtime,
            length,
            name,
            uid,
            gid,
            muid,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tmessage {
    Version {
        msize: u32,
        version: String,
    },
    Auth {
        afid: u32,
        uname: String,
        aname: String,
    },
    Attach {
        fid: u32,
        afid: u32,
        uname: String,
        aname: String,
    },
    Flush {
        oldtag: u16,
    },
    Walk {
        fid: u32,
        newfid: u32,
        wnames: Vec<String>,
    },
    Open {
        fid: u32,
        mode: u8,
    },
    Create {
        fid: u32,
        name: String,
        perm: u32,
        mode: u8,
    },
    Read {
        fid: u32,
        offset: u64,
        count: u32,
    },
    Write {
        fid: u32,
        offset: u64,
        data: Vec<u8>,
    },
    Clunk {
        fid: u32,
    },
    Remove {
        fid: u32,
    },
    Stat {
        fid: u32,
    },
    Wstat {
        fid: u32,
        stat: Stat,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rmessage {
    Version { msize: u32, version: String },
    Auth { aqid: Qid },
    Attach { qid: Qid },
    Error { ename: String },
    Flush,
    Walk { wqids: Vec<Qid> },
    Open { qid: Qid, iounit: u32 },
    Create { qid: Qid, iounit: u32 },
    Read { data: Vec<u8> },
    Write { count: u32 },
    Clunk,
    Remove,
    Stat { stat: Stat },
    Wstat,
}

impl Tmessage {
    pub fn decode(msg_type: u8, payload: &[u8]) -> Result<Self, String> {
        let mut c = Cursor::new(payload);
        let msg = match msg_type {
            TVERSION => {
                let msize = c.get_u32()?;
                let version = c.get_str()?;
                Tmessage::Version { msize, version }
            }
            TAUTH => {
                let afid = c.get_u32()?;
                let uname = c.get_str()?;
                let aname = c.get_str()?;
                Tmessage::Auth { afid, uname, aname }
            }
            TATTACH => {
                let fid = c.get_u32()?;
                let afid = c.get_u32()?;
                let uname = c.get_str()?;
                let aname = c.get_str()?;
                Tmessage::Attach {
                    fid,
                    afid,
                    uname,
                    aname,
                }
            }
            TFLUSH => {
                let oldtag = c.get_u16()?;
                Tmessage::Flush { oldtag }
            }
            TWALK => {
                let fid = c.get_u32()?;
                let newfid = c.get_u32()?;
                let nwname = c.get_u16()? as usize;
                if nwname > MAX_WELEM {
                    return Err("too many walk elements".to_string());
                }
                let mut wnames = Vec::with_capacity(nwname);
                for _ in 0..nwname {
                    wnames.push(c.get_str()?);
                }
                Tmessage::Walk {
                    fid,
                    newfid,
                    wnames,
                }
            }
            TOPEN => {
                let fid = c.get_u32()?;
                let mode = c.get_u8()?;
                Tmessage::Open { fid, mode }
            }
            TCREATE => {
                let fid = c.get_u32()?;
                let name = c.get_str()?;
                let perm = c.get_u32()?;
                let mode = c.get_u8()?;
                Tmessage::Create {
                    fid,
                    name,
                    perm,
                    mode,
                }
            }
            TREAD => {
                let fid = c.get_u32()?;
                let offset = c.get_u64()?;
                let count = c.get_u32()?;
                Tmessage::Read { fid, offset, count }
            }
            TWRITE => {
                let fid = c.get_u32()?;
                let offset = c.get_u64()?;
                let count = c.get_u32()? as usize;
                let data = c.get_bytes(count)?.to_vec();
                Tmessage::Write { fid, offset, data }
            }
            TCLUNK => {
                let fid = c.get_u32()?;
                Tmessage::Clunk { fid }
            }
            TREMOVE => {
                let fid = c.get_u32()?;
                Tmessage::Remove { fid }
            }
            TSTAT => {
                let fid = c.get_u32()?;
                Tmessage::Stat { fid }
            }
            TWSTAT => {
                let fid = c.get_u32()?;
                let outer_len = c.get_u16()? as usize;
                let stat_bytes = c.get_bytes(outer_len)?;
                let mut sc = Cursor::new(stat_bytes);
                let stat = Stat::decode(&mut sc)?;
                if !sc.is_empty() {
                    return Err("trailing bytes in Twstat".to_string());
                }
                Tmessage::Wstat { fid, stat }
            }
            other => return Err(format!("unknown 9P2000 message type {other}")),
        };
        if !c.is_empty() {
            return Err("trailing bytes in 9P2000 message".to_string());
        }
        Ok(msg)
    }

    pub fn encode(&self, tag: u16) -> Vec<u8> {
        let mut payload = Vec::new();
        let mtype = match self {
            Tmessage::Version { msize, version } => {
                put_u32(&mut payload, *msize);
                put_str(&mut payload, version);
                TVERSION
            }
            Tmessage::Auth { afid, uname, aname } => {
                put_u32(&mut payload, *afid);
                put_str(&mut payload, uname);
                put_str(&mut payload, aname);
                TAUTH
            }
            Tmessage::Attach {
                fid,
                afid,
                uname,
                aname,
            } => {
                put_u32(&mut payload, *fid);
                put_u32(&mut payload, *afid);
                put_str(&mut payload, uname);
                put_str(&mut payload, aname);
                TATTACH
            }
            Tmessage::Flush { oldtag } => {
                put_u16(&mut payload, *oldtag);
                TFLUSH
            }
            Tmessage::Walk {
                fid,
                newfid,
                wnames,
            } => {
                put_u32(&mut payload, *fid);
                put_u32(&mut payload, *newfid);
                put_u16(&mut payload, wnames.len() as u16);
                for name in wnames {
                    put_str(&mut payload, name);
                }
                TWALK
            }
            Tmessage::Open { fid, mode } => {
                put_u32(&mut payload, *fid);
                payload.push(*mode);
                TOPEN
            }
            Tmessage::Create {
                fid,
                name,
                perm,
                mode,
            } => {
                put_u32(&mut payload, *fid);
                put_str(&mut payload, name);
                put_u32(&mut payload, *perm);
                payload.push(*mode);
                TCREATE
            }
            Tmessage::Read { fid, offset, count } => {
                put_u32(&mut payload, *fid);
                put_u64(&mut payload, *offset);
                put_u32(&mut payload, *count);
                TREAD
            }
            Tmessage::Write { fid, offset, data } => {
                put_u32(&mut payload, *fid);
                put_u64(&mut payload, *offset);
                put_u32(&mut payload, data.len() as u32);
                payload.extend_from_slice(data);
                TWRITE
            }
            Tmessage::Clunk { fid } => {
                put_u32(&mut payload, *fid);
                TCLUNK
            }
            Tmessage::Remove { fid } => {
                put_u32(&mut payload, *fid);
                TREMOVE
            }
            Tmessage::Stat { fid } => {
                put_u32(&mut payload, *fid);
                TSTAT
            }
            Tmessage::Wstat { fid, stat } => {
                let encoded = stat.encode();
                put_u32(&mut payload, *fid);
                put_u16(&mut payload, encoded.len() as u16);
                payload.extend_from_slice(&encoded);
                TWSTAT
            }
        };
        wrap_frame(mtype, tag, &payload)
    }
}

impl Rmessage {
    pub fn encode(&self, tag: u16) -> Vec<u8> {
        let mut payload = Vec::new();
        let mtype = match self {
            Rmessage::Version { msize, version } => {
                put_u32(&mut payload, *msize);
                put_str(&mut payload, version);
                RVERSION
            }
            Rmessage::Auth { aqid } => {
                put_qid(&mut payload, aqid);
                RAUTH
            }
            Rmessage::Attach { qid } => {
                put_qid(&mut payload, qid);
                RATTACH
            }
            Rmessage::Error { ename } => {
                put_str(&mut payload, ename);
                RERROR
            }
            Rmessage::Flush => RFLUSH,
            Rmessage::Walk { wqids } => {
                put_u16(&mut payload, wqids.len() as u16);
                for q in wqids {
                    put_qid(&mut payload, q);
                }
                RWALK
            }
            Rmessage::Open { qid, iounit } => {
                put_qid(&mut payload, qid);
                put_u32(&mut payload, *iounit);
                ROPEN
            }
            Rmessage::Create { qid, iounit } => {
                put_qid(&mut payload, qid);
                put_u32(&mut payload, *iounit);
                RCREATE
            }
            Rmessage::Read { data } => {
                put_u32(&mut payload, data.len() as u32);
                payload.extend_from_slice(data);
                RREAD
            }
            Rmessage::Write { count } => {
                put_u32(&mut payload, *count);
                RWRITE
            }
            Rmessage::Clunk => RCLUNK,
            Rmessage::Remove => RREMOVE,
            Rmessage::Stat { stat } => {
                let encoded = stat.encode();
                put_u16(&mut payload, encoded.len() as u16);
                payload.extend_from_slice(&encoded);
                RSTAT
            }
            Rmessage::Wstat => RWSTAT,
        };
        wrap_frame(mtype, tag, &payload)
    }

    pub fn decode(msg_type: u8, payload: &[u8]) -> Result<Self, String> {
        let mut c = Cursor::new(payload);
        let msg = match msg_type {
            RVERSION => Rmessage::Version {
                msize: c.get_u32()?,
                version: c.get_str()?,
            },
            RAUTH => Rmessage::Auth { aqid: c.get_qid()? },
            RATTACH => Rmessage::Attach { qid: c.get_qid()? },
            RERROR => Rmessage::Error { ename: c.get_str()? },
            RFLUSH => Rmessage::Flush,
            RWALK => {
                let nwqid = c.get_u16()? as usize;
                if nwqid > MAX_WELEM {
                    return Err("too many qids in Rwalk".to_string());
                }
                let mut wqids = Vec::with_capacity(nwqid);
                for _ in 0..nwqid {
                    wqids.push(c.get_qid()?);
                }
                Rmessage::Walk { wqids }
            }
            ROPEN => Rmessage::Open {
                qid: c.get_qid()?,
                iounit: c.get_u32()?,
            },
            RCREATE => Rmessage::Create {
                qid: c.get_qid()?,
                iounit: c.get_u32()?,
            },
            RREAD => {
                let count = c.get_u32()? as usize;
                let data = c.get_bytes(count)?.to_vec();
                Rmessage::Read { data }
            }
            RWRITE => Rmessage::Write {
                count: c.get_u32()?,
            },
            RCLUNK => Rmessage::Clunk,
            RREMOVE => Rmessage::Remove,
            RSTAT => {
                let outer_len = c.get_u16()? as usize;
                let stat_bytes = c.get_bytes(outer_len)?;
                let mut sc = Cursor::new(stat_bytes);
                let stat = Stat::decode(&mut sc)?;
                if !sc.is_empty() {
                    return Err("trailing bytes in Rstat".to_string());
                }
                Rmessage::Stat { stat }
            }
            RWSTAT => Rmessage::Wstat,
            other => return Err(format!("unknown 9P2000 reply type {other}")),
        };
        if !c.is_empty() {
            return Err("trailing bytes in 9P2000 reply".to_string());
        }
        Ok(msg)
    }
}

pub fn read_raw_frame<R: Read>(r: &mut R, max_size: u32) -> io::Result<Option<(u8, u16, Vec<u8>)>> {
    let mut size_buf = [0u8; 4];
    match r.read_exact(&mut size_buf) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let size = u32::from_le_bytes(size_buf);
    if (size as usize) < HEADER_SIZE || size > max_size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid 9P2000 frame size {size} (max {max_size})"),
        ));
    }
    let rest_len = (size as usize) - 4;
    let mut rest = vec![0u8; rest_len];
    r.read_exact(&mut rest)?;
    let msg_type = rest[0];
    let tag = u16::from_le_bytes([rest[1], rest[2]]);
    let payload = rest[3..].to_vec();
    Ok(Some((msg_type, tag, payload)))
}

pub fn read_tmessage<R: Read>(r: &mut R, max_size: u32) -> io::Result<Option<(u16, Tmessage)>> {
    let Some((msg_type, tag, payload)) = read_raw_frame(r, max_size)? else {
        return Ok(None);
    };
    let msg = Tmessage::decode(msg_type, &payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(Some((tag, msg)))
}

pub fn read_rmessage<R: Read>(r: &mut R, max_size: u32) -> io::Result<(u16, Rmessage)> {
    let (msg_type, tag, payload) = read_raw_frame(r, max_size)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "connection closed"))?;
    let msg = Rmessage::decode(msg_type, &payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok((tag, msg))
}

pub fn write_rmessage<W: Write>(w: &mut W, tag: u16, msg: &Rmessage) -> io::Result<()> {
    let bytes = msg.encode(tag);
    w.write_all(&bytes)?;
    w.flush()
}

pub fn write_tmessage<W: Write>(w: &mut W, tag: u16, msg: &Tmessage) -> io::Result<()> {
    let bytes = msg.encode(tag);
    w.write_all(&bytes)?;
    w.flush()
}

fn wrap_frame(msg_type: u8, tag: u16, payload: &[u8]) -> Vec<u8> {
    let size = (HEADER_SIZE + payload.len()) as u32;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(&size.to_le_bytes());
    out.push(msg_type);
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn put_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn put_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn put_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn put_str(buf: &mut Vec<u8>, s: &str) {
    let b = s.as_bytes();
    put_u16(buf, b.len() as u16);
    buf.extend_from_slice(b);
}

fn put_qid(buf: &mut Vec<u8>, q: &Qid) {
    buf.push(q.qtype);
    put_u32(buf, q.version);
    put_u64(buf, q.path);
}

pub struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn is_empty(&self) -> bool {
        self.pos >= self.buf.len()
    }

    pub fn get_u8(&mut self) -> Result<u8, String> {
        if self.pos >= self.buf.len() {
            return Err("unexpected end of buffer".to_string());
        }
        let v = self.buf[self.pos];
        self.pos += 1;
        Ok(v)
    }

    pub fn get_u16(&mut self) -> Result<u16, String> {
        let b = self.get_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub fn get_u32(&mut self) -> Result<u32, String> {
        let b = self.get_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn get_u64(&mut self) -> Result<u64, String> {
        let b = self.get_bytes(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    pub fn get_bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "length overflow".to_string())?;
        if end > self.buf.len() {
            return Err("unexpected end of buffer".to_string());
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub fn get_str(&mut self) -> Result<String, String> {
        let len = self.get_u16()? as usize;
        let bytes = self.get_bytes(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| "invalid utf-8 string".to_string())
    }

    pub fn get_qid(&mut self) -> Result<Qid, String> {
        let qtype = self.get_u8()?;
        let version = self.get_u32()?;
        let path = self.get_u64()?;
        Ok(Qid {
            qtype,
            version,
            path,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor as IoCursor;

    #[test]
    fn test_tmessage_roundtrip() {
        let sample_stat = Stat {
            stype: 0,
            dev: 1,
            qid: Qid::file(42, 3),
            mode: 0o644,
            atime: 100,
            mtime: 200,
            length: 1234,
            name: "hello.txt".to_string(),
            uid: "thin".to_string(),
            gid: "thin".to_string(),
            muid: "thin".to_string(),
        };

        let cases = vec![
            (
                NOTAG,
                Tmessage::Version {
                    msize: 8192,
                    version: NINEP_VERSION.to_string(),
                },
            ),
            (
                1,
                Tmessage::Auth {
                    afid: 10,
                    uname: "alice".to_string(),
                    aname: "".to_string(),
                },
            ),
            (
                2,
                Tmessage::Attach {
                    fid: 1,
                    afid: NOFID,
                    uname: "alice".to_string(),
                    aname: "/".to_string(),
                },
            ),
            (
                3,
                Tmessage::Walk {
                    fid: 1,
                    newfid: 2,
                    wnames: vec!["ctl".to_string(), "echo".to_string()],
                },
            ),
            (4, Tmessage::Open { fid: 2, mode: ORDWR }),
            (
                5,
                Tmessage::Create {
                    fid: 2,
                    name: "new.txt".to_string(),
                    perm: 0o644,
                    mode: OWRITE | OTRUNC,
                },
            ),
            (
                6,
                Tmessage::Read {
                    fid: 2,
                    offset: 128,
                    count: 512,
                },
            ),
            (
                7,
                Tmessage::Write {
                    fid: 2,
                    offset: 0,
                    data: b"hello 9p".to_vec(),
                },
            ),
            (8, Tmessage::Clunk { fid: 2 }),
            (9, Tmessage::Remove { fid: 2 }),
            (10, Tmessage::Stat { fid: 2 }),
            (
                11,
                Tmessage::Wstat {
                    fid: 2,
                    stat: sample_stat,
                },
            ),
            (12, Tmessage::Flush { oldtag: 7 }),
        ];

        for (tag, msg) in cases {
            let encoded = msg.encode(tag);
            let mut r = IoCursor::new(encoded);
            let (got_tag, got_msg) = read_tmessage(&mut r, MAX_MSIZE).unwrap().unwrap();
            assert_eq!(got_tag, tag);
            assert_eq!(got_msg, msg);
        }
    }

    #[test]
    fn test_rmessage_roundtrip() {
        let stat = Stat {
            stype: 0,
            dev: 0,
            qid: Qid::dir(1, 0),
            mode: DMDIR | 0o755,
            atime: 1,
            mtime: 2,
            length: 0,
            name: "ctl".to_string(),
            uid: "thin".to_string(),
            gid: "thin".to_string(),
            muid: "thin".to_string(),
        };
        let cases = vec![
            (
                NOTAG,
                Rmessage::Version {
                    msize: 8192,
                    version: NINEP_VERSION.to_string(),
                },
            ),
            (1, Rmessage::Attach { qid: Qid::dir(1, 0) }),
            (
                2,
                Rmessage::Error {
                    ename: "not found".to_string(),
                },
            ),
            (3, Rmessage::Flush),
            (
                4,
                Rmessage::Walk {
                    wqids: vec![Qid::dir(2, 0), Qid::file(3, 1)],
                },
            ),
            (
                5,
                Rmessage::Open {
                    qid: Qid::file(3, 1),
                    iounit: 4096,
                },
            ),
            (
                6,
                Rmessage::Read {
                    data: b"payload".to_vec(),
                },
            ),
            (7, Rmessage::Write { count: 7 }),
            (8, Rmessage::Clunk),
            (9, Rmessage::Remove),
            (10, Rmessage::Stat { stat }),
            (11, Rmessage::Wstat),
        ];

        for (tag, msg) in cases {
            let encoded = msg.encode(tag);
            let mut r = IoCursor::new(encoded);
            let (got_tag, got_msg) = read_rmessage(&mut r, MAX_MSIZE).unwrap();
            assert_eq!(got_tag, tag);
            assert_eq!(got_msg, msg);
        }
    }
}
