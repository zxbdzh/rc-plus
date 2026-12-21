use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PowerAction {
    Shutdown,
    Restart,
}

impl PowerAction {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Shutdown => tr("关机", "Shut down"),
            Self::Restart => tr("重启", "Restart"),
        }
    }

    // 仅用于大厅到本机会话窗口的弹窗请求，与网络电源指令分开。
    #[cfg(windows)]
    pub(crate) fn prompt_byte(self) -> u8 {
        match self { Self::Shutdown => b'S', Self::Restart => b'R' }
    }

    #[cfg(windows)]
    fn from_prompt_byte(byte: u8) -> Option<Self> {
        match byte { b'S' => Some(Self::Shutdown), b'R' => Some(Self::Restart), _ => None }
    }

    pub(crate) fn prompt(self) -> String {
        let name = window::name();
        match self {
            Self::Shutdown if is_en() => format!("Shut down the remote computer ({name})?"),
            Self::Restart if is_en() => format!("Restart the remote computer ({name})?"),
            Self::Shutdown => format!("确定关闭远程电脑（{name}）吗？"),
            Self::Restart => format!("确定重启远程电脑（{name}）吗？"),
        }
    }
}

static ACTIVE: Mutex<Option<Arc<PowerConnection>>> = Mutex::new(None);
static DENIAL: Mutex<Option<String>> = Mutex::new(None);

/// This queue belongs to one control stream and is dropped when it is replaced.
pub(super) struct PowerConnection {
    tx: mpsc::UnboundedSender<Msg>,
    supported: AtomicBool,
    paused: AtomicBool,
    pending: Mutex<Option<u32>>,
}

impl PowerConnection {
    pub(super) fn new() -> (Arc<Self>, mpsc::UnboundedReceiver<Msg>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Arc::new(Self {
            tx, supported: AtomicBool::new(false), paused: AtomicBool::new(false), pending: Mutex::new(None),
        }), rx)
    }

    pub(super) fn pause(&self, on: bool) {
        self.paused.store(on, Ordering::Release);
        toolbar::refresh();
    }

    fn ready(&self) -> bool {
        self.supported.load(Ordering::Acquire) && !self.paused.load(Ordering::Acquire) && !self.tx.is_closed()
    }

    pub(super) fn stream_ended(&self) {
        self.supported.store(false, Ordering::Release);
        toolbar::refresh();
    }

    pub(super) fn info(&self, supported: bool, caps_sent: &mut bool) {
        if supported && !*caps_sent {
            *caps_sent = self.tx.send(Msg::ViewerCaps { unlock: false, power: true }).is_ok();
        }
        self.supported.store(supported && *caps_sent, Ordering::Release);
    }

    pub(super) fn reply(&self, request_id: u32, accepted: bool, reason: String) {
        let mut pending = self.pending.lock().unwrap();
        if *pending != Some(request_id) || accepted { return; }
        *pending = None;
        drop(pending);
        let active = ACTIVE.lock().unwrap();
        if active.as_deref().is_some_and(|active| std::ptr::eq(active, self)) {
            *DENIAL.lock().unwrap() = Some(reason);
            drop(active);
            toolbar::refresh();
        }
    }
}

pub(super) fn set_active(connection: Option<Arc<PowerConnection>>) {
    let mut active = ACTIVE.lock().unwrap();
    *active = connection;
    *DENIAL.lock().unwrap() = None;
    drop(active);
    toolbar::refresh();
}

pub(crate) fn is_supported() -> bool {
    active().is_some()
}

fn active() -> Option<Arc<PowerConnection>> {
    if !window::input() || window::is_closed() { return None; }
    ACTIVE.lock().unwrap().as_ref().filter(|conn| conn.ready()).cloned()
}

pub(crate) fn take_denial() -> Option<String> {
    DENIAL.lock().unwrap().take()
}

#[cfg(windows)]
static LOBBY_PROMPT: Mutex<Option<(PowerAction, Option<Arc<PowerConnection>>)>> = Mutex::new(None);

#[cfg(windows)]
pub(super) fn listen_to_lobby() -> std::io::Result<()> {
    use std::io::Read;
    std::thread::Builder::new().name("power-prompt".into()).spawn(|| {
        let mut input = std::io::stdin().lock();
        status("power_ready");
        let mut byte = [0];
        while input.read_exact(&mut byte).is_ok() {
            if byte[0] == b'U' {
                crate::viewer_unlock::arm();
                continue;
            }
            let Some(action) = PowerAction::from_prompt_byte(byte[0]) else { break };
            let mut slot = LOBBY_PROMPT.lock().unwrap();
            if slot.is_none() {
                *slot = Some((action, active()));
                drop(slot);
                toolbar::refresh();
            }
        }
    })?;
    Ok(())
}

