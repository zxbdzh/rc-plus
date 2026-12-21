//! One request at a time, in the service helper and LogonUI's console session.
use std::{
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::atomic::{AtomicU32, Ordering},
};

use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HLOCAL, INVALID_HANDLE_VALUE},
        Security::Cryptography::{
            CRYPTPROTECTMEMORY_CROSS_PROCESS, CryptProtectMemory, CryptUnprotectMemory,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SE_KERNEL_OBJECT,
            },
            GetTokenInformation, IsWellKnownSid, LookupAccountNameW, OWNER_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SECURITY_MAX_SID_SIZE, SidTypeUser,
            TOKEN_QUERY, TOKEN_USER, TokenUser, WinLocalSystemSid,
        },
        System::{
            Memory::{
                CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
                OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
            },
            RemoteDesktop::{
                ProcessIdToSessionId, WTS_CURRENT_SERVER_HANDLE, WTS_SESSIONSTATE_LOCK, WTSActive,
                WTSFreeMemory, WTSGetActiveConsoleSessionId, WTSINFOEX_LEVEL1_W, WTSINFOEXW,
                WTSQuerySessionInformationW, WTSQueryUserToken, WTSSessionInfoEx,
            },
            SystemInformation::{GetSystemDirectoryW, GetTickCount64},
            Threading::{
                CreateEventW, EVENT_MODIFY_STATE, GetCurrentProcess, OpenEventW, OpenProcess,
                OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW, SetEvent,
            },
        },
    },
    core::{Error, Owned, PCWSTR, PWSTR, Result, w},
};
use zeroize::{Zeroize, Zeroizing};

// helper 与 LogonUI 都须在当前控制台会话，其他会话不参与通知和交接。
#[cfg(not(test))]
const MAPPING: windows::core::PCWSTR = w!("Local\\RemoteControlUnlockV1");
#[cfg(not(test))]
const EVENT: windows::core::PCWSTR = w!("Local\\RemoteControlUnlockNotifyV1");
#[cfg(test)]
const MAPPING: windows::core::PCWSTR = w!("Local\\RCLogonTest.NoMapping");
#[cfg(test)]
const EVENT: windows::core::PCWSTR = w!("Local\\RCLogonTest.Refresh");
const SID_CAP: usize = 184;
const SECRET_CAP: usize = 1032; // 1024 UTF-16 units + NUL, rounded to a DPAPI block.
pub const TTL_MS: u64 = 10_000;
const READY: u32 = 1;
const CLAIMED: u32 = 2;
const CANCELLED: u32 = 5;

// 共享内存中的旧状态码保持不变。凭据交接失败时 Windows 尚未校验密码。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum SignInResult {
    Accepted = 3,
    Rejected = 4,
    Unavailable = 6,
}

#[repr(C)]
#[derive(Clone, Copy, Eq, PartialEq)]
struct Header {
    deadline: u64,
    pid: u32,
    nonce: [u8; 32],
    sid: [u16; SID_CAP],
}

#[repr(C)]
struct Request {
    state: AtomicU32,
    header: Header,
    secret: [u16; SECRET_CAP],
}

pub fn console_session(pid: u32) -> Result<u32> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(pid, &mut session)? };
    if session == 0 || session != unsafe { WTSGetActiveConsoleSessionId() } {
        return Err(denied());
    }
    Ok(session)
}

pub fn verify_logonui(pid: u32) -> Result<()> {
    console_session(pid)?;
    let process_handle =
        unsafe { Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?) };
    let process = *process_handle;
    verify_system(process)?;
    let mut system_dir = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(Some(&mut system_dir)) } as usize;
    if len == 0 || len >= system_dir.len() {
        return Err(denied());
    }
    let mut expected = String::from_utf16_lossy(&system_dir[..len]);
    expected.push_str("\\LogonUI.exe");
    let mut image = [0u16; 260];
    let mut len = image.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(image.as_mut_ptr()),
            &mut len,
        )?
    };
    if !String::from_utf16_lossy(&image[..len as usize]).eq_ignore_ascii_case(&expected) {
        return Err(denied());
    }
    Ok(())
}

fn verify_system(process: HANDLE) -> Result<()> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token)? };
    let token = unsafe { Owned::new(token) };
    with_token_sid(*token, |sid| {
        if !unsafe { IsWellKnownSid(sid, WinLocalSystemSid) }.as_bool() {
            return Err(denied());
        }
        Ok(())
    })
}

