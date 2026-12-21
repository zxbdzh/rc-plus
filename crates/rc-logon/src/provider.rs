use std::{
    ffi::c_void,
    mem::{size_of, size_of_val},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
    thread,
};

use windows::{
    Win32::{
        Foundation::{
            CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_INVALIDARG, E_NOTIMPL,
            E_OUTOFMEMORY, E_POINTER, HANDLE, HLOCAL, NTSTATUS, S_FALSE, WAIT_OBJECT_0,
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
        System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects},
        UI::Shell::*,
    },
    core::{
        AgileReference, BOOL, Error, GUID, HRESULT, HSTRING, IUnknown, Interface, Owned, PCWSTR,
        PSTR, PWSTR, Ref, Result, implement, w,
    },
};
use zeroize::Zeroizing;

use crate::handoff::{Incoming, SignInResult, create_notify, verify_logonui};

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

// 每次 Advise 只持有本次回调。取消时只发停止信号，不在 LogonUI 的 COM 线程等待回调返回。
struct Subscription {
    stop: Arc<OwnedHandle>,
    events: Arc<AgileReference<ICredentialProviderEvents>>,
}

impl Subscription {
    fn start(events: &ICredentialProviderEvents, context: usize) -> Result<Self> {
        let events = Arc::new(AgileReference::new(events)?);
        let notify = create_notify()?;
        let stop = unsafe { CreateEventW(None, true, false, PCWSTR::null())? };
        let subscription = Self {
            stop: Arc::new(unsafe { OwnedHandle::from_raw_handle(stop.0) }),
            events,
        };
        let stop = subscription.stop.clone();
        let events = Arc::downgrade(&subscription.events);
        thread::Builder::new()
            .name("rc-logon-notify".into())
            .spawn(move || {
                if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok() }.is_err() {
                    crate::trace!("notify: COM init failed");
                    return;
                }
                let handles = [HANDLE(stop.as_raw_handle()), HANDLE(notify.as_raw_handle())];
                loop {
                    let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                    if wait == WAIT_OBJECT_0 {
                        break;
                    }
                    if wait.0 != WAIT_OBJECT_0.0 + 1 {
                        crate::trace!("notify: wait failed");
                        break;
                    }
                    // 事件只要求重新枚举，读取和校验由 GetCredentialCount 完成。
                    crate::trace!("notify: refresh requested");
                    let Some(events) = events.upgrade() else {
                        break;
                    };
                    let result = events
                        .resolve()
                        .and_then(|proxy| unsafe { proxy.CredentialsChanged(context) });
                    if let Err(error) = result {
                        crate::trace!("notify: refresh failed {:#x}", error.code().0);
                    }
                }
                unsafe { CoUninitialize() };
            })
            .map_err(|_| Error::from_hresult(E_FAIL))?;
        Ok(subscription)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let _ = unsafe { SetEvent(HANDLE(self.stop.as_raw_handle())) };
    }
}

#[derive(Default)]
#[implement(ICredentialProvider, ICredentialProviderSetUserArray)]
struct Provider {
    scenario: AtomicI32,
    subscription: Mutex<Option<Subscription>>,
    enumerated: Mutex<Option<([u8; 32], String)>>,
}

impl Provider {
    fn message_type(&self) -> Result<KERB_LOGON_SUBMIT_TYPE> {
        // 沿用 Windows 指定的提交场景；已登录不代表系统选择了 UNLOCK_WORKSTATION。
        match CREDENTIAL_PROVIDER_USAGE_SCENARIO(self.scenario.load(Ordering::Acquire)) {
            CPUS_LOGON => Ok(KerbInteractiveLogon),
            CPUS_UNLOCK_WORKSTATION => Ok(KerbWorkstationUnlockLogon),
            _ => Err(E_NOTIMPL.into()),
        }
    }
}

impl ICredentialProviderSetUserArray_Impl for Provider_Impl {
    fn SetUserArray(&self, _: Ref<ICredentialProviderUserArray>) -> Result<()> {
        // 只关联已验证的锁屏账号，不从用户列表中另选账号。
        Ok(())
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
        self.UnAdvise()?;
        let subscription = Subscription::start(events.as_ref().ok_or(E_POINTER)?, context)
            .inspect_err(|e| crate::trace!("notify: subscribe failed {:#x}", e.code().0))?;
        *self
            .subscription
            .lock()
            .map_err(|_| Error::from_hresult(E_FAIL))? = Some(subscription);
        crate::trace!("advise");
        Ok(())
    }

