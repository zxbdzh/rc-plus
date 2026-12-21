use std::{
    ffi::c_void,
    mem::{size_of, size_of_val},
    ptr::{self, NonNull},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
    thread,
    time::Duration,
};

use windows::{
    Win32::{
        Foundation::{
            CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOTIMPL,
            E_OUTOFMEMORY, E_POINTER, HANDLE, HLOCAL, NTSTATUS, S_FALSE,
        },
        Graphics::Gdi::HBITMAP,
        Security::{
            Authentication::Identity::{
                KERB_INTERACTIVE_UNLOCK_LOGON, KERB_LOGON_SUBMIT_TYPE, KerbInteractiveLogon,
                KerbWorkstationUnlockLogon, LSA_STRING, LSA_UNICODE_STRING, LsaConnectUntrusted,
                LsaDeregisterLogonProcess, LsaLookupAuthenticationPackage,
            },
            Authorization::ConvertStringSidToSidW,
            Credentials::CredProtectW,
            LookupAccountSidW, SidTypeUser,
        },
        System::Com::{
            COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemAlloc, CoTaskMemFree, CoUninitialize,
            IClassFactory, IClassFactory_Impl,
        },
        UI::Shell::*,
    },
    core::{
        AgileReference, BOOL, Error, GUID, HRESULT, HSTRING, IUnknown, Interface, Owned, PCWSTR,
        PSTR, PWSTR, Ref, Result, implement, w,
    },
};
use zeroize::Zeroizing;
use windows::Win32::{
    Foundation::LUID,
    Security::{GetTokenInformation, TOKEN_STATISTICS, TokenStatistics},
    System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken},
};
use crate::handoff::{Incoming, SignInResult, request_signaled, verify_logonui};

const CLSID: GUID = GUID::from_u128(0x33cb3cf4_be30_42ae_8541_44a68c7c57cb);
const LABEL: PCWSTR = w!("Remote Control");

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        iid: *const GUID,
        out: *mut *mut c_void,
    ) -> Result<()> {
        if iid.is_null() || out.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe { out.write(ptr::null_mut()) };
        if outer.as_ref().is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let provider: ICredentialProvider = Provider::default().into();
        unsafe { provider.query(iid, out).ok() }
    }

    fn LockServer(&self, _: BOOL) -> Result<()> {
        Ok(())
    }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(
    clsid: *const GUID,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if clsid.is_null() || iid.is_null() || out.is_null() {
        return E_POINTER;
    }
    unsafe { out.write(ptr::null_mut()) };
    if unsafe { *clsid } != CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    crate::trace!("DllGetClassObject pid={}", std::process::id());
    if let Err(error) = verify_logonui(std::process::id()) {
        crate::trace!("logonui check failed: {:#x}", error.code().0);
        return error.code();
    }
    let factory: IClassFactory = Factory.into();
    unsafe { factory.query(iid, out) }
}

#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    // A notification thread can still be returning from its COM callback after UnAdvise.
    S_FALSE
}

/// 进程级通知线程：LogonUI 会在枚举后立刻 UnAdvise 并释放 Provider 对象，
/// 线程若跟着对象结束，就再也没人把新邀请变成锁屏上的磁贴。
struct Notifier {
    slot: Mutex<Option<(AgileReference<ICredentialProviderEvents>, usize)>>,
    started: AtomicBool,
}

static NOTIFIER: Notifier = Notifier {
    slot: Mutex::new(None),
    started: AtomicBool::new(false),
};

fn ensure_notifier() {
    if NOTIFIER.started.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = thread::Builder::new()
        .name("rc-logon-notify".into())
        .spawn(|| {
            if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.is_err() {
                crate::trace!("notifier: COM init failed");
                return;
            }
            crate::trace!("notifier started");
            let mut last = None;
            let mut beat = 0u32;
            loop {
                beat = beat.wrapping_add(1);
                if beat % 300 == 0 {
                    crate::trace!("notifier alive");
                }
                let nonce = if request_signaled() {
                    Incoming::open().ok().map(|r| r.nonce())
                } else {
                    None
                };
                if nonce.is_some() && nonce != last {
                    crate::trace!("notifier: request signaled");
                    let target = NOTIFIER.slot.lock().ok().and_then(|slot| {
                        slot.as_ref()
                            .map(|(events, context)| (events.resolve().ok(), *context))
                    });
                    match target {
                        Some((Some(proxy), context)) => {
                            let _ = unsafe { proxy.CredentialsChanged(context) };
                        }
                        _ => crate::trace!("notifier: no registered events"),
                    }
                }
                last = nonce;
                thread::sleep(Duration::from_millis(100));
            }
        });
    if spawned.is_err() {
        NOTIFIER.started.store(false, Ordering::Release);
        crate::trace!("notifier: spawn failed");
    }
}

