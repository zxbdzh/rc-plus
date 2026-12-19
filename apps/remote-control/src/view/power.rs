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
    pending: Mutex<Option<u32>>,
}

impl PowerConnection {
    pub(super) fn new() -> (Arc<Self>, mpsc::UnboundedReceiver<Msg>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Arc::new(Self { tx, supported: AtomicBool::new(false), pending: Mutex::new(None) }), rx)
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
    ACTIVE.lock().unwrap().as_ref().filter(|conn| {
        conn.supported.load(Ordering::Acquire) && !conn.tx.is_closed()
    }).cloned()
}

pub(crate) fn take_denial() -> Option<String> {
    DENIAL.lock().unwrap().take()
}

pub(crate) fn confirm(action: PowerAction, dialog: impl FnOnce() -> bool) {
    let Some(before) = active() else { return };
    if before.pending.lock().unwrap().is_some() { return; }
    if !dialog() { return; }
    let Some(after) = active() else { return };
    if !Arc::ptr_eq(&before, &after) { return; }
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
