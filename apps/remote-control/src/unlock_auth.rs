//! Machine-wide remote-unlock consent. Never use the per-user settings store.

mod account;

use std::{mem::size_of, time::Duration};

use anyhow::{Context, Result, ensure};
use windows::{
    Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier, UserConsentVerifierAvailability},
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, HLOCAL, LocalFree},
        Security::{
            Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW,
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
            SECURITY_ATTRIBUTES,
        },
        System::{
            Registry::*,
            WinRT::{
                IUserConsentVerifierInterop, RO_INIT_MULTITHREADED, RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
            },
        },
        UI::{
            Shell::{IsUserAnAdmin, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, PWSTR, w},
};

const LEAF: PCWSTR = w!("RemoteControlUnlock");
const SDDL: &str = "O:BAD:P(A;;KA;;;SY)(A;;KA;;;BA)(A;;KR;;;BU)";
const VALUE: PCWSTR = w!("Enabled");

struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

struct Local(HLOCAL);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(Some(self.0));
        }
    }
}

fn reject_link(key: HKEY) -> Result<()> {
    let mut ty = REG_VALUE_TYPE::default();
    let status = unsafe {
        RegQueryValueExW(
            key,
            w!("SymbolicLinkValue"),
            None,
            Some(&mut ty),
            None,
            None,
        )
    };
    ensure!(
        status == ERROR_FILE_NOT_FOUND,
        "registry links or unexpected metadata are not allowed"
    );
    Ok(())
}

fn validate_acl(key: HKEY) -> Result<()> {
    let flags = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let mut size = 0;
    let _ = unsafe { RegGetKeySecurity(key, flags, None, &mut size) };
    ensure!(
        size > 0 && size <= 65536,
        "invalid authorization security descriptor"
    );
    let mut bytes = vec![0u8; size as usize];
    unsafe {
        RegGetKeySecurity(
            key,
            flags,
            Some(PSECURITY_DESCRIPTOR(bytes.as_mut_ptr().cast())),
            &mut size,
        )
        .ok()?;
    }
    let mut text = PWSTR::null();
    unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            PSECURITY_DESCRIPTOR(bytes.as_mut_ptr().cast()),
            SDDL_REVISION_1,
            flags,
            &mut text,
            None,
        )?;
    }
    let _text = Local(HLOCAL(text.0.cast()));
    ensure!(
        unsafe { text.to_string()? } == SDDL,
        "unsafe remote-unlock registry owner or ACL"
    );
    Ok(())
}

fn open() -> Result<Key> {
    // OPEN_LINK prevents registry symbolic links from redirecting the authority.
    let mut software = HKEY::default();
    unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE"),
            Some(REG_OPTION_OPEN_LINK.0),
            KEY_READ | KEY_WOW64_64KEY,
            &mut software,
        )
        .ok()?;
    }
    let software = Key(software);
    reject_link(software.0)?;
    let mut key = HKEY::default();
    unsafe {
        RegOpenKeyExW(
            software.0,
            LEAF,
            Some(REG_OPTION_OPEN_LINK.0),
            KEY_READ | KEY_WOW64_64KEY,
            &mut key,
        )
        .ok()?;
    }
    let key = Key(key);
    reject_link(key.0)?;
    validate_acl(key.0)?;
    Ok(key)
}

