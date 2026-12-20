//! Windows 本机账户再验证。系统收集凭据，应用不解包、不保存、不发送。
use super::Failure;
use crate::i18n::tr;
use std::{ffi::c_void, mem::size_of, ptr::null_mut};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, ERROR_SUCCESS, HANDLE, HWND},
        Security::{
            AllocateLocallyUniqueId, Authentication::Identity::*, Credentials::*, EqualSid,
            GetTokenInformation, SECURITY_MAX_SID_SIZE, TOKEN_QUERY, TOKEN_SOURCE, TOKEN_USER, TokenUser,
        },
        System::{Com::CoTaskMemFree, Threading::{GetCurrentProcess, OpenProcessToken}},
    },
    core::{HSTRING, Owned, PCWSTR, PSTR},
};
use zeroize::Zeroize;

struct Lsa(HANDLE);
impl Drop for Lsa {
    fn drop(&mut self) { unsafe { let _ = LsaDeregisterLogonProcess(self.0); } }
}

struct Credentials {
    data: *mut c_void,
    len: u32,
    package: u32,
}
impl Drop for Credentials {
    fn drop(&mut self) {
        if !self.data.is_null() {
            unsafe {
                std::slice::from_raw_parts_mut(self.data.cast::<u8>(), self.len as usize).zeroize();
                CoTaskMemFree(Some(self.data));
            }
        }
    }
}

// TokenUser 内的 SID 指向同一块缓冲区，比较结束前不能移动它。
#[repr(C)]
#[derive(Default)]
struct User {
    info: TOKEN_USER,
    sid: [u32; SECURITY_MAX_SID_SIZE as usize / 4],
}

fn read_user(token: HANDLE, user: &mut User) -> Result<(), Failure> {
    unsafe {
        GetTokenInformation(token, TokenUser, Some(std::ptr::from_mut(user).cast()),
            size_of::<User>() as u32, &mut 0).map_err(|_| Failure::AccountFailed)
    }
}

fn current_token() -> Result<Owned<HANDLE>, Failure> {
    let mut token = HANDLE::default();
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).map_err(|_| Failure::AccountFailed)?;
        Ok(Owned::new(token))
    }
}

fn same_user(current: HANDLE, verified: HANDLE) -> Result<(), Failure> {
    let (mut expected, mut actual) = (User::default(), User::default());
    read_user(current, &mut expected)?;
    read_user(verified, &mut actual)?;
    compare_users(&expected, &actual)
}

fn compare_users(expected: &User, actual: &User) -> Result<(), Failure> {
    unsafe { EqualSid(expected.info.User.Sid, actual.info.User.Sid) }.map_err(|_| Failure::WrongAccount)
}

fn connect() -> Result<Lsa, Failure> {
    let mut handle = HANDLE::default();
    if unsafe { LsaConnectUntrusted(&mut handle) }.0 != 0 || handle.is_invalid() {
        return Err(Failure::AccountFailed);
    }
    Ok(Lsa(handle))
}

pub(super) fn ready() -> bool {
    current_token().is_ok() && connect().is_ok()
}

pub(super) fn verify(owner: Option<HWND>) -> Result<(), Failure> {
    let current = current_token()?;
    let lsa = connect()?;
    let title = HSTRING::from("RC Plus");
    let message = HSTRING::from(if owner.is_some() {
        tr("解锁远程电脑前，请验证本机当前账户。这里不要输入远端密码。",
            "Verify the current account on this PC before unlocking the remote PC. Do not enter the remote password here.")
    } else {
        tr("请验证当前管理员账户以允许本机被远程解锁。",
            "Verify the current administrator account to allow remote unlock on this PC.")
    });
    let ui = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32, hwndParent: owner.unwrap_or_default(),
        pszCaptionText: PCWSTR(title.as_ptr()), pszMessageText: PCWSTR(message.as_ptr()),
        ..Default::default()
    };
    let mut input = Credentials { data: null_mut(), len: 0, package: 0 };
    let result = unsafe {
        CredUIPromptForWindowsCredentialsW(Some(&ui), 0, &mut input.package, None, 0,
            &mut input.data, &mut input.len, None, CREDUIWIN_ENUMERATE_CURRENT_USER | CREDUIWIN_SECURE_PROMPT)
    };
    if result == ERROR_CANCELLED.0 { return Err(Failure::AccountCancelled); }
    if result != ERROR_SUCCESS.0 || input.data.is_null() || input.len == 0 {
        return Err(Failure::AccountFailed);
    }

    // 对话框成功只表示输入完成。由系统按交互登录策略验证，再核对账户身份。
    let mut name = *b"RC Plus\0";
    let origin = LSA_STRING { Length: 7, MaximumLength: 8, Buffer: PSTR(name.as_mut_ptr()) };
    let mut source = TOKEN_SOURCE { SourceName: name.map(|b| b as i8), ..Default::default() };
    let mut profile = null_mut();
    let mut token = HANDLE::default();
    unsafe {
        AllocateLocallyUniqueId(&mut source.SourceIdentifier).map_err(|_| Failure::AccountFailed)?;
        let status = LsaLogonUser(lsa.0, &origin, SECURITY_LOGON_TYPE::Interactive,
            input.package, input.data, input.len, None, &source, &mut profile, &mut 0,
            &mut Default::default(), &mut token, &mut Default::default(), &mut 0);
        drop(input);
        if !profile.is_null() { let _ = LsaFreeReturnBuffer(profile); }
        if status.0 != 0 || token.is_invalid() { return Err(Failure::AccountFailed); }
        let verified = Owned::new(token);
        same_user(*current, *verified)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Security::{CreateWellKnownSid, PSID, WinWorldSid};

    #[test]
    fn system_identity_must_match_the_calling_account() {
        assert!(ready(), "Windows account validation service unavailable");
        // 不显示凭据窗口，不请求真实密码。Everyone 的 SID 不可能是进程用户。
        let current = current_token().unwrap();
        assert_eq!(same_user(*current, *current), Ok(()));
        let mut expected = User::default();
        read_user(*current, &mut expected).unwrap();
        let mut other = User::default();
        other.info.User.Sid = PSID(other.sid.as_mut_ptr().cast());
        let mut len = SECURITY_MAX_SID_SIZE;
        unsafe { CreateWellKnownSid(WinWorldSid, None, Some(other.info.User.Sid), &mut len) }.unwrap();
        assert_eq!(compare_users(&expected, &other), Err(Failure::WrongAccount));
    }
}
