//! Machine-wide remote-unlock consent. Never use the per-user settings store.

use std::{mem::size_of, time::Duration};

use anyhow::{Context, Result, ensure};
use windows::{
    Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier},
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
                IUserConsentVerifierInterop, RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize,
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

fn verified(result: UserConsentVerificationResult) -> bool {
    result == UserConsentVerificationResult::Verified
}

// Preserve the generated async return type without adding a dependency just to name it.
fn window_operation<T>(
    _: impl FnOnce() -> windows::core::Result<T>,
    interop: &IUserConsentVerifierInterop,
    hwnd: windows::Win32::Foundation::HWND,
) -> windows::core::Result<T>
where
    T: windows::core::Interface,
{
    unsafe {
        interop.RequestVerificationForWindowAsync(
            hwnd,
            &HSTRING::from("允许此电脑远程解锁 / Allow remote unlock on this computer"),
        )
    }
}

fn hello() -> Result<()> {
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
    let result = operation.GetResults()?;
    ensure!(
        verified(result),
        "Windows Hello denied remote unlock: {result:?}"
    );
    Ok(())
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
        ShellExecuteExW(&mut info)
            .context("remote-unlock administrator confirmation failed or was cancelled")?;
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
        ensure!(
            code == 0,
            "remote-unlock authorization failed (exit {code}); Windows Hello must succeed locally"
        );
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

pub fn run(on: bool) -> Result<()> {
    let result = (|| {
        if !unsafe { IsUserAnAdmin() }.as_bool() {
            return elevate(on);
        }
        if on {
            hello().context("local Windows Hello confirmation required")?;
            // 原地接管官方服务不改变登录组件；首次主动授权时才补装。
            #[cfg(all(win_mac_desktop, plus_bundled_logon))]
            if !crate::logon_install::installed() {
                ensure!(crate::update::service_uses_current_exe(), "run unlock-auth from the installed RC Plus executable");
                crate::logon_install::register(&crate::install::live_exe()?)?;
            }
        }
        write(on)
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
    result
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
            assert_eq!(verified(UserConsentVerificationResult(value)), value == 0);
        }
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