fn read_value() -> Result<u32> {
    let key = open()?;
    let mut value = 0u32;
    let mut ty = REG_VALUE_TYPE::default();
    let mut size = size_of::<u32>() as u32;
    unsafe {
        RegQueryValueExW(
            key.0,
            VALUE,
            None,
            Some(&mut ty),
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
        .ok()?;
    }
    ensure!(
        ty == REG_DWORD && size == 4,
        "invalid remote-unlock authorization value"
    );
    Ok(value)
}

fn enabled_value(value: Result<u32>) -> bool {
    matches!(value, Ok(1))
}

pub fn enabled() -> bool {
    enabled_value(read_value())
}

fn write(on: bool) -> Result<()> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(SDDL),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
    }
    let _descriptor = Local(HLOCAL(descriptor.0));
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    // Check the parent without following links before creating the single leaf.
    let mut software = HKEY::default();
    unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE"),
            Some(REG_OPTION_OPEN_LINK.0),
            KEY_READ | KEY_CREATE_SUB_KEY | KEY_WOW64_64KEY,
            &mut software,
        )
        .ok()?;
    }
    let software = Key(software);
    reject_link(software.0)?;
    let mut key = HKEY::default();
    unsafe {
        RegCreateKeyExW(
            software.0,
            LEAF,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE | REG_OPTION_OPEN_LINK,
            KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
            Some(&attributes),
            &mut key,
            None,
        )
        .ok()?;
    }
    let key = Key(key);
    reject_link(key.0)?;
    validate_acl(key.0)?;
    unsafe {
        RegSetValueExW(
            key.0,
            VALUE,
            None,
            REG_DWORD,
            Some(&(on as u32).to_le_bytes()),
        )
        .ok()?;
    }
    Ok(())
}

// Both the local helper and its elevated child report only a status code. Never
// treat a successful availability check as a substitute for local verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub(crate) enum Failure {
    NoDevice = 20,
    NotConfigured = 21,
    Policy = 22,
    Busy = 23,
    RetryLimit = 24,
    HelloCancelled = 25,
    HelloFailed = 26,
    AdminCancelled = 27,
    AdminFailed = 28,
    Logon = 29,
    Save = 30,
    Helper = 31,
    ChoiceCancelled = 32,
    AccountCancelled = 33,
    AccountFailed = 34,
    WrongAccount = 35,
}

impl Failure {
    pub(crate) fn check_exit(code: Option<i32>) -> Result<(), Self> {
        let Some(code) = code else { return Err(Self::Helper) };
        if code == 0 { return Ok(()); }
        let known = [Self::NoDevice, Self::NotConfigured, Self::Policy, Self::Busy,
            Self::RetryLimit, Self::HelloCancelled, Self::HelloFailed, Self::AdminCancelled,
            Self::AdminFailed, Self::Logon, Self::Save, Self::ChoiceCancelled,
            Self::AccountCancelled, Self::AccountFailed, Self::WrongAccount];
        Err(known.into_iter().find(|failure| *failure as i32 == code).unwrap_or(Self::Helper))
    }

    pub(crate) fn message(self) -> &'static str {
        use crate::i18n::tr;
        match self {
            Self::NoDevice => tr("本机没有可用的 Windows Hello 验证方式。请在 Windows 设置 → 账户 → 登录选项中检查 PIN。",
                "No Windows Hello method is available on this PC. Check your PIN in Windows Settings → Accounts → Sign-in options."),
            Self::NotConfigured => tr("当前账户尚未设置 Windows Hello。请在 Windows 设置 → 账户 → 登录选项中设置 PIN。",
                "Windows Hello is not set up for this account. Set a PIN in Windows Settings → Accounts → Sign-in options."),
            Self::Policy => tr("系统策略已禁用 Windows Hello，请联系管理员。", "Windows Hello is disabled by policy. Contact your administrator."),
            Self::Busy => tr("Windows Hello 正忙，等其他验证结束后重试。", "Windows Hello is busy. Finish any other verification and try again."),
            Self::RetryLimit => tr("Windows Hello 验证次数已达上限，请稍后重试。", "Windows Hello retry limit reached. Try again later."),
            Self::HelloCancelled => tr("已取消 Windows Hello 验证。", "Windows Hello verification was cancelled."),
            Self::HelloFailed => tr("Windows Hello 验证未完成，请检查本机登录选项后重试。", "Windows Hello did not complete. Check your sign-in options and try again."),
            Self::AdminCancelled => tr("已取消管理员确认。", "Administrator approval was cancelled."),
            Self::AdminFailed => tr("管理员确认未完成，请检查本机管理员权限。", "Administrator approval failed. Check administrator access on this PC."),
            Self::Logon => tr("登录组件安装失败，请从后台服务使用的 RC Plus 程序重试。", "Sign-in component installation failed. Retry from the RC Plus app used by the service."),
            Self::Save => tr("远程解锁设置保存失败，请检查本机权限。", "Could not save the remote unlock setting. Check local permissions."),
            Self::ChoiceCancelled => tr("已取消本机身份验证。", "Local verification cancelled."),
            Self::AccountCancelled => tr("已取消 Windows 账户验证。", "Windows account verification cancelled."),
            Self::AccountFailed => tr("Windows 账户验证未通过，请检查本机密码或登录策略。",
                "Windows could not verify this account. Check your local password or sign-in policy."),
            Self::WrongAccount => tr("账户不匹配，请验证运行此程序的 Windows 账户。",
                "Verify the Windows account running this program, not another account."),
            Self::Helper => tr("远程解锁授权程序未正常完成，请重试。", "The remote unlock helper did not finish successfully. Try again."),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}: {}", self.message())
    }
}