#[cfg(windows)]
pub(crate) fn handle_lobby_prompt(dialog: impl FnOnce(PowerAction) -> bool) {
    let request = LOBBY_PROMPT.lock().unwrap().take();
    let Some((action, before)) = request else { return };
    if !window::is_closed() && !window::boss_hidden() {
        if let Some(before) = before {
            confirm_on(action, &before, active, || dialog(action));
        } else {
            *DENIAL.lock().unwrap() = Some(tr(
                "请使用可控制的会话。在对方电脑启动后台服务，打开「允许远程关机/重启」，并将本机加入对方的「我的设备」。",
                "Use a writable session. On the remote PC, start the background service, enable Allow Remote Shutdown and Restart, and add this PC to My Devices.",
            ).into());
        }
    }
    status("power_ready");
}

pub(crate) fn confirm(action: PowerAction, dialog: impl FnOnce() -> bool) {
    if let Some(before) = active() { confirm_on(action, &before, active, dialog); }
}

fn confirm_on(
    action: PowerAction, before: &Arc<PowerConnection>,
    current: impl Fn() -> Option<Arc<PowerConnection>>, dialog: impl FnOnce() -> bool,
) {
    // 从排入 UI 到确认结束都必须是同一条可控连接；重连不继承旧确认。
    if !current().is_some_and(|c| Arc::ptr_eq(&c, before)) { return; }
    if before.pending.lock().unwrap().is_some() { return; }
    if !dialog() { return; }
    let Some(after) = current() else { return };
    if !Arc::ptr_eq(before, &after) { return; }
    let mut pending = after.pending.lock().unwrap();
    if pending.is_some() { return; }
    let request_id = match getrandom::u32() {
        Ok(id) => id,
        Err(e) => { log!("remote power: could not generate request id: {e}"); return; }
    };
    let action = match action { PowerAction::Shutdown => 0, PowerAction::Restart => 1 };
    if after.tx.send(Msg::PowerRequest { action, request_id }).is_ok() {
        *pending = Some(request_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn lobby_prompt_only_accepts_the_two_local_actions() {
        use PowerAction::*;
        for action in [Shutdown, Restart] {
            assert_eq!(PowerAction::from_prompt_byte(action.prompt_byte()), Some(action));
        }
        for byte in [0, 1, b'\n', 255] {
            assert_eq!(PowerAction::from_prompt_byte(byte), None);
        }
    }

    #[test]
    fn power_requires_positive_confirmation_on_the_same_writable_stream() {
        for (action, expected) in [(PowerAction::Shutdown, 0), (PowerAction::Restart, 1)] {
            let (conn, mut rx) = PowerConnection::new();
            let current = || conn.ready().then(|| conn.clone());
            confirm_on(action, &conn, current, || panic!("unsupported"));
            conn.info(true, &mut false);
            assert!(matches!(rx.try_recv(), Ok(Msg::ViewerCaps { power: true, .. })));
            confirm_on(action, &conn, current, || false);
            confirm_on(action, &conn, current, || { conn.pause(true); true });
            confirm_on(action, &conn, current, || panic!("paused"));
            conn.pause(false);
            let (other, mut other_rx) = PowerConnection::new();
            let switched = std::cell::Cell::new(false);
            confirm_on(action, &conn, || Some(if switched.get() { other.clone() } else { conn.clone() }), || {
                switched.set(true);
                true
            });
            assert!(rx.try_recv().is_err() && other_rx.try_recv().is_err());
            confirm_on(action, &conn, current, || true);
            assert!(matches!(rx.try_recv(), Ok(Msg::PowerRequest { action, .. }) if action == expected));
            confirm_on(action, &conn, current, || panic!("already pending"));
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn disconnect_before_or_during_power_confirmation_discards_request() {
        let (conn, mut rx) = PowerConnection::new();
        conn.info(true, &mut false);
        assert!(matches!(rx.try_recv(), Ok(Msg::ViewerCaps { power: true, .. })));
        let current = || conn.ready().then(|| conn.clone());
        confirm_on(PowerAction::Restart, &conn, current, || { conn.stream_ended(); true });
        confirm_on(PowerAction::Shutdown, &conn, current, || panic!("disconnected"));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn power_connection_advertises_power_once_after_supported_info() {
        let (connection, mut rx) = PowerConnection::new();
        let mut caps_sent = false;
        connection.info(false, &mut caps_sent);
        assert!(rx.try_recv().is_err());
        connection.info(true, &mut caps_sent);
        assert!(matches!(rx.try_recv(), Ok(Msg::ViewerCaps { unlock: false, power: true })));
        connection.info(false, &mut caps_sent);
        assert!(!connection.supported.load(Ordering::Acquire));
        connection.info(true, &mut caps_sent);
        assert!(rx.try_recv().is_err());
    }
}