pub fn account_sid() -> Result<String> {
    let session = console_session(std::process::id())?;
    let mut token = HANDLE::default();
    unsafe { WTSQueryUserToken(session, &mut token)? };
    let token = unsafe { Owned::new(token) };
    with_token_sid(*token, sid_string)
}

fn sid_string(sid: PSID) -> Result<String> {
    let mut text = PWSTR::null();
    unsafe {
        ConvertSidToStringSidW(sid, &mut text)?;
        let _text = Owned::new(HLOCAL(text.0.cast()));
        text.to_string().map_err(|_| denied())
    }
}

fn with_token_sid<T>(
    token: HANDLE,
    f: impl FnOnce(windows::Win32::Security::PSID) -> Result<T>,
) -> Result<T> {
    let mut size = 0;
    unsafe {
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
    }
    if size < size_of::<TOKEN_USER>() as u32 {
        return Err(denied());
    }
    let mut buffer = vec![0usize; (size as usize).div_ceil(size_of::<usize>())];
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            size,
            &mut size,
        )?;
        f((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

fn denied() -> Error {
    Error::from_hresult(windows::Win32::Foundation::E_ACCESSDENIED)
}

fn system_owned(handle: HANDLE) -> Result<()> {
    let mut sid = Default::default();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut sid),
            None,
            None,
            None,
            Some(&mut sd),
        )
        .ok()?;
        let ok = IsWellKnownSid(sid, WinLocalSystemSid).as_bool();
        let _ = windows::Win32::Foundation::LocalFree(Some(HLOCAL(sd.0)));
        if !ok {
            return Err(denied());
        }
    }
    Ok(())
}

struct View {
    _mapping: Owned<HANDLE>,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl View {
    fn new(mapping: Owned<HANDLE>) -> Result<Self> {
        system_owned(*mapping)?;
        let view =
            unsafe { MapViewOfFile(*mapping, FILE_MAP_ALL_ACCESS, 0, 0, size_of::<Request>()) };
        if view.Value.is_null() {
            return Err(Error::from_thread());
        }
        Ok(Self {
            _mapping: mapping,
            view,
        })
    }

    fn ptr(&self) -> *mut Request {
        self.view.Value.cast()
    }
    fn state(&self) -> &AtomicU32 {
        unsafe { &*std::ptr::addr_of!((*self.ptr()).state) }
    }
    fn clear_secret(&self) {
        unsafe { (*self.ptr()).secret.zeroize() };
    }
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
        }
    }
}

pub struct Pending {
    view: View,
}

impl Pending {
    pub fn publish(
        pid: u32,
        sid: &str,
        nonce: [u8; 32],
        password: &str,
        ttl_ms: u64,
    ) -> Result<Self> {
        verify_system(unsafe { GetCurrentProcess() })?;
        verify_logonui(pid)?;
        if pid == 0
            || ttl_ms == 0
            || ttl_ms > TTL_MS
            || nonce == [0; 32]
            || sid != account_sid()?
            || password.contains('\0')
        {
            return Err(denied());
        }
        let mut secret = Zeroizing::new([0u16; SECRET_CAP]);
        for (i, unit) in password.encode_utf16().enumerate() {
            if i >= SECRET_CAP - 1 {
                return Err(denied());
            }
            secret[i] = unit;
        }
        unsafe {
            CryptProtectMemory(
                secret.as_mut_ptr().cast(),
                size_of::<[u16; SECRET_CAP]>() as u32,
                CRYPTPROTECTMEMORY_CROSS_PROCESS,
            )?;
        }
        // Anyone who can read CROSS_PROCESS ciphertext can decrypt it.
        let mapping = with_system_access(|sa| unsafe {
            let handle = CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                Some(sa),
                PAGE_READWRITE,
                0,
                size_of::<Request>() as u32,
                MAPPING,
            )?;
            let existing = GetLastError() == ERROR_ALREADY_EXISTS;
            let mapping = Owned::new(handle);
            if existing {
                return Err(denied());
            }
            Ok(mapping)
        })?;
        let view = View::new(mapping)?;
        let mut account = [0; SID_CAP];
        for (i, unit) in sid.encode_utf16().enumerate() {
            if i >= SID_CAP - 1 {
                return Err(denied());
            }
            account[i] = unit;
        }
        let pending = Self { view };
        // The provider only reads past the state word after publication.
        unsafe {
            let ptr = pending.view.ptr();
            std::ptr::addr_of_mut!((*ptr).header).write(Header {
                deadline: GetTickCount64() + ttl_ms,
                pid,
                nonce,
                sid: account,
            });
            std::ptr::addr_of_mut!((*ptr).secret).write(*secret);
            pending.view.state().store(READY, Ordering::Release);
        }
        // 订阅可能晚于发布。保留本次请求，稍后的首次枚举仍能在有效期内读取。
        if let Err(error) = signal_notify() {
            crate::trace!("publish: notify failed {:#x}", error.code().0);
        }
        Ok(pending)
    }

    pub fn result(&self) -> Option<SignInResult> {
        let state = self.view.state().load(Ordering::Acquire);
        use SignInResult::*;
        [Accepted, Rejected, Unavailable]
            .into_iter()
            .find(|result| *result as u32 == state)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self
            .view
            .state()
            .compare_exchange(READY, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.view.clear_secret();
        }
    }
}