impl std::error::Error for Failure {}

fn check_availability(status: UserConsentVerifierAvailability) -> Result<(), Failure> {
    use UserConsentVerifierAvailability as A;
    match status {
        A::Available => Ok(()),
        A::DeviceNotPresent => Err(Failure::NoDevice),
        A::NotConfiguredForUser => Err(Failure::NotConfigured),
        A::DisabledByPolicy => Err(Failure::Policy),
        A::DeviceBusy => Err(Failure::Busy),
        _ => Err(Failure::HelloFailed),
    }
}

pub(crate) fn check_consent(result: UserConsentVerificationResult) -> Result<(), Failure> {
    use UserConsentVerificationResult as V;
    match result {
        V::Verified => Ok(()),
        V::DeviceNotPresent => Err(Failure::NoDevice),
        V::NotConfiguredForUser => Err(Failure::NotConfigured),
        V::DisabledByPolicy => Err(Failure::Policy),
        V::DeviceBusy => Err(Failure::Busy),
        V::RetriesExhausted => Err(Failure::RetryLimit),
        V::Canceled => Err(Failure::HelloCancelled),
        _ => Err(Failure::HelloFailed),
    }
}

// 预检不显示对话框，也不授予权限。
fn preflight() -> Result<(), Failure> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| Failure::HelloFailed)?;
    let status = UserConsentVerifier::CheckAvailabilityAsync().and_then(|op| op.join());
    unsafe { RoUninitialize(); }
    check_availability(status.map_err(|_| Failure::HelloFailed)?)
}

// 预检只用于入口可用性，不能当作授权。提权后仍由管理员进程重新验证。
pub(crate) fn local_ready() -> Result<(), Failure> {
    preflight().or_else(|reason| if account::ready() { Ok(()) } else { Err(reason) })
}

pub(crate) fn verify_local(
    owner: Option<windows::Win32::Foundation::HWND>,
    hello: impl FnOnce() -> Result<(), Failure>,
) -> Result<(), Failure> {
    use crate::i18n::tr;
    let ready = preflight();
    let account_ready = account::ready();
    verify_with(ready, account_ready, || {
        let question = HSTRING::from(tr(
            "使用 Windows Hello 验证本机身份？\n\n是：Windows Hello\n否：Windows 账户密码（由系统提供）",
            "Verify your identity on this PC with Windows Hello?\n\nYes: Windows Hello\nNo: Windows account password (if offered by Windows)",
        ));
        unsafe { MessageBoxW(owner, &question, w!("RC Plus"), MB_YESNOCANCEL | MB_ICONQUESTION | MB_DEFBUTTON3) }
    }, hello, || account::verify(owner))
}

