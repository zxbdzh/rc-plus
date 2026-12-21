//! Service helper side of the Windows Credential Provider handoff.

use std::{
    mem::size_of,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use rc_logon::handoff::{self, Pending, SignInResult, TTL_MS};
use windows::{
    Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
    core::Owned,
};

pub fn authorized(_device: iroh::EndpointId) -> bool {
    crate::unlock_auth::enabled()
}

pub fn active_account() -> Result<String> {
    ensure!(
        crate::desktop::enabled() && crate::install::current_process_is_system(),
        "not the SYSTEM service helper"
    );
    ensure!(
        crate::desktop::session_locked(true) == Some(true),
        "console is not locked"
    );
    handoff::account_sid().context("query the locked console account")
}

fn logonui_pid() -> Result<u32> {
    let snapshot = unsafe { Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    unsafe { Process32FirstW(*snapshot, &mut entry)? };
    loop {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        if String::from_utf16_lossy(&entry.szExeFile[..len]).eq_ignore_ascii_case("LogonUI.exe")
            && handoff::verify_logonui(entry.th32ProcessID).is_ok()
        {
            return Ok(entry.th32ProcessID);
        }
        if unsafe { Process32NextW(*snapshot, &mut entry) }.is_err() {
            bail!("no SYSTEM LogonUI in the active console session");
        }
    }
}

pub fn publish(sid: &str, nonce: [u8; 32], secret: &[u8], deadline: Instant) -> Result<Pending> {
    ensure!(active_account()? == sid, "locked console account changed");
    let pid = logonui_pid()?;
    crate::log!("credential handoff: target LogonUI pid {pid}");
    let ttl = deadline
        .saturating_duration_since(Instant::now())
        .as_millis()
        .min(TTL_MS as u128) as u64;
    let secret =
        std::str::from_utf8(secret).map_err(|_| anyhow::anyhow!("invalid UTF-8 credential"))?;
    Pending::publish(pid, sid, nonce, secret, ttl).context("publish Windows credential handoff")
}

pub fn wait_result(
    pending: Pending,
    account: &str,
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Option<SignInResult> {
    while !cancelled() && Instant::now() < deadline {
        if let Some(result) = confirmed_result(pending.result(), || {
            crate::desktop::session_locked(true) == Some(false)
                && handoff::account_sid().ok().as_deref() == Some(account)
        }) {
            return Some(result);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(25)));
    }
    None
}

// 登录回调可能早于桌面切换。只有原控制台账号解除锁定后才允许主控端保存密码。
fn confirmed_result(
    result: Option<SignInResult>,
    unlocked: impl FnOnce() -> bool,
) -> Option<SignInResult> {
    result.filter(|status| *status != SignInResult::Accepted || unlocked())
}

#[cfg(test)]
mod tests {
    use super::{SignInResult::*, confirmed_result};

    #[test]
    fn only_accept_after_both_sign_in_and_console_unlock() {
        assert_eq!(confirmed_result(None, || true), None);
        assert_eq!(confirmed_result(Some(Accepted), || false), None);
        assert_eq!(confirmed_result(Some(Accepted), || true), Some(Accepted));
        for status in [Unavailable, Rejected] {
            assert_eq!(confirmed_result(Some(status), || panic!()), Some(status));
        }
    }
}
