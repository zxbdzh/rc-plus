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

use crate::{host::PowerGrant, log, logon_handoff, logon_install, proto::{Msg, UnlockAccess}};

type Grant = dyn Fn() -> PowerGrant + Send + Sync;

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
    trusted: bool,
    expires: Instant,
}

#[derive(Default)]
pub(super) struct Session {
    viewer_unlock: bool,
    viewer_power: bool,
    initial_account: Option<String>,
    offered_account: Option<String>,
    offer: Option<Offer>,
    /// 上一次提交被拒或过期：下一个 tick 给同一锁屏账号补发新邀请。
    retry: Arc<AtomicBool>,
}

impl Session {
    pub(super) fn new(initial_account: Option<String>) -> Self {
        Self { initial_account, ..Self::default() }
    }

    fn access(&mut self, grant: PowerGrant, account: &str, label: impl FnOnce() -> Option<String>) -> UnlockAccess {
        // 首次检测消耗入场机会，补发、切换账号或进入桌面后再锁屏均不得触发自动解锁。
        let initial = self.initial_account.take().as_deref() == Some(account);
        if !grant.same_peer { return UnlockAccess::Unknown; }
        if grant.denied { return UnlockAccess::NotGranted; }
        if !grant.my_device { return UnlockAccess::Unknown; }
        let Some(name) = label().filter(|n| !n.trim().is_empty() && n.len() <= 200 && !n.chars().any(char::is_control)) else {
            return UnlockAccess::Unknown;
        };
        UnlockAccess::Trusted { name, initial }
    }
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

    pub(super) async fn refresh(&mut self, conn: &Connection, out: &UnboundedSender<Msg>, grant: &Grant) {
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
        if account.is_none() { self.initial_account = None; }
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
        let access = self.access(grant(), &account, || {
            let console = unsafe { windows::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId() };
            let name = crate::desktop::session_username(console)?;
            // 显示名只用于首次核对，重新检查读取期间没有切换账号。
            (logon_handoff::active_account().ok().as_ref() == Some(&account)).then_some(name)
        });
        let trusted = matches!(access, UnlockAccess::Trusted { .. });
        let msg = Msg::UnlockOffer {
            nonce: nonce.to_vec(),
            recipient: key.recipient(),
            account: account.as_bytes().to_vec(),
            binding: binding.to_vec(),
            access,
        };
        self.offered_account = Some(account.clone());
        self.offer = Some(Offer {
            nonce,
            binding,
            account,
            key,
            trusted,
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
        grant: Arc<Grant>,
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
                    let result = complete(offer, &conn, &enc, &ciphertext, &*grant);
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

fn complete(offer: Offer, conn: &Connection, enc: &[u8], ciphertext: &[u8], grant: &Grant) -> u8 {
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
    // 被控端按已认证的设备身份复核，不能信任主控端的本地标记，也不依赖电源开关。
    let current = grant();
    if !current.same_peer || (offer.trusted && !current.my_device) { return INVALID; }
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
                trusted: false,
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
    fn unlock_access_only_labels_trusted_peers_and_only_the_initial_locked_account_once() {
        let grant = |my_device, denied, same_peer| PowerGrant { enabled: false, my_device, denied, same_peer };
        let mut session = Session::new(Some("A".into()));
        let trusted = || grant(true, false, true);
        assert_eq!(session.access(trusted(), "A", || Some("user".into())), UnlockAccess::Trusted { name: "user".into(), initial: true });
        assert!(matches!(session.access(trusted(), "A", || Some("user".into())), UnlockAccess::Trusted { initial: false, .. }));
        assert_eq!(session.access(grant(false, true, true), "A", || panic!()), UnlockAccess::NotGranted);
        assert_eq!(session.access(grant(false, false, true), "A", || panic!()), UnlockAccess::Unknown);
        assert_eq!(session.access(grant(true, false, false), "A", || panic!()), UnlockAccess::Unknown);
        assert_eq!(session.access(trusted(), "A", || None), UnlockAccess::Unknown);
        let mut changed = Session::new(Some("A".into()));
        assert!(matches!(changed.access(trusted(), "B", || Some("other".into())), UnlockAccess::Trusted { initial: false, .. }));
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