fn verify_with(
    hello_ready: Result<(), Failure>, account_ready: bool,
    choose: impl FnOnce() -> MESSAGEBOX_RESULT,
    hello: impl FnOnce() -> Result<(), Failure>, account: impl FnOnce() -> Result<(), Failure>,
) -> Result<(), Failure> {
    // 取消、密码错误或 Hello 失败后不切换验证方式，也不自动重试。
    match (hello_ready, account_ready) {
        (Err(reason), false) => Err(reason),
        (Ok(()), false) => hello(),
        (Err(_), true) => account(),
        (Ok(()), true) => match choose() {
            IDYES => hello(),
            IDNO => account(),
            IDCANCEL => Err(Failure::ChoiceCancelled),
            _ => Err(Failure::Helper),
        },
    }
}

// Preserve the generated async return type without adding a dependency just to name it.
pub(crate) fn window_operation<T>(
    _: impl FnOnce() -> windows::core::Result<T>,
    interop: &IUserConsentVerifierInterop,
    hwnd: windows::Win32::Foundation::HWND,
    message: &HSTRING,
) -> windows::core::Result<T>
where
    T: windows::core::Interface,
{
    unsafe {
        interop.RequestVerificationForWindowAsync(hwnd, message)
    }
}

fn hello() -> Result<UserConsentVerificationResult> {
    unsafe {
        RoInitialize(RO_INIT_SINGLETHREADED)?;
    }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe {
                RoUninitialize();
            }
        }
    }
    let _apartment = Apartment;
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!("RC Plus — Windows Hello"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            480,
            160,
            None,
            None,
            None,
            None,
        )?
    };
    struct Window(windows::Win32::Foundation::HWND);
    impl Drop for Window {
        fn drop(&mut self) {
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }
    let _window = Window(hwnd);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    let interop = windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
    let operation = window_operation(
        || UserConsentVerifier::RequestVerificationAsync(&HSTRING::new()),
        &interop,
        hwnd,
        &HSTRING::from("允许此电脑远程解锁 / Allow remote unlock on this computer"),
    )?;
    while operation.Status()?.0 == 0 {
        ensure!(
            unsafe { IsWindow(Some(hwnd)) }.as_bool(),
            "Windows Hello window closed"
        );
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                anyhow::bail!("Windows Hello window closed");
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(operation.GetResults()?)
}

fn elevate(on: bool) -> Result<()> {
    use windows::Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0},
        System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
    };
    let exe = HSTRING::from(std::env::current_exe()?.as_os_str());
    let args = HSTRING::from(if on {
        "unlock-auth on"
    } else {
        "unlock-auth off"
    });
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(args.as_ptr()),
        nShow: SW_SHOW.0,
        ..Default::default()
    };
    unsafe {
        if let Err(e) = ShellExecuteExW(&mut info) {
            let failure = if e.code() == windows::Win32::Foundation::ERROR_CANCELLED.to_hresult() {
                Failure::AdminCancelled
            } else {
                Failure::AdminFailed
            };
            return Err(e).context(failure);
        }
    }
    let result = (|| -> Result<()> {
        ensure!(
            unsafe { WaitForSingleObject(info.hProcess, INFINITE) } == WAIT_OBJECT_0,
            "wait for remote-unlock authorization failed"
        );
        let mut code = 1;
        unsafe {
            GetExitCodeProcess(info.hProcess, &mut code)?;
        }
        Failure::check_exit(Some(code as i32))?;
        Ok(())
    })();
    let _ = unsafe { CloseHandle(info.hProcess) };
    result
}

fn audit(message: &str, failed: bool) {
    use windows::Win32::System::EventLog::{
        DeregisterEventSource, EVENTLOG_ERROR_TYPE, EVENTLOG_INFORMATION_TYPE,
        RegisterEventSourceW, ReportEventW,
    };
    crate::log!("{message}");
    let result = (|| -> windows::core::Result<()> {
        let source = unsafe { RegisterEventSourceW(PCWSTR::null(), w!("remote-control"))? };
        let message = HSTRING::from(message);
        let result = unsafe {
            ReportEventW(
                source,
                if failed {
                    EVENTLOG_ERROR_TYPE
                } else {
                    EVENTLOG_INFORMATION_TYPE
                },
                0,
                1,
                None,
                0,
                Some(&[PCWSTR(message.as_ptr())]),
                None,
            )
        };
        let _ = unsafe { DeregisterEventSource(source) };
        result
    })();
    if let Err(e) = result {
        crate::log!("unlock-auth: Windows Application event log failed: {e}");
    }
}