/// 控制台会话已有登录用户时，这次是解锁而不是新登录。
fn console_logon_id() -> Option<LUID> {
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    let mut token = HANDLE::default();
    unsafe { WTSQueryUserToken(session, &mut token).ok()? };
    let token = unsafe { Owned::new(token) };
    let mut stats = TOKEN_STATISTICS::default();
    unsafe {
        GetTokenInformation(
            *token,
            TokenStatistics,
            Some((&mut stats as *mut TOKEN_STATISTICS).cast()),
            size_of::<TOKEN_STATISTICS>() as u32,
            ptr::null_mut(),
        )
        .ok()?;
    }
    Some(stats.AuthenticationId)
}

#[derive(Default)]
#[implement(ICredentialProvider)]
struct Provider {
    scenario: AtomicI32,
    enumerated: Mutex<Option<[u8; 32]>>,
}

impl Provider {
    fn message_type(&self) -> Result<KERB_LOGON_SUBMIT_TYPE> {
        // Windows 10 起 CPUS_LOGON 同时覆盖登录与解锁，只能靠控制台会话是否已有用户判断。
        match CREDENTIAL_PROVIDER_USAGE_SCENARIO(self.scenario.load(Ordering::Acquire)) {
            CPUS_LOGON | CPUS_UNLOCK_WORKSTATION => Ok(if console_logon_id().is_some() {
                KerbWorkstationUnlockLogon
            } else {
                KerbInteractiveLogon
            }),
            _ => Err(E_NOTIMPL.into()),
        }
    }
}

impl Drop for Provider {
    fn drop(&mut self) {
        crate::trace!("provider dropped (notifier kept)");
    }
}
impl ICredentialProvider_Impl for Provider_Impl {
    fn SetUsageScenario(&self, scenario: CREDENTIAL_PROVIDER_USAGE_SCENARIO, _: u32) -> Result<()> {
        self.scenario.store(scenario.0, Ordering::Release);
        crate::trace!("usage scenario {}", scenario.0);
        self.message_type()?;
        Ok(())
    }

    fn SetSerialization(
        &self,
        _: *const CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Advise(&self, events: Ref<ICredentialProviderEvents>, context: usize) -> Result<()> {
        crate::trace!("advise");
        let events = AgileReference::new(events.as_ref().ok_or(E_POINTER)?)?;
        *NOTIFIER
            .slot
            .lock()
            .map_err(|_| Error::from_hresult(E_FAIL))? = Some((events, context));
        ensure_notifier();
        Ok(())
    }

    fn UnAdvise(&self) -> Result<()> {
        // 保留订阅与线程：LogonUI 常在枚举后立刻 UnAdvise 并释放对象。
        crate::trace!("unadvise (notifier kept)");
        Ok(())
    }

    fn GetFieldDescriptorCount(&self) -> Result<u32> {
        Ok(1)
    }

    fn GetFieldDescriptorAt(
        &self,
        index: u32,
    ) -> Result<*mut CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        let out = task_alloc(size_of::<CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR>())?
            .cast::<CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR>();
        let label = match copy_label() {
            Ok(label) => label,
            Err(error) => {
                unsafe { CoTaskMemFree(Some(out.as_ptr().cast())) };
                return Err(error);
            }
        };
        unsafe {
            out.as_ptr().write(CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR {
                dwFieldID: 0,
                cpft: CPFT_LARGE_TEXT,
                pszLabel: label,
                guidFieldType: GUID::zeroed(),
            })
        };
        Ok(out.as_ptr())
    }

    fn GetCredentialCount(
        &self,
        count: *mut u32,
        default: *mut u32,
        automatic: *mut BOOL,
    ) -> Result<()> {
        if count.is_null() || default.is_null() || automatic.is_null() {
            return Err(E_POINTER.into());
        }
        let nonce = match self.message_type() {
            Ok(_) => match Incoming::open() {
                Ok(request) => Some(request.nonce()),
                Err(error) => {
                    crate::trace!("count: open failed {:#x}", error.code().0);
                    None
                }
            },
            Err(error) => {
                crate::trace!("count: scenario rejected {:#x}", error.code().0);
                None
            }
        };
        crate::trace!("count={}", u32::from(nonce.is_some()));
        *self
            .enumerated
            .lock()
            .map_err(|_| Error::from_hresult(E_FAIL))? = nonce;
        unsafe {
            count.write(u32::from(nonce.is_some()));
            default.write(if nonce.is_some() { 0 } else { u32::MAX });
            automatic.write(nonce.is_some().into());
        }
        Ok(())
    }

