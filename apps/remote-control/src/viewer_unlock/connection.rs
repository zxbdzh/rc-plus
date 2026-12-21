use std::{path::{Path, PathBuf}, sync::{Arc, Mutex}, time::{Duration, Instant}};

use iroh::{EndpointId, endpoint::Connection};
use rc_proto::proto::Msg;
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use super::{accounts::Plan, flow::{self, Offer, ValidatedOffer}};
use crate::{i18n::tr, toolbar, window};

static ACTIVE: Mutex<Option<Arc<UnlockConnection>>> = Mutex::new(None);
static NOTICE: Mutex<Option<String>> = Mutex::new(None);

struct PendingOffer {
    validated: ValidatedOffer,
    nonce: Vec<u8>,
}

struct Submitted {
    offer: PendingOffer,
    plan: Plan,
    to_save: Option<Zeroizing<Vec<u8>>>,
    automatic: bool,
}

#[derive(Default)]
struct State {
    caps_sent: bool,
    supported: bool,
    locked: bool,
    desktop_locked: bool,
    hint_locked: bool,
    generation: u64,
    devices: Option<PathBuf>,
    initial: Option<Instant>,
    armed: bool,
    auto_in_flight: bool,
    verifying: bool,
    offer: Option<PendingOffer>,
    consumed_nonce: Option<Vec<u8>>,
    submitted: Option<Submitted>,
}

pub(crate) struct UnlockConnection {
    tx: mpsc::UnboundedSender<Msg>,
    peer: EndpointId,
    binding: Option<[u8; 32]>,
    read_only: bool,
    local_ready: bool,
    state: Mutex<State>,
}

impl State {
    fn disarm(&mut self) {
        self.initial = None;
        self.armed = false;
        self.auto_in_flight = false;
    }
    fn claim(&mut self, foreground: bool) -> bool {
        if !self.armed || self.offer.is_none() || !self.locked { return false; }
        self.armed = false;
        self.auto_in_flight = foreground && self.initial.is_some_and(|t| t.elapsed() < Duration::from_secs(15))
            && self.offer.as_ref().is_some_and(|p| matches!(p.validated.offer.access, crate::proto::UnlockAccess::Trusted { initial: true, .. }));
        self.auto_in_flight
    }
}

impl UnlockConnection {
    pub(crate) fn configure(&self, key: Option<&Path>, initial: Option<Instant>) {
        let mut state = self.state.lock().unwrap();
        state.devices = key.map(crate::store::devices_path);
        state.initial = initial;
    }

    pub(crate) fn new(conn: &Connection, read_only: bool) -> (Arc<Self>, mpsc::UnboundedReceiver<Msg>) {
        let mut binding = [0; 32];
        let binding = conn.export_keying_material(&mut binding, rc_unlock::SESSION_BINDING_LABEL, b"").ok().map(|()| binding);
        Self::with_binding(conn.remote_id(), binding, read_only, !read_only && super::local::available())
    }

