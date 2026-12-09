use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;

use crate::proto::constants::*;

pub const THINS_TAKEOVER_DENY: u16 = 0;
pub const THINS_TAKEOVER_SAME_IP: u16 = 1;
pub const THINS_TAKEOVER_ON_IDLE: u16 = 2;

#[derive(Debug, Clone)]
pub struct PolicyConfig {
    pub allowed_ips: HashSet<Ipv4Addr>,
    pub enforce_allowlist: bool,
    pub max_sessions: usize,
    pub max_tabs_per_session: usize,
    pub max_elems_per_tab: usize,
    pub max_open_files_per_session: usize,
    pub max_open_sockets_per_session: usize,
    pub session_idle_timeout_ms: u64,
    pub takeover_policy: u16,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            allowed_ips: HashSet::new(),
            enforce_allowlist: true,
            max_sessions: 32,
            max_tabs_per_session: 16,
            max_elems_per_tab: 128,
            max_open_files_per_session: 16,
            max_open_sockets_per_session: 16,
            session_idle_timeout_ms: 60_000,
            takeover_policy: THINS_TAKEOVER_SAME_IP,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionLease {
    pub owner_ip: Ipv4Addr,
    pub reply_port: u16,
    pub last_seen_ms: u64,
    pub allow_takeover: bool,
}

pub struct PolicyGuard {
    pub config: PolicyConfig,
    leases: HashMap<u16, SessionLease>,
}

impl PolicyGuard {
    pub fn new(config: PolicyConfig) -> Self {
        Self {
            config,
            leases: HashMap::new(),
        }
    }

    pub fn allow_ip(&mut self, ip: Ipv4Addr) {
        self.config.allowed_ips.insert(ip);
    }

    pub fn check_ip(&self, ip: Ipv4Addr) -> Result<(), u16> {
        if !self.config.enforce_allowlist || self.config.allowed_ips.contains(&ip) {
            Ok(())
        } else {
            Err(THINS_ERR_UNAPPROVED_IP)
        }
    }

    pub fn prune_expired(&mut self, now_ms: u64) -> Vec<u16> {
        let timeout = self.config.session_idle_timeout_ms;
        let expired: Vec<u16> = self
            .leases
            .iter()
            .filter_map(|(&sid, lease)| {
                if now_ms.saturating_sub(lease.last_seen_ms) > timeout {
                    Some(sid)
                } else {
                    None
                }
            })
            .collect();

        for sid in &expired {
            self.leases.remove(sid);
        }
        expired
    }

    pub fn open_or_claim_session(
        &mut self,
        ip: Ipv4Addr,
        reply_port: u16,
        session_id: u16,
        session_flags: u16,
        now_ms: u64,
    ) -> Result<(), u16> {
        self.check_ip(ip)?;
        if session_id == 0 {
            return Err(THINS_ERR_BAD_ID);
        }

        self.prune_expired(now_ms);

        let client_allows_takeover = (session_flags & (1 << 0)) != 0;

        if let Some(existing) = self.leases.get(&session_id).cloned() {
            let idle =
                now_ms.saturating_sub(existing.last_seen_ms) > self.config.session_idle_timeout_ms;
            let same_ip = existing.owner_ip == ip;
            let can_take = idle
                || existing.allow_takeover
                || client_allows_takeover
                || (same_ip && self.config.takeover_policy == THINS_TAKEOVER_SAME_IP);

            if !can_take && self.config.takeover_policy == THINS_TAKEOVER_DENY {
                return Err(THINS_ERR_SESSION_BUSY);
            }
            if !can_take && !same_ip {
                return Err(THINS_ERR_SESSION_BUSY);
            }

            self.leases.insert(
                session_id,
                SessionLease {
                    owner_ip: ip,
                    reply_port,
                    last_seen_ms: now_ms,
                    allow_takeover: client_allows_takeover,
                },
            );
            return Ok(());
        }

        if self.leases.len() >= self.config.max_sessions {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }

        self.leases.insert(
            session_id,
            SessionLease {
                owner_ip: ip,
                reply_port,
                last_seen_ms: now_ms,
                allow_takeover: client_allows_takeover,
            },
        );
        Ok(())
    }

    pub fn touch_and_verify_session(
        &mut self,
        ip: Ipv4Addr,
        reply_port: u16,
        session_id: u16,
        now_ms: u64,
    ) -> Result<(), u16> {
        self.check_ip(ip)?;
        self.prune_expired(now_ms);

        let lease = self
            .leases
            .get_mut(&session_id)
            .ok_or(THINS_ERR_NO_SESSION)?;

        if lease.owner_ip != ip && !lease.allow_takeover {
            return Err(THINS_ERR_SESSION_BUSY);
        }

        lease.last_seen_ms = now_ms;
        if reply_port != 0 {
            lease.reply_port = reply_port;
        }
        Ok(())
    }

    pub fn close_session(
        &mut self,
        ip: Ipv4Addr,
        reply_port: u16,
        session_id: u16,
        now_ms: u64,
    ) -> Result<(), u16> {
        self.touch_and_verify_session(ip, reply_port, session_id, now_ms)?;
        self.leases.remove(&session_id);
        Ok(())
    }

    pub fn check_tab_count(&self, current_tabs: usize) -> Result<(), u16> {
        if current_tabs >= self.config.max_tabs_per_session {
            Err(THINS_ERR_QUOTA_EXCEEDED)
        } else {
            Ok(())
        }
    }

    pub fn check_elem_count(&self, current_elems: usize, adding: usize) -> Result<(), u16> {
        if current_elems.saturating_add(adding) > self.config.max_elems_per_tab {
            Err(THINS_ERR_QUOTA_EXCEEDED)
        } else {
            Ok(())
        }
    }

    pub fn check_open_file_count(&self, current_files: usize) -> Result<(), u16> {
        if current_files >= self.config.max_open_files_per_session {
            Err(THINS_ERR_QUOTA_EXCEEDED)
        } else {
            Ok(())
        }
    }
}