    fn GetCredentialAt(&self, index: u32) -> Result<ICredentialProviderCredential> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        let nonce = self
            .enumerated
            .lock()
            .map_err(|_| Error::from_hresult(E_FAIL))?
            .ok_or(E_INVALIDARG)?;
        Ok(Credential {
            nonce,
            message: self.message_type()?,
            in_flight: AtomicBool::new(false),
        }
        .into())
    }
}

#[implement(ICredentialProviderCredential)]
struct Credential {
    nonce: [u8; 32],
    message: KERB_LOGON_SUBMIT_TYPE,
    in_flight: AtomicBool,
}

impl ICredentialProviderCredential_Impl for Credential_Impl {
    fn Advise(&self, _: Ref<ICredentialProviderCredentialEvents>) -> Result<()> {
        Ok(())
    }
    fn UnAdvise(&self) -> Result<()> {
        Ok(())
    }
    fn SetSelected(&self) -> Result<BOOL> {
        // 有待处理请求时让 LogonUI 立刻序列化，不等用户点击。
        Ok(true.into())
    }
    fn SetDeselected(&self) -> Result<()> {
        Ok(())
    }

    fn GetFieldState(
        &self,
        index: u32,
        state: *mut CREDENTIAL_PROVIDER_FIELD_STATE,
        interactive: *mut CREDENTIAL_PROVIDER_FIELD_INTERACTIVE_STATE,
    ) -> Result<()> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        if state.is_null() || interactive.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            state.write(CPFS_DISPLAY_IN_BOTH);
            interactive.write(CPFIS_NONE);
        }
        Ok(())
    }

    fn GetStringValue(&self, index: u32) -> Result<PWSTR> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        copy_label()
    }

    fn GetBitmapValue(&self, _: u32) -> Result<HBITMAP> {
        Err(E_NOTIMPL.into())
    }
    fn GetCheckboxValue(&self, _: u32, _: *mut BOOL, _: *mut PWSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetSubmitButtonValue(&self, _: u32) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn GetComboBoxValueCount(&self, _: u32, _: *mut u32, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetComboBoxValueAt(&self, _: u32, _: u32) -> Result<PWSTR> {
        Err(E_NOTIMPL.into())
    }
    fn SetStringValue(&self, _: u32, _: &PCWSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetCheckboxValue(&self, _: u32, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetComboBoxSelectedValue(&self, _: u32, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn CommandLinkClicked(&self, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetSerialization(
        &self,
        response: *mut CREDENTIAL_PROVIDER_GET_SERIALIZATION_RESPONSE,
        out: *mut CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION,
        text: *mut PWSTR,
        icon: *mut CREDENTIAL_PROVIDER_STATUS_ICON,
    ) -> Result<()> {
        if response.is_null() || out.is_null() || text.is_null() || icon.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            response.write(CPGSR_NO_CREDENTIAL_NOT_FINISHED);
            out.write(Default::default());
            text.write(PWSTR::null());
            icon.write(CPSI_NONE);
        }
        crate::trace!("GetSerialization");
        let request = match Incoming::open() {
            Ok(request) => request,
            Err(error) => {
                crate::trace!("serialize: open failed {:#x}", error.code().0);
                return Ok(());
            }
        };
        if request.nonce() != self.nonce {
            crate::trace!("serialize: stale nonce");
            return Ok(());
        }
        let secret = match request.claim() {
            Ok(secret) => secret,
            Err(error) => {
                crate::trace!("serialize: claim failed {:#x}", error.code().0);
                return Ok(());
            }
        };
        match serialize(&request, &secret[..], self.message) {
            Ok(serialization) => {
                crate::trace!("serialize: ok");
                self.in_flight.store(true, Ordering::Release);
                unsafe {
                    out.write(serialization);
                    response.write(CPGSR_RETURN_CREDENTIAL_FINISHED);
                }
            }
            Err(_) => {
                crate::trace!("serialize: failed");
                request.report(SignInResult::Unavailable)
            }
        }
        Ok(())
    }

    fn ReportResult(
        &self,
        status: NTSTATUS,
        substatus: NTSTATUS,
        text: *mut PWSTR,
        icon: *mut CREDENTIAL_PROVIDER_STATUS_ICON,
    ) -> Result<()> {
        if text.is_null() || icon.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            text.write(PWSTR::null());
            icon.write(CPSI_NONE);
        }
        if self.in_flight.swap(false, Ordering::AcqRel) {
            crate::trace!("report status={:#x}", status.0);
            Incoming::report_for(self.nonce, status.0 == 0 && substatus.0 == 0);
        }
        Ok(())
    }
}

fn task_alloc(size: usize) -> Result<NonNull<u8>> {
    NonNull::new(unsafe { CoTaskMemAlloc(size) }.cast()).ok_or_else(|| E_OUTOFMEMORY.into())
}

fn copy_label() -> Result<PWSTR> {
    let label = unsafe { LABEL.as_wide() };
    let ptr = task_alloc(size_of_val(label) + size_of::<u16>())?
        .cast::<u16>()
        .as_ptr();
    unsafe {
        ptr.copy_from_nonoverlapping(label.as_ptr(), label.len());
        ptr.add(label.len()).write(0);
    }
    Ok(PWSTR(ptr))
}

fn negotiate_package() -> Result<u32> {
    let mut handle = HANDLE::default();
    let mut package = 0;
    let name = LSA_STRING {
        Length: 9,
        MaximumLength: 10,
        Buffer: PSTR(c"Negotiate".as_ptr().cast_mut().cast()),
    };
    unsafe {
        LsaConnectUntrusted(&mut handle).ok()?;
        let status = LsaLookupAuthenticationPackage(handle, &name, &mut package);
        let _ = LsaDeregisterLogonProcess(handle);
        status.ok()?;
    }
    Ok(package)
}

fn lookup_account(sid: &str) -> Result<(Vec<u16>, Vec<u16>)> {
    let mut psid = Default::default();
    unsafe { ConvertStringSidToSidW(&HSTRING::from(sid), &mut psid)? };
    let _sid = unsafe { Owned::new(HLOCAL(psid.0)) };
    let mut name = vec![0; 257];
    let mut domain = vec![0; 257];
    let mut name_len = name.len() as u32;
    let mut domain_len = domain.len() as u32;
    let mut kind = Default::default();
    unsafe {
        LookupAccountSidW(
            PCWSTR::null(),
            psid,
            Some(PWSTR(name.as_mut_ptr())),
            &mut name_len,
            Some(PWSTR(domain.as_mut_ptr())),
            &mut domain_len,
            &mut kind,
        )?;
    }
    if kind != SidTypeUser || name_len == 0 {
        return Err(E_INVALIDARG.into());
    }
    name.truncate(name_len as usize);
    domain.truncate(domain_len as usize);
    Ok((domain, name))
}

fn serialize(
    request: &Incoming,
    secret: &[u16],
    message: KERB_LOGON_SUBMIT_TYPE,
) -> Result<CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION> {
    let (domain, name) = lookup_account(&request.sid())?;
    let package = negotiate_package()?;
    let end = secret.iter().position(|&c| c == 0).ok_or(E_INVALIDARG)?;
    let mut required = 0;
    unsafe {
        let _ = CredProtectW(true, &secret[..=end], PWSTR::null(), &mut required, None);
    }
    if !(2..=16_384).contains(&required) {
        return Err(E_INVALIDARG.into());
    }
    let mut protected = Zeroizing::new(vec![0u16; required as usize]);
    unsafe {
        CredProtectW(
            true,
            &secret[..=end],
            PWSTR(protected.as_mut_ptr()),
            &mut required,
            None,
        )?
    };
    let protected_end = protected
        .iter()
        .position(|&c| c == 0)
        .filter(|&n| n > 0)
        .ok_or(E_INVALIDARG)?;
    request.validate()?;

    let mut logon = KERB_INTERACTIVE_UNLOCK_LOGON::default();
    logon.Logon.MessageType = message;
    if let Some(id) = console_logon_id() {
        logon.LogonId = id;
    }
    let mut offset = size_of::<KERB_INTERACTIVE_UNLOCK_LOGON>();
    let total = offset
        + size_of_val(&domain[..])
        + size_of_val(&name[..])
        + size_of_val(&protected[..protected_end]);
    let buffer = task_alloc(total)?.as_ptr();
    for (field, value) in [
        (&mut logon.Logon.LogonDomainName, &domain[..]),
        (&mut logon.Logon.UserName, &name[..]),
        (&mut logon.Logon.Password, &protected[..protected_end]),
    ] {
        let bytes = size_of_val(value);
        // Negotiate expects offsets from the start of the serialized structure, not pointers.
        *field = LSA_UNICODE_STRING {
            Length: bytes as u16,
            MaximumLength: bytes as u16,
            Buffer: PWSTR(ptr::without_provenance_mut(offset)),
        };
        unsafe {
            buffer
                .add(offset)
                .copy_from_nonoverlapping(value.as_ptr().cast(), bytes)
        };
        offset += bytes;
    }
    unsafe { buffer.cast::<KERB_INTERACTIVE_UNLOCK_LOGON>().write(logon) };
    Ok(CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION {
        ulAuthenticationPackage: package,
        clsidCredentialProvider: CLSID,
        cbSerialization: total as u32,
        rgbSerialization: buffer,
    })
}
