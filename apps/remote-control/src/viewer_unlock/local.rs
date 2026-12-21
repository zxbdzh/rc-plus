use anyhow::Result;
use zeroize::Zeroizing;

use super::{accounts::Plan, flow::ValidatedOffer};
use crate::i18n::tr;
use windows::Win32::Foundation::HWND;
use crate::unlock_auth::Failure;

fn hello(owner: windows::Win32::Foundation::HWND) -> windows::core::Result<windows::Security::Credentials::UI::UserConsentVerificationResult> {
    use windows::{
        Security::Credentials::UI::UserConsentVerifier,
        Win32::System::WinRT::{IUserConsentVerifierInterop, RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
        core::HSTRING,
    };
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)?; }
    struct Apartment;
    impl Drop for Apartment { fn drop(&mut self) { unsafe { RoUninitialize(); } } }
    let _apartment = Apartment;
    let interop: IUserConsentVerifierInterop = windows::core::factory::<UserConsentVerifier, _>()?;
    let message = HSTRING::from(crate::i18n::tr("验证本机身份以解锁远程电脑", "Verify your identity to unlock the remote computer"));
    let op = crate::unlock_auth::window_operation(|| UserConsentVerifier::RequestVerificationAsync(&message), &interop, owner, &message)?;
    op.join()
}

pub(super) fn available() -> bool {
    crate::unlock_auth::local_ready().is_ok()
}

type Secret = Zeroizing<Vec<u8>>;

fn verify(hwnd: HWND) -> Result<bool> {
    anyhow::ensure!(!hwnd.is_invalid(), "Missing remote desktop window");
    // 先确认本机身份，再访问已保存的远端密码或提示输入远端密码。
    match crate::unlock_auth::verify_local(Some(hwnd), || {
        let result = hello(hwnd).map_err(|_| Failure::HelloFailed)?;
        crate::unlock_auth::check_consent(result)
    }) {
        Ok(()) => Ok(true),
        Err(Failure::ChoiceCancelled | Failure::HelloCancelled | Failure::AccountCancelled) => Ok(false),
        Err(reason) => anyhow::bail!("{}", reason.message()),
    }
}

fn entry(hwnd: HWND, key: &str, caption: &str) -> Result<Option<Secret>> {
        use windows::{Win32::{Foundation::{ERROR_CANCELLED, ERROR_SUCCESS}, Security::Credentials::*}, core::{HSTRING, PCWSTR}};
        let title = HSTRING::from(caption);
        let message = HSTRING::from(tr("输入远端 Windows 账号密码（不是 PIN）。", "Enter the remote Windows account password (not its PIN)."));
        let target = HSTRING::from(key);
        let ui = CREDUI_INFOW { cbSize: std::mem::size_of::<CREDUI_INFOW>() as u32, hwndParent: hwnd, pszMessageText: PCWSTR(message.as_ptr()), pszCaptionText: PCWSTR(title.as_ptr()), ..Default::default() };
        let mut user = Zeroizing::new(vec![0u16; 513]);
        let label: Vec<u16> = "Remote Windows account".encode_utf16().collect();
        user[..label.len()].copy_from_slice(&label);
        let mut secret = Zeroizing::new(vec![0u16; 513]);
        let error = unsafe { CredUIPromptForCredentialsW(Some(&ui), &target, None, 0, &mut user, &mut secret, None,
            CREDUI_FLAGS_GENERIC_CREDENTIALS | CREDUI_FLAGS_DO_NOT_PERSIST | CREDUI_FLAGS_ALWAYS_SHOW_UI | CREDUI_FLAGS_KEEP_USERNAME) };
        if error == ERROR_CANCELLED { return Ok(None); }
        anyhow::ensure!(error == ERROR_SUCCESS, "password prompt failed: {}", error.0);
        let end = secret.iter().position(|&c| c == 0).unwrap_or(secret.len());
        Ok(Some(Zeroizing::new(String::from_utf16(&secret[..end])?.into_bytes())))
}

pub(crate) fn preset(owner: isize, key: &str, caption: &str) -> Result<Option<Secret>> {
    let hwnd = HWND(owner as *mut _);
    if !verify(hwnd)? { return Ok(None); }
    entry(hwnd, key, caption)
}

pub(super) fn authorize(owner: isize, offer: &ValidatedOffer, listed: bool, automatic: bool) -> Result<Option<(Secret, Plan)>> {
    use windows::{core::HSTRING, Win32::UI::WindowsAndMessaging::*};
    let hwnd = HWND(owner as *mut _);
    let mut plan = Plan::for_offer(offer, listed)?;
    if automatic {
        return if plan.automatic { Ok(Some((plan.read()?, plan))) } else { Ok(None) };
    }
    let name = crate::window::name();
    let title = HSTRING::from(format!("{} · {name}", tr("Windows 解锁", "Windows unlock")));
    if let Some(account) = &plan.label {
        let text = if plan.remember {
            tr("确认使用已保存的密码解锁此账号？
如果不是这个账号，请选「取消」。选择「否」可关闭自动解锁并忘记密码。",
               "Use the saved password for this account?
Cancel for a different account. No lets you turn off auto-unlock and forget this password.")
        } else {
            tr("记住密码并在连接时自动解锁？
能使用这台已解锁电脑的人也可能进入远程桌面。选择「否」仅解锁这一次。",
               "Remember password and unlock automatically on connect?
Anyone using this unlocked PC could open the remote desktop. No unlocks just this once.")
        };
        let question = HSTRING::from(format!("{name} · {account}\n\n{text}"));
        let default = if plan.remember { MB_DEFBUTTON3 } else { MB_DEFBUTTON2 };
        match unsafe { MessageBoxW(Some(hwnd), &question, &title, MB_YESNOCANCEL | default | MB_ICONQUESTION) } {
            IDYES => plan.remember = true,
            IDNO if plan.remember => {
                let confirm = HSTRING::from(tr("确认关闭自动解锁并忘记这条密码？不会发送请求。", "Forget this password and disable auto-unlock without unlocking?"));
                if unsafe { MessageBoxW(Some(hwnd), &confirm, &title, MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) } == IDYES {
                    plan.accounts.delete(plan.source.as_deref().unwrap())?;
                }
                return Ok(None);
            }
            IDNO => plan.remember = false,
            _ => return Ok(None),
        }
    }
    if !verify(hwnd)? { return Ok(None); }
    let secret = if plan.source.is_some() { Some(plan.read()?) } else { entry(hwnd, &offer.credential_name(), &name)? };
    Ok(secret.map(|secret| (secret, plan)))
}