fn exit_code(result: &Result<()>) -> i32 {
    match result {
        Ok(()) => 0,
        Err(e) => e.downcast_ref::<Failure>().copied().unwrap_or(Failure::Helper) as i32,
    }
}

/// Only the lobby worker calls this. The elevated helper still verifies the user itself.
pub(crate) fn request(on: bool) -> Result<(), Failure> {
    if on { local_ready()?; }
    let status = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe).args(["unlock-auth", if on { "on" } else { "off" }]).status()
    }).map_err(|e| {
        crate::log!("unlock-auth: could not launch helper: {e}");
        Failure::Helper
    })?;
    Failure::check_exit(status.code())
}

pub fn run(on: bool) -> i32 {
    let result = (|| {
        if !unsafe { IsUserAnAdmin() }.as_bool() {
            return elevate(on);
        }
        if on {
            verify_local(None, || check_consent(hello().map_err(|_| Failure::HelloFailed)?))?;
            // 原地接管官方服务不改变登录组件；首次主动授权时才补装。
            #[cfg(all(win_mac_desktop, plus_bundled_logon))]
            if !crate::logon_install::installed() {
                ensure!(crate::update::service_uses_current_exe(), Failure::Logon);
                crate::logon_install::register(&crate::install::live_exe().context(Failure::Logon)?)
                    .context(Failure::Logon)?;
            }
        }
        write(on).context(Failure::Save)
    })();
    match &result {
        Ok(()) => audit(
            if on {
                "unlock-auth: on"
            } else {
                "unlock-auth: off"
            },
            false,
        ),
        Err(e) => audit(&format!("unlock-auth: denied: {e:#}"), true),
    }
    exit_code(&result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlock_authorization_defaults_and_read_errors_are_off() {
        assert!(!enabled_value(Err(anyhow::anyhow!("missing value"))));
        assert!(!enabled_value(Err(anyhow::anyhow!("access denied"))));
        for value in [0, 2, u32::MAX] {
            assert!(!enabled_value(Ok(value)));
        }
        assert!(enabled_value(Ok(1)));
    }

    #[test]
    fn unlock_cli_rejects_caller_supplied_verified_flag() {
        use clap::Parser;
        for state in ["on", "off"] {
            assert!(crate::Cli::try_parse_from(["remote-control", "unlock-auth", state]).is_ok());
            assert!(
                crate::Cli::try_parse_from(["remote-control", "unlock-auth", state, "--verified"])
                    .is_err()
            );
        }
        assert!(crate::Cli::try_parse_from(["remote-control", "unlock-auth", "invalid"]).is_err());
    }

    #[test]
    fn unlock_hello_only_verified_passes() {
        for value in -1..=7 {
            assert_eq!(check_consent(UserConsentVerificationResult(value)).is_ok(), value == 0);
        }
    }

    #[test]
    fn local_sign_in_uses_only_the_chosen_method() {
        let never = || -> Result<(), Failure> { panic!("unexpected validation") };
        assert_eq!(verify_with(Ok(()), true, || IDYES, || Ok(()), never), Ok(()));
        assert_eq!(verify_with(Ok(()), true, || IDNO, never, || Ok(())), Ok(()));
        assert_eq!(verify_with(Ok(()), true, || IDCANCEL, never, never), Err(Failure::ChoiceCancelled));
        assert_eq!(verify_with(Ok(()), true, || MESSAGEBOX_RESULT(0), never, never), Err(Failure::Helper));
        for error in [Failure::AccountCancelled, Failure::WrongAccount, Failure::AccountFailed] {
            assert_eq!(verify_with(Ok(()), true, || IDNO, never, || Err(error)), Err(error));
        }
        for error in [Failure::HelloFailed, Failure::HelloCancelled, Failure::RetryLimit] {
            assert_eq!(verify_with(Ok(()), true, || IDYES, || Err(error), never), Err(error));
        }
    }

    #[test]
    fn missing_hello_still_requires_system_approval() {
        let never = || -> Result<(), Failure> { panic!("unexpected validation") };
        let no_choice = || panic!("only one method");
        assert_eq!(verify_with(Ok(()), false, no_choice, || Ok(()), never), Ok(()));
        for reason in [Failure::NoDevice, Failure::NotConfigured, Failure::Policy, Failure::Busy] {
            assert_eq!(verify_with(Err(reason), true, no_choice, never, || Ok(())), Ok(()));
            assert_eq!(verify_with(Err(reason), true, no_choice, never, || Err(Failure::AccountFailed)), Err(Failure::AccountFailed));
            assert_eq!(verify_with(Err(reason), false, no_choice, never, never), Err(reason));
        }
    }
    #[test]
    fn hello_outcomes_remain_distinct_through_both_helper_exits() {
        use UserConsentVerificationResult as V;
        use UserConsentVerifierAvailability as A;
        assert_eq!(check_availability(A::Available), Ok(()));
        for (status, expected) in [
            (A::DeviceNotPresent, Failure::NoDevice),
            (A::NotConfiguredForUser, Failure::NotConfigured),
            (A::DisabledByPolicy, Failure::Policy),
            (A::DeviceBusy, Failure::Busy),
            (A(42), Failure::HelloFailed),
        ] {
            assert_eq!(check_availability(status), Err(expected));
        }
        for (status, expected) in [
            (V::DeviceNotPresent, Failure::NoDevice),
            (V::NotConfiguredForUser, Failure::NotConfigured),
            (V::DisabledByPolicy, Failure::Policy),
            (V::DeviceBusy, Failure::Busy),
            (V::RetriesExhausted, Failure::RetryLimit),
            (V::Canceled, Failure::HelloCancelled),
            (V(42), Failure::HelloFailed),
        ] {
            let elevated = check_consent(status).map_err(anyhow::Error::from);
            let helper = Failure::check_exit(Some(exit_code(&elevated))).map_err(anyhow::Error::from);
            assert_eq!(Failure::check_exit(Some(exit_code(&helper))), Err(expected));
        }
        assert!(Failure::NoDevice.message().contains("PIN"));
        assert_ne!(Failure::NoDevice.message(), Failure::HelloCancelled.message());
        assert_ne!(Failure::AdminCancelled.message(), Failure::HelloCancelled.message());
    }

    #[test]
    fn helper_exit_never_attributes_other_failures_to_hello() {
        for failure in [Failure::AdminCancelled, Failure::AdminFailed, Failure::Logon, Failure::Save,
            Failure::ChoiceCancelled, Failure::AccountCancelled, Failure::AccountFailed, Failure::WrongAccount] {
            let result = Err(anyhow::anyhow!("underlying error")).context(failure);
            assert_eq!(Failure::check_exit(Some(exit_code(&result))), Err(failure));
        }
        for unknown in [None, Some(1), Some(-1), Some(255)] {
            assert_eq!(Failure::check_exit(unknown), Err(Failure::Helper));
        }
        assert_eq!(Failure::check_exit(Some(exit_code(&Ok(())))), Ok(()));
    }

    #[test]
    fn unlock_authority_sddl_is_protected_admin_write_users_read() {
        assert_eq!(SDDL, "O:BAD:P(A;;KA;;;SY)(A;;KA;;;BA)(A;;KR;;;BU)");
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &HSTRING::from(SDDL),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
            .unwrap();
        }
        let _descriptor = Local(HLOCAL(descriptor.0));
        let mut text = PWSTR::null();
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut text,
                None,
            )
            .unwrap();
        }
        let _text = Local(HLOCAL(text.0.cast()));
        assert_eq!(unsafe { text.to_string().unwrap() }, SDDL);
    }
}
