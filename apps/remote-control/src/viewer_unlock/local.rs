use anyhow::Result;
use zeroize::Zeroizing;

use super::{credentials::SystemCredentials, flow::ValidatedOffer};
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

type AuthorizedSecret = Option<(Zeroizing<Vec<u8>>, bool)>;

#[cfg(windows)]
pub(super) fn authorize(owner: isize, offer: &ValidatedOffer) -> Result<AuthorizedSecret> {
    use windows::{
        Win32::{Foundation::{ERROR_CANCELLED, ERROR_SUCCESS, HWND}, Security::Credentials::*},
        core::{HSTRING, PCWSTR},
    };
    use crate::i18n::tr;
    let hwnd = HWND(owner as *mut _);
    anyhow::ensure!(!hwnd.is_invalid(), "Missing remote desktop window");
    // 先确认本机身份，再访问已保存的远端密码或提示输入远端密码。
    match crate::unlock_auth::verify_local(Some(hwnd), || {
        let result = hello(hwnd).map_err(|_| Failure::HelloFailed)?;
        crate::unlock_auth::check_consent(result)
    }) {
        Ok(()) => {}
        Err(Failure::ChoiceCancelled | Failure::HelloCancelled | Failure::AccountCancelled) => return Ok(None),
        Err(reason) => anyhow::bail!("{}", reason.message()),
    }
    let stored = offer.has_stored_password(&SystemCredentials)?;
    let save = !stored;
    let entered = if save {
        let title = HSTRING::from(tr("解锁远程电脑", "Unlock remote computer"));
        let message = HSTRING::from(tr("输入远端 Windows 账户密码（不是 PIN）。仅在远端接受后保存。", "Enter the remote Windows account password (not its PIN). Saved only after the remote accepts it."));
        let target = HSTRING::from(offer.credential_name());
        let ui = CREDUI_INFOW { cbSize: std::mem::size_of::<CREDUI_INFOW>() as u32, hwndParent: HWND(owner as *mut _), pszMessageText: PCWSTR(message.as_ptr()), pszCaptionText: PCWSTR(title.as_ptr()), ..Default::default() };
        let mut user = Zeroizing::new(vec![0u16; 513]);
        let label: Vec<u16> = "Remote Windows account".encode_utf16().collect();
        user[..label.len()].copy_from_slice(&label);
        let mut secret = Zeroizing::new(vec![0u16; 513]);
        let error = unsafe { CredUIPromptForCredentialsW(Some(&ui), &target, None, 0, &mut user, &mut secret, None,
            CREDUI_FLAGS_GENERIC_CREDENTIALS | CREDUI_FLAGS_DO_NOT_PERSIST | CREDUI_FLAGS_ALWAYS_SHOW_UI | CREDUI_FLAGS_KEEP_USERNAME) };
        if error == ERROR_CANCELLED { return Ok(None); }
        anyhow::ensure!(error == ERROR_SUCCESS, "password prompt failed: {}", error.0);
        let end = secret.iter().position(|&c| c == 0).unwrap_or(secret.len());
        Some(Zeroizing::new(String::from_utf16(&secret[..end])?.into_bytes()))
    } else { None };
    let secret = if save { entered } else { offer.stored_password(&SystemCredentials)? };
    Ok(secret.map(|secret| (secret, save)))
}
