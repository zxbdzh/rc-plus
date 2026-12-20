//! One live unlock offer per locked account and desktop connection; a refused submit re-issues it.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

use anyhow::Result;
use iroh::endpoint::Connection;
use rc_logon::handoff::{SignInResult, TTL_MS};
use rc_unlock::{OFFER_TTL, ReceiverKey, SESSION_BINDING_LABEL, transcript};
use tokio::sync::mpsc::UnboundedSender;

use crate::{log, logon_handoff, logon_install, proto::Msg};

const ACCEPTED: u8 = 0;
const REJECTED: u8 = 1;
const EXPIRED: u8 = 2;
const INVALID: u8 = 3;
const WINDOWS_TIMEOUT: u8 = 4;
const WINDOWS_UNAVAILABLE: u8 = 5;

pub(super) fn supported(service: bool, read_only: bool, conn: &Connection) -> bool {
    service && !read_only && authorized(conn)
}

fn authorized(conn: &Connection) -> bool {
    logon_handoff::authorized(conn.remote_id())
        && crate::desktop::enabled()
        && crate::install::current_process_is_system()
        && logon_install::installed()
}

fn eligible_account(
    authorized: bool,
    viewer_unlock: bool,
    locked_account: impl FnOnce() -> Option<String>,
) -> Option<String> {
    if authorized && viewer_unlock {
        locked_account()
    } else {
        None
    }
}

fn binding(conn: &Connection) -> Result<[u8; 32]> {
    let mut bytes = [0; 32];
    conn.export_keying_material(&mut bytes, SESSION_BINDING_LABEL, b"")
        .map_err(|_| anyhow::anyhow!("unlock session binding unavailable"))?;
    Ok(bytes)
}

struct Offer {
    nonce: [u8; 32],
    binding: [u8; 32],
    account: String,
    key: ReceiverKey,
    expires: Instant,
}

#[derive(Default)]
pub(super) struct Session {
    viewer_unlock: bool,
    viewer_power: bool,
    offered_account: Option<String>,
    offer: Option<Offer>,
    /// 上一次提交被拒或过期：下一个 tick 给同一锁屏账号补发新邀请。
    retry: Arc<AtomicBool>,
}

impl Session {
    pub(super) fn add_caps(&mut self, unlock: bool, power: bool) {
        self.viewer_unlock |= unlock;
        self.viewer_power |= power;
    }

    pub(super) fn viewer_unlock(&self) -> bool {
        self.viewer_unlock
    }

    /// 账号没变且没有待补发的失败提交时，不重复发邀请。
    fn wants_offer(&self, account: &Option<String>) -> bool {
        self.retry.swap(false, Ordering::Acquire) || *account != self.offered_account
    }

    pub(super) async fn refresh(&mut self, conn: &Connection, out: &UnboundedSender<Msg>) {
        let viewer_unlock = self.viewer_unlock;
        let c = conn.clone();
        let account = tokio::task::spawn_blocking(move || {
            eligible_account(authorized(&c), viewer_unlock, || {
                logon_handoff::active_account().ok()
            })
        })
        .await
        .ok()
        .flatten();
        if !self.wants_offer(&account) {
            return;
        }
        self.offer = None;
        self.offered_account = None;
        let Some(account) = account else {
            return;
        };
        let mut nonce = [0; 32];
        let Ok(binding) = binding(conn) else {
            return;
        };
        if getrandom::fill(&mut nonce).is_err() || nonce == [0; 32] {
            return;
        }
        let key = ReceiverKey::generate();
        let msg = Msg::UnlockOffer {
            nonce: nonce.to_vec(),
            recipient: key.recipient(),
            account: account.as_bytes().to_vec(),
            binding: binding.to_vec(),
        };
        self.offered_account = Some(account.clone());
        self.offer = Some(Offer {
            nonce,
            binding,
            account,
            key,
            expires: Instant::now() + OFFER_TTL,
        });
        let _ = out.send(msg);
        log!("Windows unlock offer sent to {}", conn.remote_id());
    }

    fn take_offer(
        &mut self,
        nonce: &[u8],
        current_binding: [u8; 32],
        now: Instant,
    ) -> Result<Offer, u8> {
        if self.offer.as_ref().is_none_or(|offer| offer.nonce != nonce) {
            return Err(INVALID);
        }
        let offer = self.offer.take().unwrap();
        if now >= offer.expires {
            return Err(EXPIRED);
        }
        if current_binding != offer.binding {
            return Err(INVALID);
        }
        Ok(offer)
    }

    pub(super) fn submit(
        &mut self,
        conn: &Connection,
        out: &UnboundedSender<Msg>,
        nonce: Vec<u8>,
        enc: Vec<u8>,
        ciphertext: Vec<u8>,
    ) {
        if !self.viewer_unlock || nonce.len() != 32 {
            return;
        }
        let check = binding(conn)
            .map_err(|_| INVALID)
            .and_then(|binding| self.take_offer(&nonce, binding, Instant::now()));
        let conn = conn.clone();
        let out = out.clone();
        match check {
            Ok(offer) => {
                let retry = self.retry.clone();
                tokio::task::spawn_blocking(move || {
                    let result = complete(offer, &conn, &enc, &ciphertext);
                    // 先排入本次结果，避免下一次邀请被仍在等待的主控端丢弃。
                    reply(&conn, &out, nonce, result);
                    if result != ACCEPTED {
                        retry.store(true, Ordering::Release);
                    }
                });
            }
            Err(EXPIRED) => {
                reply(&conn, &out, nonce, EXPIRED);
                self.retry.store(true, Ordering::Release);
            }
            Err(status) => reply(&conn, &out, nonce, status),
        }
    }
}

