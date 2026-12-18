//! Service helper side of the Windows Credential Provider handoff.

use std::{
    mem::size_of,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use rc_logon::handoff::{self, Pending, TTL_MS};
use windows::{
    Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    },
    core::Owned,
};

pub fn authorized(_device: iroh::EndpointId) -> bool {
    // No authority until local elevation can be fenced from service-mode input injection.
    false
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
    deadline: Instant,
    cancelled: impl Fn() -> bool,
) -> Option<bool> {
    while !cancelled() {
        if let Some(result) = pending.result() {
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