    fn UnAdvise(&self) -> Result<()> {
        if self
            .subscription
            .lock()
            .map_err(|_| Error::from_hresult(E_FAIL))?
            .take()
            .is_some()
        {
            crate::trace!("unadvise");
        }
        Ok(())
    }

    fn GetFieldDescriptorCount(&self) -> Result<u32> {
        Ok(2)
    }

    fn GetFieldDescriptorAt(
        &self,
        index: u32,
    ) -> Result<*mut CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR> {
        if index > 1 {
            return Err(E_INVALIDARG.into());
        }
        let out = task_alloc(size_of::<CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR>())?
            .cast::<CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR>();
        let label = match unsafe { SHStrDupW(if index == 0 { LABEL } else { w!("OK") }) } {
            Ok(label) => label,
            Err(error) => {
                unsafe { CoTaskMemFree(Some(out.as_ptr().cast())) };
                return Err(error);
            }
        };
        unsafe {
            out.as_ptr().write(CREDENTIAL_PROVIDER_FIELD_DESCRIPTOR {
                dwFieldID: index,
                cpft: if index == 0 {
                    CPFT_LARGE_TEXT
                } else {
                    CPFT_SUBMIT_BUTTON
                },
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
        let tile = match self.message_type() {
            Ok(_) => match Incoming::open() {
                Ok(request) => Some((request.nonce(), request.sid())),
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
        let present = tile.is_some();
        crate::trace!("count={}", u32::from(present));
        *self
            .enumerated
            .lock()
            .map_err(|_| Error::from_hresult(E_FAIL))? = tile;
        unsafe {
            count.write(u32::from(present));
            default.write(if present { 0 } else { u32::MAX });
            automatic.write(present.into());
        }
        Ok(())
    }

    fn GetCredentialAt(&self, index: u32) -> Result<ICredentialProviderCredential> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        let (nonce, sid) = self
            .enumerated
            .lock()
            .map_err(|_| Error::from_hresult(E_FAIL))?
            .clone()
            .ok_or(E_INVALIDARG)?;
        let tile: ICredentialProviderCredential2 = Credential {
            nonce,
            sid,
            message: self.message_type()?,
            in_flight: AtomicBool::new(false),
        }
        .into();
        Ok(tile.into())
    }
}

#[implement(ICredentialProviderCredential2)]
struct Credential {
    nonce: [u8; 32],
    sid: String,
    message: KERB_LOGON_SUBMIT_TYPE,
    in_flight: AtomicBool,
}

impl ICredentialProviderCredential2_Impl for Credential_Impl {
    fn GetUserSid(&self) -> Result<PWSTR> {
        unsafe { SHStrDupW(&HSTRING::from(self.sid.as_str())) }
    }
}

impl ICredentialProviderCredential_Impl for Credential_Impl {
    fn Advise(&self, _: Ref<ICredentialProviderCredentialEvents>) -> Result<()> {
        Ok(())
    }
    fn UnAdvise(&self) -> Result<()> {
        Ok(())
    }
    fn SetSelected(&self) -> Result<BOOL> {
        // 重新选中旧磁贴时不能提交新请求或已过期的请求。
        let current = !self.in_flight.load(Ordering::Acquire)
            && Incoming::open().is_ok_and(|r| r.nonce() == self.nonce && r.sid() == self.sid);
        Ok(current.into())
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
        if index > 1 {
            return Err(E_INVALIDARG.into());
        }
        if state.is_null() || interactive.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            state.write(CPFS_DISPLAY_IN_SELECTED_TILE);
            interactive.write(CPFIS_NONE);
        }
        Ok(())
    }

    fn GetStringValue(&self, index: u32) -> Result<PWSTR> {
        if index != 0 {
            return Err(E_INVALIDARG.into());
        }
        unsafe { SHStrDupW(LABEL) }
    }

    fn GetBitmapValue(&self, _: u32) -> Result<HBITMAP> {
        Err(E_NOTIMPL.into())
    }
    fn GetCheckboxValue(&self, _: u32, _: *mut BOOL, _: *mut PWSTR) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetSubmitButtonValue(&self, index: u32) -> Result<u32> {
        if index != 1 {
            return Err(E_INVALIDARG.into());
        }
        Ok(0)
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
            response.write(CPGSR_NO_CREDENTIAL_FINISHED);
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
        if request.nonce() != self.nonce || request.sid() != self.sid {
            crate::trace!("serialize: stale tile");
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
            Err(error) => {
                crate::trace!("serialize: failed {:#x}", error.code().0);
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
    request.validate(true)?;

    let mut logon = KERB_INTERACTIVE_UNLOCK_LOGON::default();
    logon.Logon.MessageType = message;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[implement(ICredentialProviderEvents)]
    struct Refresh(mpsc::Sender<usize>);

    impl ICredentialProviderEvents_Impl for Refresh_Impl {
        fn CredentialsChanged(&self, context: usize) -> Result<()> {
            self.0
                .send(context)
                .map_err(|_| Error::from_hresult(E_FAIL))
        }
    }

    #[test]
    fn refresh_without_a_readable_request_never_offers_a_credential() -> Result<()> {
        // 只触发测试用事件，不创建登录请求，不加载到系统登录界面。
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
        let result = test_refresh();
        unsafe { CoUninitialize() };
        result
    }

    fn test_refresh() -> Result<()> {
        let (tx, rx) = mpsc::channel();
        let events: ICredentialProviderEvents = Refresh(tx).into();
        let provider: ICredentialProvider = Provider::default().into();
        unsafe {
            provider.SetUsageScenario(CPUS_LOGON, 0)?;
            provider.Advise(&events, 17)?;
            assert!(Incoming::open().is_err());
            crate::handoff::signal_notify()?;
            assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(17));
            provider.UnAdvise()?;
            provider.Advise(&events, 23)?;
            crate::handoff::signal_notify()?;
            assert_eq!(rx.recv_timeout(Duration::from_secs(3)), Ok(23));
            provider.UnAdvise()?;
            let (mut count, mut default, mut automatic) = (1, 0, BOOL::from(true));
            provider.GetCredentialCount(&mut count, &mut default, &mut automatic)?;
            assert_eq!((count, default, automatic.as_bool()), (0, u32::MAX, false));
            assert!(provider.GetCredentialAt(0).is_err());
        }
        Ok(())
    }

    #[test]
    fn provider_supports_account_tiles_with_a_submit_button() -> Result<()> {
        let provider: ICredentialProvider = Provider::default().into();
        provider.cast::<ICredentialProviderSetUserArray>()?;
        unsafe {
            assert_eq!(provider.GetFieldDescriptorCount()?, 2);
            let button = provider.GetFieldDescriptorAt(1)?;
            assert_eq!((*button).dwFieldID, 1);
            assert_eq!((*button).cpft, CPFT_SUBMIT_BUTTON);
            CoTaskMemFree(Some((*button).pszLabel.0.cast()));
            CoTaskMemFree(Some(button.cast()));
            assert!(provider.GetFieldDescriptorAt(2).is_err());
        }
        Ok(())
    }

    #[test]
    fn stale_tile_preserves_its_sid_but_cannot_submit() -> Result<()> {
        let sid = "S-1-5-21-1-2-3-1001";
        let provider = Provider::default();
        assert!(provider.message_type().is_err());
        for (scenario, expected) in [
            (CPUS_LOGON, KerbInteractiveLogon),
            (CPUS_UNLOCK_WORKSTATION, KerbWorkstationUnlockLogon),
        ] {
            provider.scenario.store(scenario.0, Ordering::Release);
            assert_eq!(provider.message_type()?, expected);
        }
        // 模拟 Windows 已枚举过磁贴，但在选中前请求已经失效。
        *provider.enumerated.lock().unwrap() = Some(([7; 32], sid.into()));
        let provider: ICredentialProvider = provider.into();
        let tile =
            unsafe { provider.GetCredentialAt(0)? }.cast::<ICredentialProviderCredential2>()?;
        unsafe {
            let user = tile.GetUserSid()?;
            assert_eq!(user.to_string().unwrap(), sid);
            CoTaskMemFree(Some(user.0.cast()));
            assert_eq!(tile.GetSubmitButtonValue(1)?, 0);
            assert!(tile.GetSubmitButtonValue(0).is_err());
            assert!(!tile.SetSelected()?.as_bool());
            let mut response = CPGSR_RETURN_CREDENTIAL_FINISHED;
            let mut packed = CREDENTIAL_PROVIDER_CREDENTIAL_SERIALIZATION::default();
            let mut text = PWSTR::null();
            let mut icon = CPSI_NONE;
            tile.GetSerialization(&mut response, &mut packed, &mut text, &mut icon)?;
            assert_eq!(response, CPGSR_NO_CREDENTIAL_FINISHED);
            assert!(packed.rgbSerialization.is_null());
        }
        Ok(())
    }
}