    fn with_binding(peer: EndpointId, binding: Option<[u8; 32]>, read_only: bool, local_ready: bool) -> (Arc<Self>, mpsc::UnboundedReceiver<Msg>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Arc::new(Self { tx, peer, binding, read_only, local_ready, state: Mutex::new(State::default()) }), rx)
    }

    pub(crate) fn info(&self, supported: bool) {
        let mut state = self.state.lock().unwrap();
        let supported = supported && !self.read_only && self.binding.is_some() && self.local_ready;
        if supported && !state.caps_sent {
            state.caps_sent = self.tx.send(Msg::ViewerCaps { unlock: true, power: false }).is_ok();
        }
        state.supported = supported && state.caps_sent;
        if !state.supported {
            state.disarm();
            state.offer = None;
        }
        drop(state);
        toolbar::refresh();
    }

    pub(crate) fn offer(&self, offer: Offer) {
        let Some(binding) = self.binding else { return };
        let nonce = offer.nonce.clone();
        let Some(validated) = flow::validate_offer(self.peer, offer, &binding, self.read_only) else { return };
        if validated.offer.access == crate::proto::UnlockAccess::NotGranted {
            if super::forget_peer(self.peer, Some(&validated.offer.account)).is_err() {
                self.notice(tr("未获授权，清除本机解锁记录失败", "Access not granted. Could not clear local unlocks.").into());
            }
        }
        let mut state = self.state.lock().unwrap();
        if !state.supported || state.submitted.is_some() || state.consumed_nonce.as_ref() == Some(&nonce) { return; }
        // 核对过程中换了账号，保留新邀请供手动解锁，不把先前的授权套到新账号。
        if state.verifying || state.offer.as_ref().is_some_and(|old| old.nonce != nonce) {
            state.generation = state.generation.wrapping_add(1);
            state.disarm();
        }
        state.offer = Some(PendingOffer { validated, nonce });
        drop(state);
        toolbar::refresh();
    }

    pub(crate) fn locked(&self, locked: bool) { self.update_lock(locked, false); }

    pub(crate) fn hint(&self, locked: bool) { self.update_lock(locked, true); }

    fn update_lock(&self, locked: bool, hint: bool) {
        let mut state = self.state.lock().unwrap();
        if hint { state.hint_locked = locked; } else { state.desktop_locked = locked; }
        let was_locked = state.locked;
        state.locked = state.hint_locked || state.desktop_locked;
        // 桌面先于锁屏信号出现时也要撤回入场授权；普通的空提示不代表已经解锁。
        if !hint && !locked { state.disarm(); }
        if was_locked && !state.locked {
            state.disarm();
            state.offer = None;
            state.generation = state.generation.wrapping_add(1);
        }
        drop(state);
        toolbar::refresh();
    }

    pub(crate) fn disarm(&self) {
        self.state.lock().unwrap().disarm();
    }

    pub(crate) fn stream_ended(&self) {
        let mut state = self.state.lock().unwrap();
        state.disarm();
        state.supported = false;
        state.offer = None;
        state.submitted = None;
        drop(state);
        toolbar::refresh();
    }

    fn available(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.supported && state.locked && state.offer.is_some() && !state.verifying && state.submitted.is_none() && !self.tx.is_closed()
    }

    pub(crate) fn result(&self, nonce: Vec<u8>, status: u8) {
        let submitted = {
            let mut state = self.state.lock().unwrap();
            if !state.submitted.as_ref().is_some_and(|submitted| submitted.offer.nonce == nonce) { return; }
            state.submitted.take().unwrap()
        };
        let message = match submitted.plan.finish(status, submitted.to_save.as_deref().map(Vec::as_slice)) {
            Ok(flow::ResultMessage::Accepted) if submitted.automatic => return,
            Ok(flow::ResultMessage::Accepted) => tr("远端已接受解锁请求", "Remote unlock accepted").to_owned(),
            Ok(flow::ResultMessage::Rejected) => tr("Windows 拒绝登录，请核对密码；仍可手动解锁", "Windows rejected sign-in. Check the password and unlock manually.").to_owned(),
            Ok(flow::ResultMessage::Expired) => tr("解锁邀请已过期，请使用新邀请", "Unlock invitation expired. Use a new invitation.").to_owned(),
            Ok(flow::ResultMessage::Invalid) => tr("解锁请求无效，请重新连接", "Invalid unlock request. Reconnect and try again.").to_owned(),
            Ok(flow::ResultMessage::WindowsTimeout) => tr("Windows 未确认解锁，请检查远程画面", "Windows did not confirm unlock. Check the remote screen.").to_owned(),
            Ok(flow::ResultMessage::WindowsUnavailable) => tr("Windows 登录组件未就绪，请在远端显示登录界面后重试", "Windows sign-in is unavailable. Show the remote sign-in screen and retry.").to_owned(),
            Err(error) if status == 0 => format!("{}{error}", tr("已解锁，保存失败：", "Unlocked, but could not save: ")),
            Err(error) => format!("{}{error}", tr("解锁记录更新失败：", "Could not update unlock entry: ")),
        };
        self.notice(message);
    }

    fn notice(&self, message: String) {
        if ACTIVE.lock().unwrap().as_deref().is_some_and(|active| std::ptr::eq(active, self)) {
            *NOTICE.lock().unwrap() = Some(message);
            toolbar::refresh();
        }
    }
}