pub(crate) struct Incoming {
    view: View,
    header: Header,
}

impl Incoming {
    pub(crate) fn open() -> Result<Self> {
        Self::open_in_state(READY)
    }

    fn open_in_state(state: u32) -> Result<Self> {
        let mapping =
            unsafe { Owned::new(OpenFileMappingW(FILE_MAP_ALL_ACCESS.0, false, MAPPING)?) };
        let view = View::new(mapping)?;
        if view.state().load(Ordering::Acquire) != state {
            return Err(denied());
        }
        let header = unsafe { std::ptr::addr_of!((*view.ptr()).header).read() };
        let result = Self { view, header };
        // 登录回执到达时桌面可能已经解锁，只有读取请求时必须仍处于锁屏状态。
        result.validate(state == READY)?;
        Ok(result)
    }

    pub(crate) fn validate(&self, require_lock: bool) -> Result<()> {
        let now = unsafe { GetTickCount64() };
        if self.header.pid != std::process::id()
            || self.header.nonce == [0; 32]
            || !(1..=TTL_MS).contains(&self.header.deadline.saturating_sub(now))
            || self.sid() != console_sid(require_lock)?
        {
            return Err(denied());
        }
        Ok(())
    }

    pub(crate) fn nonce(&self) -> [u8; 32] {
        self.header.nonce
    }

    pub(crate) fn sid(&self) -> String {
        let len = self
            .header
            .sid
            .iter()
            .position(|&v| v == 0)
            .unwrap_or(SID_CAP);
        String::from_utf16_lossy(&self.header.sid[..len])
    }

    pub(crate) fn claim(&self) -> Result<Zeroizing<[u16; SECRET_CAP]>> {
        self.validate(true)?;
        self.view
            .state()
            .compare_exchange(READY, CLAIMED, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| denied())?;
        let mut secret =
            Zeroizing::new(unsafe { std::ptr::addr_of!((*self.view.ptr()).secret).read() });
        self.view.clear_secret();
        if let Err(error) = unsafe {
            CryptUnprotectMemory(
                secret.as_mut_ptr().cast(),
                size_of::<[u16; SECRET_CAP]>() as u32,
                CRYPTPROTECTMEMORY_CROSS_PROCESS,
            )
        } {
            self.report(SignInResult::Unavailable);
            return Err(error);
        }
        Ok(secret)
    }

    pub(crate) fn report_for(nonce: [u8; 32], accepted: bool) {
        if let Ok(request) = Self::open_in_state(CLAIMED)
            && request.nonce() == nonce
        {
            request.report(if accepted {
                SignInResult::Accepted
            } else {
                SignInResult::Rejected
            });
        }
    }

    pub(crate) fn report(&self, result: SignInResult) {
        let _ = self.view.state().compare_exchange(
            CLAIMED,
            result as u32,
            Ordering::Release,
            Ordering::Relaxed,
        );
    }
}

fn with_system_access<T>(create: impl FnOnce(&SECURITY_ATTRIBUTES) -> Result<T>) -> Result<T> {
    let sddl = w!("O:SYD:P(A;;GA;;;SY)");
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, 1, &mut sd, None)? };
    let _sd = unsafe { Owned::new(HLOCAL(sd.0)) };
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    create(&sa)
}

