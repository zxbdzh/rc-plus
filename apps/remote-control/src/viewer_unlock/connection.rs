use std::sync::{Arc, Mutex};

use iroh::{EndpointId, endpoint::Connection};
use rc_proto::proto::Msg;
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use super::{credentials::SystemCredentials, flow::{self, Offer, ValidatedOffer}};
use crate::{i18n::tr, toolbar, window};

static ACTIVE: Mutex<Option<Arc<UnlockConnection>>> = Mutex::new(None);
static NOTICE: Mutex<Option<String>> = Mutex::new(None);

struct PendingOffer {
    validated: ValidatedOffer,
    nonce: Vec<u8>,
    account: Vec<u8>,
}

struct Submitted {
    offer: PendingOffer,
    password: Zeroizing<Vec<u8>>,
    save: bool,
}

#[derive(Default)]
struct State {
    caps_sent: bool,
    supported: bool,
    locked: bool,
    desktop_locked: bool,
    hint_locked: bool,
    generation: u64,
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

impl UnlockConnection {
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
        if !state.supported { state.offer = None; }
        drop(state);
        toolbar::refresh();
    }

    pub(crate) fn offer(&self, offer: Offer) {
        let Some(binding) = self.binding else { return };
        let nonce = offer.nonce.clone();
        let account = offer.account.clone();
        let Some(validated) = flow::validate_offer(self.peer, offer, &binding, self.read_only) else { return };
        let mut state = self.state.lock().unwrap();
        if !state.supported || state.verifying || state.submitted.is_some() || state.consumed_nonce.as_ref() == Some(&nonce) { return; }
        state.offer = Some(PendingOffer { validated, nonce, account });
        drop(state);
        toolbar::refresh();
    }

    pub(crate) fn locked(&self, locked: bool) { self.update_lock(locked, false); }

    pub(crate) fn hint(&self, locked: bool) { self.update_lock(locked, true); }

    fn update_lock(&self, locked: bool, hint: bool) {
        let mut state = self.state.lock().unwrap();
        if hint { state.hint_locked = locked; } else { state.desktop_locked = locked; }
        state.locked = state.hint_locked || state.desktop_locked;
        if !state.locked { state.offer = None; state.generation = state.generation.wrapping_add(1); }
        drop(state);
        toolbar::refresh();
    }

    pub(crate) fn stream_ended(&self) {
        let mut state = self.state.lock().unwrap();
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
        let message = match flow::handle_result(self.peer, &submitted.offer.account, status, &SystemCredentials) {
            Ok(flow::ResultMessage::Accepted) => {
                if submitted.save {
                    if let Err(error) = submitted.offer.validated.persist_after_accept(&SystemCredentials, &submitted.password) {
                        self.notice(format!("{}{error}", tr("已解锁，但保存密码失败：", "Unlocked, but could not save password: ")));
                        return;
                    }
                }
                tr("远端已接受解锁请求", "Remote unlock accepted").to_owned()
            }
            Ok(flow::ResultMessage::Rejected) => tr("密码被拒绝，已删除保存的密码；远程会话仍可使用", "Password rejected; saved password removed. Remote session remains open.").to_owned(),
            Ok(flow::ResultMessage::Expired) => tr("解锁邀请已过期，请使用新邀请", "Unlock invitation expired. Use a new invitation.").to_owned(),
            Ok(flow::ResultMessage::Invalid) => tr("解锁请求无效，请重新连接", "Invalid unlock request. Reconnect and try again.").to_owned(),
            Ok(flow::ResultMessage::WindowsTimeout) => tr("Windows 未确认解锁，请检查远程画面", "Windows did not confirm unlock. Check the remote screen.").to_owned(),
            Ok(flow::ResultMessage::WindowsUnavailable) => tr("Windows 登录组件未就绪，请在远端显示登录界面后重试", "Windows sign-in is unavailable. Show the remote sign-in screen and retry.").to_owned(),
            Err(error) => format!("{}{error}", tr("解锁失败：", "Unlock failed: ")),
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

pub(crate) fn start() {
    let Some(connection) = ACTIVE.lock().unwrap().clone() else { return };
    if !is_available() { return; }
    let (offer, generation) = {
        let mut state = connection.state.lock().unwrap();
        if !state.supported || !state.locked || state.verifying || state.submitted.is_some() { return; }
        let Some(offer) = state.offer.take() else { return };
        state.verifying = true;
        (offer, state.generation)
    };
    toolbar::refresh();
    let owner = window::this_window();
    // Local UI and verification return through a channel, never block the toolbar callback.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = super::local::authorize(owner, &offer.validated);
        let _ = tx.send((offer, result));
    });
    std::thread::spawn(move || {
        let result = rx.recv();
        let active = ACTIVE.lock().unwrap();
        if !active.as_ref().is_some_and(|current| Arc::ptr_eq(current, &connection)) { return; }
        let mut state = connection.state.lock().unwrap();
        state.verifying = false;
        if !state.supported || !state.locked || state.generation != generation || connection.tx.is_closed() { return; }
        match result {
            Ok((offer, Ok(Some((password, save))))) => {
                match offer.validated.clone().submit(password.clone()) {
                    Ok(message) => {
                        if connection.tx.send(message).is_ok() {
                            state.consumed_nonce = Some(offer.nonce.clone());
                            state.submitted = Some(Submitted { offer, password, save });
                        }
                    }
                    Err(error) => { *NOTICE.lock().unwrap() = Some(format!("{}{error}", tr("解锁失败：", "Unlock failed: "))); }
                }
            }
            Ok((offer, Ok(None))) => { state.offer = Some(offer); }
            Ok((offer, Err(error))) => {
                // 本机验证失败没有发送请求，允许用户在仍有效的同一会话中手动重试。
                state.offer = Some(offer);
                *NOTICE.lock().unwrap() = Some(format!("{}{error}", tr("本机验证失败：", "Local verification failed: ")));
            }
            Err(_) => { *NOTICE.lock().unwrap() = Some(tr("本机验证未完成", "Local verification did not complete").into()); }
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