fn complete(offer: Offer, conn: &Connection, enc: &[u8], ciphertext: &[u8]) -> u8 {
    if conn.close_reason().is_some() || !authorized(conn) {
        return INVALID;
    }
    if logon_handoff::active_account().ok().as_deref() != Some(&offer.account) {
        return INVALID;
    }
    if Instant::now() >= offer.expires {
        return EXPIRED;
    }
    let transcript = transcript(
        &offer.nonce,
        &offer.key.recipient(),
        offer.account.as_bytes(),
        &offer.binding,
    );
    let Ok(secret) = offer.key.open(&transcript, enc, ciphertext) else {
        return INVALID;
    };
    if conn.close_reason().is_some() || !authorized(conn) {
        return INVALID;
    }
    // LogonUI 仍只有 10 秒应答窗口；邀请在手机上停留多久都不延长这一步。
    let deadline = offer.expires.min(Instant::now() + Duration::from_millis(TTL_MS));
    let pending = logon_handoff::publish(&offer.account, offer.nonce, &secret, deadline);
    drop(secret);
    match pending {
        Ok(pending) => match logon_handoff::wait_result(pending, &offer.account, deadline, || {
            conn.close_reason().is_some()
        }) {
            Some(SignInResult::Accepted) => ACCEPTED,
            Some(SignInResult::Rejected) => REJECTED,
            Some(SignInResult::Unavailable) => WINDOWS_UNAVAILABLE,
            None => WINDOWS_TIMEOUT,
        },
        Err(_) if Instant::now() >= offer.expires => EXPIRED,
        Err(e) => {
            log!("Windows credential handoff unavailable: {e:#}");
            WINDOWS_UNAVAILABLE
        }
    }
}

fn reply(conn: &Connection, out: &UnboundedSender<Msg>, nonce: Vec<u8>, status: u8) {
    if conn.close_reason().is_none() {
        log!("Windows unlock result for {}: {status}", conn.remote_id());
        let _ = out.send(Msg::UnlockResult { nonce, status });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered(now: Instant) -> Session {
        Session {
            offer: Some(Offer {
                nonce: [1; 32],
                binding: [2; 32],
                account: "S-1-5-21-1-2-3-1001".into(),
                key: ReceiverKey::generate(),
                expires: now + OFFER_TTL,
            }),
            ..Session::default()
        }
    }

    #[test]
    fn offer_requires_authority_viewer_support_and_locked_account() {
        for authorized in [false, true] {
            for viewer_unlock in [false, true] {
                for locked in [false, true] {
                    let account = eligible_account(authorized, viewer_unlock, || {
                        assert!(authorized && viewer_unlock);
                        locked.then(|| "account".to_owned())
                    });
                    assert_eq!(
                        account.as_deref(),
                        (authorized && viewer_unlock && locked).then_some("account")
                    );
                }
            }
        }
    }

    #[test]
    fn viewer_caps_merge_across_messages() {
        for first_unlock in [false, true] {
            let mut session = Session::default();
            session.add_caps(first_unlock, !first_unlock);
            session.add_caps(!first_unlock, first_unlock);
            session.add_caps(false, false);
            assert!(session.viewer_unlock() && session.viewer_power);
        }
    }

    #[test]
    fn matching_nonce_is_consumed_once() {
        let now = Instant::now();
        let mut session = offered(now);
        assert_eq!(
            session.take_offer(&[3; 32], [2; 32], now).err(),
            Some(INVALID)
        );
        assert!(session.take_offer(&[1; 32], [2; 32], now).is_ok());
        assert_eq!(
            session.take_offer(&[1; 32], [2; 32], now).err(),
            Some(INVALID)
        );
    }

    #[test]
    fn expired_offer_is_consumed_at_deadline() {
        let now = Instant::now();
        let mut session = offered(now);
        assert_eq!(
            session.take_offer(&[1; 32], [2; 32], now + OFFER_TTL).err(),
            Some(EXPIRED)
        );
        assert!(session.offer.is_none());
    }

    #[test]
    fn changed_connection_binding_consumes_offer() {
        let now = Instant::now();
        let mut session = offered(now);
        assert_eq!(
            session.take_offer(&[1; 32], [3; 32], now).err(),
            Some(INVALID)
        );
        assert!(session.offer.is_none());
    }

    #[test]
    fn refused_submit_reopens_the_offer_for_the_same_account() {
        let mut session = offered(Instant::now());
        session.offered_account = Some("S-1-5-21-1-2-3-1001".into());
        let account = Some("S-1-5-21-1-2-3-1001".to_owned());
        assert!(!session.wants_offer(&account));
        session.retry.store(true, Ordering::Relaxed);
        assert!(session.wants_offer(&account));
        assert!(!session.wants_offer(&account));
        assert!(session.wants_offer(&None));
    }
}