pub(crate) fn set_active(connection: Option<Arc<UnlockConnection>>) {
    let mut active = ACTIVE.lock().unwrap();
    if let Some(old) = active.take() { old.stream_ended(); }
    *active = connection;
    *NOTICE.lock().unwrap() = None;
    drop(active);
    toolbar::refresh();
}

pub(crate) fn is_available() -> bool {
    window::input() && !window::is_closed() && ACTIVE.lock().unwrap().as_ref().is_some_and(|connection| connection.available())
}

pub(crate) fn take_notice() -> Option<String> { NOTICE.lock().unwrap().take() }

fn foreground() -> bool {
    let hwnd = window::this_window();
    hwnd != 0 && !window::boss_hidden() && !window::is_closed() && window::input()
        && unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as isize } == hwnd
        && crate::desktop::session_locked(false) == Some(false)
}

pub(crate) fn arm() {
    if let Some(c) = ACTIVE.lock().unwrap().as_ref() {
        let mut state = c.state.lock().unwrap();
        if state.initial.is_some() && foreground() { state.armed = true; } else { state.disarm(); }
    }
    toolbar::refresh();
}
pub(crate) fn disarm() {
    if let Some(c) = ACTIVE.lock().unwrap().as_ref() { c.disarm(); }
}

pub(crate) fn try_auto() { begin(true); }
pub(crate) fn start() { begin(false); }

fn listed(path: Option<&Path>, peer: EndpointId) -> bool {
    path.and_then(|p| crate::store::Store::load(p).ok()).is_some_and(|s| s.get(&peer).is_some())
}

