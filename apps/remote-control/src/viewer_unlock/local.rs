use anyhow::Result;
use zeroize::Zeroizing;

use super::{credentials::SystemCredentials, flow::ValidatedOffer};

pub(super) fn available() -> bool {
    use windows::{Security::Credentials::UI::{UserConsentVerifier, UserConsentVerifierAvailability}, Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED}};
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() { return false; }
    let result = UserConsentVerifier::CheckAvailabilityAsync().and_then(|operation| operation.join());
    unsafe { RoUninitialize(); }
    result.is_ok_and(|availability| availability == UserConsentVerifierAvailability::Available)
}

type AuthorizedSecret = Option<(Zeroizing<Vec<u8>>, bool)>;

#[cfg(windows)]
pub(super) fn authorize(owner: isize, offer: &ValidatedOffer) -> Result<AuthorizedSecret> {
    use windows::{
        Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability},
        Win32::{Foundation::{ERROR_CANCELLED, ERROR_SUCCESS, HWND}, Security::Credentials::*, System::WinRT::{IUserConsentVerifierInterop, RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED}},
        core::{HSTRING, PCWSTR},
    };
    use crate::i18n::tr;
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)?; }
    struct Apartment;
    impl Drop for Apartment { fn drop(&mut self) { unsafe { RoUninitialize(); } } }
    let _apartment = Apartment;
    anyhow::ensure!(UserConsentVerifier::CheckAvailabilityAsync()?.join()? == UserConsentVerifierAvailability::Available,
        "Windows Hello is not available; no unlock request was sent");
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
    let interop: IUserConsentVerifierInterop = windows::core::factory::<UserConsentVerifier, _>()?;
    // The desktop interop variant is RequestVerificationAsync with an explicit owner HWND.
    fn request<T: windows::core::Interface>(_: fn(&HSTRING) -> windows::core::Result<T>, interop: &IUserConsentVerifierInterop, owner: isize, message: &HSTRING) -> windows::core::Result<T> {
        unsafe { interop.RequestVerificationForWindowAsync(HWND(owner as *mut _), message) }
    }
    let operation = request(UserConsentVerifier::RequestVerificationAsync, &interop, owner, &HSTRING::from(tr("验证本机身份以解锁远程电脑", "Verify your identity to unlock the remote computer")))?;
    if operation.join()? != UserConsentVerificationResult::Verified { return Ok(None); }
    let secret = if save { entered } else { offer.stored_password(&SystemCredentials)? };
    Ok(secret.map(|secret| (secret, save)))
}