// 通知不携带凭据。两端均为 SYSTEM，不需要向普通交互式用户授予置位权限。
pub(crate) fn create_notify() -> Result<OwnedHandle> {
    let event = if cfg!(test) {
        unsafe { CreateEventW(None, false, false, EVENT)? }
    } else {
        with_system_access(|sa| unsafe { CreateEventW(Some(sa), false, false, EVENT) })?
    };
    let event = unsafe { OwnedHandle::from_raw_handle(event.0) };
    if !cfg!(test) {
        system_owned(HANDLE(event.as_raw_handle()))?;
    }
    Ok(event)
}

pub(crate) fn signal_notify() -> Result<()> {
    unsafe {
        let event = Owned::new(OpenEventW(EVENT_MODIFY_STATE, false, EVENT)?);
        SetEvent(*event)
    }
}

// LogonUI 不应依赖仅服务端需要的 WTSQueryUserToken 权限。使用 Windows 的当前会话信息，
// 解析完整域名和用户名，再与 SYSTEM helper 发布的账号 SID 做精确匹配。
fn console_sid(require_lock: bool) -> Result<String> {
    let session = console_session(std::process::id())?;
    let mut data = PWSTR::null();
    let mut bytes = 0;
    let info = unsafe {
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            session,
            WTSSessionInfoEx,
            &mut data,
            &mut bytes,
        )?;
        if data.is_null() {
            return Err(denied());
        }
        let info = (bytes as usize >= size_of::<WTSINFOEXW>())
            .then(|| &*data.0.cast::<WTSINFOEXW>())
            .filter(|info| info.Level == 1)
            .map(|info| info.Data.WTSInfoExLevel1);
        WTSFreeMemory(data.0.cast());
        info.ok_or_else(denied)?
    };
    let account = session_account(&info, session, require_lock)?;
    let mut storage = [0u32; (SECURITY_MAX_SID_SIZE as usize).div_ceil(4)];
    let sid = PSID(storage.as_mut_ptr().cast());
    let mut sid_bytes = SECURITY_MAX_SID_SIZE;
    let mut domain = [0u16; 256];
    let mut domain_len = domain.len() as u32;
    let mut kind = Default::default();
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            PCWSTR(account.as_ptr()),
            Some(sid),
            &mut sid_bytes,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        )?;
    }
    if kind != SidTypeUser {
        return Err(denied());
    }
    sid_string(sid)
}

fn session_account(
    info: &WTSINFOEX_LEVEL1_W,
    session: u32,
    require_lock: bool,
) -> Result<Vec<u16>> {
    if info.SessionId != session
        || info.SessionState != WTSActive
        || (require_lock && info.SessionFlags != WTS_SESSIONSTATE_LOCK as i32)
    {
        return Err(denied());
    }
    fn field(value: &[u16]) -> Result<&[u16]> {
        let end = value.iter().position(|&c| c == 0).ok_or_else(denied)?;
        if end == 0 || value[..end].contains(&(b'\\' as u16)) {
            return Err(denied());
        }
        Ok(&value[..end])
    }
    let mut account = field(&info.DomainName)?.to_vec();
    account.push(b'\\' as u16);
    account.extend_from_slice(field(&info.UserName)?);
    account.push(0);
    Ok(account)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::RemoteDesktop::{WTS_SESSIONSTATE_UNLOCK, WTSDisconnected};

    #[test]
    fn only_an_active_locked_console_can_offer_a_tile() {
        let mut info = WTSINFOEX_LEVEL1_W {
            SessionId: 1,
            SessionState: WTSActive,
            SessionFlags: WTS_SESSIONSTATE_LOCK as i32,
            ..Default::default()
        };
        info.UserName[0] = b'U' as u16;
        assert!(session_account(&info, 1, true).is_err());
        info.DomainName[0] = b'D' as u16;
        let account = session_account(&info, 1, true).unwrap();
        assert_eq!(String::from_utf16(&account).unwrap(), "D\\U\0");
        assert!(session_account(&info, 2, true).is_err());
        info.SessionFlags = -1;
        assert!(session_account(&info, 1, true).is_err());
        info.SessionFlags = WTS_SESSIONSTATE_UNLOCK as i32;
        assert!(session_account(&info, 1, true).is_err());
        assert!(session_account(&info, 1, false).is_ok());
        info.SessionState = WTSDisconnected;
        assert!(session_account(&info, 1, false).is_err());
    }
}