fn begin(automatic: bool) {
    let Some(connection) = ACTIVE.lock().unwrap().clone() else { return };
    if !window::input() || window::is_closed() { return; }
    let (offer, generation, path) = {
        let mut state = connection.state.lock().unwrap();
        if !state.supported || !state.locked || state.verifying || state.submitted.is_some() || connection.tx.is_closed() { return; }
        if automatic {
            if !state.armed || !state.claim(foreground()) { return; }
        } else { state.disarm(); }
        let Some(offer) = state.offer.take() else { return };
        state.verifying = true;
        (offer, state.generation, state.devices.clone())
    };
    toolbar::refresh();
    let owner = window::this_window();
    std::thread::spawn(move || {
        let paired = listed(path.as_deref(), connection.peer);
        let result = super::local::authorize(owner, &offer.validated, paired, automatic);
        let active = ACTIVE.lock().unwrap();
        if !active.as_ref().is_some_and(|current| Arc::ptr_eq(current, &connection)) { return; }
        let mut state = connection.state.lock().unwrap();
        state.verifying = false;
        let permitted = !automatic || (state.auto_in_flight && foreground() && state.initial.is_some_and(|t| t.elapsed() < Duration::from_secs(15)));
        state.disarm();
        if !state.supported || !state.locked || state.generation != generation || connection.tx.is_closed() { return; }
        let send = result.and_then(|choice| {
            let Some((secret, plan)) = choice else { return Ok(None) };
            if !permitted || (plan.label.is_some() && !listed(path.as_deref(), connection.peer)) { return Ok(None); }
            let message = offer.validated.clone().submit(secret.clone())?;
            plan.checked(|| {
                if automatic && !foreground() { return Ok(false); }
                Ok(connection.tx.send(message).is_ok())
            }).map(|sent| sent.then(|| {
                let to_save = (plan.remember && !automatic).then_some(secret);
                (plan, to_save)
            }))
        });
        match send {
            Ok(Some((plan, to_save))) => {
                let nonce = offer.nonce.clone();
                state.consumed_nonce = Some(nonce.clone());
                state.submitted = Some(Submitted { offer, plan, to_save, automatic });
                let weak = Arc::downgrade(&connection);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(15));
                    let Some(c) = weak.upgrade() else { return };
                    let mut state = c.state.lock().unwrap();
                    if state.submitted.as_ref().is_some_and(|s| s.offer.nonce == nonce) {
                        state.submitted = None;
                        drop(state);
                        c.notice(tr("未收到解锁结果，请先查看远程画面，仍锁屏可重新连接", "No reply. Check the remote screen before reconnecting.").into());
                    }
                });
            }
            other => {
                state.offer = Some(offer);
                if let Err(error) = other { *NOTICE.lock().unwrap() = Some(format!("{}{error}", tr("解锁未发送：", "Unlock not sent: "))); }
            }
        }
        drop(state);
        drop(active);
        toolbar::refresh();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlock_unavailable_local_verification_never_advertises() {
        let (connection, mut rx) = UnlockConnection::with_binding(iroh::SecretKey::generate().public(), Some([3; 32]), false, false);
        connection.info(true);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn unlock_desktop_and_hint_lock_signals_do_not_clear_each_other() {
        let (connection, _rx) = connection(false);
        connection.info(true);
        connection.locked(true);
        connection.offer(offer(3));
        connection.hint(false);
        assert!(connection.available());
        connection.locked(false);
        assert!(!connection.available());
    }

    #[test]
    fn unlock_pause_or_visible_desktop_disarms_even_before_lobby_ready() {
        for paused in [false, true] {
            let (c, _rx) = connection(false);
            c.configure(None, Some(Instant::now()));
            c.info(true);
            if paused { c.disarm(); } else { c.locked(false); }
            c.locked(true);
            let mut incoming = offer(3);
            incoming.access = crate::proto::UnlockAccess::Trusted { name: "account".into(), initial: true };
            c.offer(incoming);
            assert!(c.available());
            assert!(c.state.lock().unwrap().initial.is_none());
        }
    }

    #[test]
    fn unlock_claim_is_only_for_the_foreground_initial_offer_once() {
        for (initial, foreground, expired, expected) in [
            (true, true, false, true), (true, false, false, false),
            (false, true, false, false), (true, true, true, false),
        ] {
            let (c, _rx) = connection(false);
            c.info(true);
            c.locked(true);
            let mut o = offer(3);
            o.access = crate::proto::UnlockAccess::Trusted { name: "account".into(), initial };
            c.offer(o);
            let mut state = c.state.lock().unwrap();
            state.initial = Some(Instant::now() - Duration::from_secs(if expired { 16 } else { 0 }));
            assert!(!state.claim(true));
            state.armed = true;
            assert_eq!(state.claim(foreground), expected);
            assert!(!state.claim(true));
            state.disarm();
            assert!(!state.auto_in_flight);
        }
    }

    #[test]
    fn unlock_account_change_cancels_verification_and_preserves_new_manual_offer() {
        let (c, _rx) = connection(false);
        c.info(true);
        c.locked(true);
        c.state.lock().unwrap().verifying = true;
        let mut switched = offer(3);
        switched.account = vec![9];
        c.offer(switched);
        let state = c.state.lock().unwrap();
        assert_eq!(state.generation, 1);
        assert_eq!(state.offer.as_ref().unwrap().validated.offer.account, [9]);
    }
    fn connection(read_only: bool) -> (Arc<UnlockConnection>, mpsc::UnboundedReceiver<Msg>) {
        UnlockConnection::with_binding(iroh::SecretKey::generate().public(), Some([3; 32]), read_only, true)
    }
    fn offer(binding: u8) -> Offer { Offer { nonce: vec![1; 32], recipient: vec![2; 32], account: vec![5], binding: vec![binding; 32], access: crate::proto::UnlockAccess::Unknown } }

    #[test]
    fn unlock_caps_sent_once_per_control_stream() {
        let (connection, mut rx) = connection(false);
        connection.info(false);
        assert!(rx.try_recv().is_err());
        connection.info(true);
        assert!(matches!(rx.try_recv(), Ok(Msg::ViewerCaps { unlock: true, power: false })));
        connection.info(false);
        connection.info(true);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn unlock_entry_requires_supported_locked_and_unconsumed_valid_offer() {
        let (connection, _rx) = connection(false);
        connection.info(true);
        connection.locked(true);
        assert!(!connection.available());
        connection.offer(offer(4));
        assert!(!connection.available());
        connection.offer(offer(3));
        assert!(connection.available());
        connection.state.lock().unwrap().offer.take();
        assert!(!connection.available());
        connection.offer(offer(3));
        connection.stream_ended();
        assert!(!connection.available());
    }

    #[test]
    fn unlock_read_only_never_advertises_or_accepts_offers() {
        let (connection, mut rx) = connection(true);
        connection.info(true);
        connection.locked(true);
        connection.offer(offer(3));
        assert!(rx.try_recv().is_err());
        assert!(!connection.available());
    }
}
