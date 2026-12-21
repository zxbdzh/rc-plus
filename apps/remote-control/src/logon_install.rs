//! Install the SYSTEM-loaded sidecar without trusting the application's launch directory at runtime.

use std::{
    ffi::OsString,
    fs::{self, File},
    io::Write,
    mem::size_of,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GENERIC_WRITE, HANDLE, HLOCAL},
        Security::{
            ACCESS_ALLOWED_ACE, ACL,
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
                SE_FILE_OBJECT,
            },
            DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorControl, IsWellKnownSid,
            OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_DACL_PROTECTED,
            SECURITY_ATTRIBUTES, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, CREATE_NEW, CreateDirectoryW, CreateFileW, FILE_ALL_ACCESS,
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
            GetFileInformationByHandle, OPEN_EXISTING, READ_CONTROL,
        },
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    },
    core::{HSTRING, Owned, w},
};

use crate::reg::{HKEY_LOCAL_MACHINE, Key, delete_tree};

const DLL: &str = "rc_logon.dll";
const CP_NAME: &str = "Remote Control";
const INSTALL_RECORD: &str = r"SOFTWARE\RemoteControl.Logon";

fn registration_keys() -> (String, String) {
    let clsid = rc_logon::CLSID_TEXT;
    (
        format!(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Authentication\Credential Providers\{clsid}"
        ),
        format!(r"SOFTWARE\Classes\CLSID\{clsid}"),
    )
}

fn program_files() -> Result<PathBuf> {
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None)? };
    let base = PathBuf::from(OsString::from_wide(unsafe { raw.as_wide() }));
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    Ok(base)
}

fn installed_path() -> Result<PathBuf> {
    Ok(program_files()?.join(CP_NAME).join("logon").join(DLL))
}

fn locked_descriptor() -> Result<Owned<HLOCAL>> {
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)"),
            1,
            &mut sd,
            None,
        )?
    };
    Ok(unsafe { Owned::new(HLOCAL(sd.0)) })
}

fn attributes(sd: &Owned<HLOCAL>) -> SECURITY_ATTRIBUTES {
    SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    }
}

fn file_info(handle: HANDLE, directory: bool) -> Result<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info)? };
    ensure!(
        info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
        "reparse point refused"
    );
    ensure!(
        (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0) == directory,
        "unexpected object type"
    );
    ensure!(
        directory || info.nNumberOfLinks == 1,
        "hard-linked DLL refused"
    );
    Ok(())
}

fn verify_locked(handle: HANDLE) -> Result<()> {
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut sd),
        )
        .ok()?;
        let _sd = Owned::new(HLOCAL(sd.0));
        let mut flags = 0;
        GetSecurityDescriptorControl(sd, &mut flags, &mut 0)?;
        ensure!(
            IsWellKnownSid(owner, WinLocalSystemSid).as_bool()
                || IsWellKnownSid(owner, WinBuiltinAdministratorsSid).as_bool(),
            "owner is not SYSTEM or Administrators"
        );
        ensure!(
            flags & SE_DACL_PROTECTED.0 != 0 && !dacl.is_null() && (*dacl).AceCount == 2,
            "expected an explicit two-entry DACL"
        );
        let (mut system, mut admins) = (false, false);
        for index in 0..2 {
            let mut entry = std::ptr::null_mut();
            GetAce(dacl, index, &mut entry)?;
            let ace = &*entry.cast::<ACCESS_ALLOWED_ACE>();
            ensure!(
                ace.Header.AceType == 0
                    && ace.Header.AceFlags == 0
                    && ace.Mask == FILE_ALL_ACCESS.0,
                "expected an explicit full-control allow ACE"
            );
            let sid = PSID(std::ptr::addr_of!(ace.SidStart).cast_mut().cast());
            system |= IsWellKnownSid(sid, WinLocalSystemSid).as_bool();
            admins |= IsWellKnownSid(sid, WinBuiltinAdministratorsSid).as_bool();
        }
        ensure!(system && admins, "unexpected DACL trustee");
    }
    Ok(())
}

fn open_path(path: &Path, directory: bool) -> Result<Owned<HANDLE>> {
    let handle = unsafe {
        Owned::new(CreateFileW(
            &HSTRING::from(path.as_os_str()),
            READ_CONTROL.0 | FILE_READ_ATTRIBUTES.0,
            FILE_SHARE_READ,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )?)
    };
    file_info(*handle, directory).with_context(|| format!("check {}", path.display()))?;
    Ok(handle)
}

fn verify_path(path: &Path, directory: bool) -> Result<Owned<HANDLE>> {
    let handle = open_path(path, directory)?;
    verify_locked(*handle).with_context(|| format!("check owner and ACL of {}", path.display()))?;
    Ok(handle)
}

fn optional<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e)
            if e.downcast_ref::<windows::core::Error>()
                .is_some_and(|e| matches!(e.code().0 as u32, 0x80070002 | 0x80070003)) =>
        {
            Ok(None)
        }
        Err(e)
            if e.downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn create_locked(path: &Path, sa: &SECURITY_ATTRIBUTES) -> Result<Owned<HANDLE>> {
    match unsafe { CreateDirectoryW(&HSTRING::from(path.as_os_str()), Some(sa)) } {
        Ok(()) => {}
        Err(e) if e.code() == ERROR_ALREADY_EXISTS.to_hresult() => {}
        Err(e) => return Err(e.into()),
    }
    verify_path(path, true)
}

// 迁移备份也包含本机身份，目录与每个文件都显式限制为 SYSTEM / 管理员。
// 不继承用户可写的程序目录权限，也不允许重用或覆盖旧备份。
pub(crate) fn backup_service_files(files: &[(&Path, &str, &str)]) -> Result<PathBuf> {
    let root = program_files()?;
    let _root = open_path(&root, true)?;
    let app = root.join(CP_NAME);
    let sd = locked_descriptor()?;
    let sa = attributes(&sd);
    let _app = create_locked(&app, &sa)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis();
    let dir = app.join(format!("before-plus-{stamp}"));
    unsafe { CreateDirectoryW(&HSTRING::from(dir.as_os_str()), Some(&sa))? };
    let _dir = verify_path(&dir, true)?;
    for &(src, name, hash) in files {
        ensure!(matches!(name, "original.exe.bak" | "device.key" | "devices.txt" | "settings.txt"), "invalid backup entry");
        let path = dir.join(name);
        let mut file = new_locked_file(&path, &sa)?;
        std::io::copy(&mut File::open(src)?, &mut file)?;
        file.sync_all()?;
        drop(file);
        let _checked = verify_path(&path, false)?;
        ensure!(crate::update::file_sha256(&path)? == hash, "service data changed during backup");
    }
    Ok(dir)
}

fn new_locked_file(path: &Path, sa: &SECURITY_ATTRIBUTES) -> Result<File> {
    let raw = unsafe {
        CreateFileW(
            &HSTRING::from(path.as_os_str()),
            GENERIC_WRITE.0 | READ_CONTROL.0,
            Default::default(),
            Some(sa),
            CREATE_NEW,
            FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )?
    };
    let file = unsafe { File::from_raw_handle(raw.0) };
    file_info(HANDLE(file.as_raw_handle()), false)?;
    verify_locked(HANDLE(file.as_raw_handle()))?;
    Ok(file)
}

fn stage_dll(exe: &Path, dest: &Path) -> Result<()> {
    // 自用版更新只有一个已验签的 EXE，内嵌同一构建的 DLL，不依赖旁边的旧文件。
    #[cfg(plus_bundled_logon)]
    let bytes = {
        let _ = exe;
        &include_bytes!(env!("RC_PLUS_LOGON_DLL"))[..]
    };
    #[cfg(not(plus_bundled_logon))]
    let bytes = fs::read(exe.with_file_name(DLL))
        .context("read rc_logon.dll beside the service executable")?;
    if let Some(pin) = option_env!("RC_LOGON_DLL_SHA256") {
        let hash = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        ensure!(
            hash.eq_ignore_ascii_case(pin),
            "rc_logon.dll SHA-256 does not match the build pin"
        );
    } else {
        crate::log!(
            "rc_logon.dll has no build pin: the DLL and service exe share a trust boundary; anyone who can write the exe directory can already replace the SYSTEM service exe"
        );
    }
    let logon = dest.parent().unwrap();
    let app = logon.parent().unwrap();
    let _program_files = open_path(app.parent().unwrap(), true)?;
    let sd = locked_descriptor()?;
    let sa = attributes(&sd);
    let _app = create_locked(app, &sa)?;
    let _logon = create_locked(logon, &sa)?;
    let _ = optional(verify_path(dest, false))?;

    let stage = dest.with_extension("installing");
    if optional(verify_path(&stage, false))?.is_some() {
        fs::remove_file(&stage)?;
    }
    let mut file = new_locked_file(&stage, &sa)?;
    let result = (|| -> Result<()> {
        file.write_all(&bytes)?;
        file.sync_all()?;
        verify_locked(HANDLE(file.as_raw_handle()))?;
        drop(file);
        match fs::rename(&stage, dest) {
            Ok(()) => {}
            // LogonUI 映射着已注册的 DLL 时无法替换；旧副本仍受保护且已注册，等下次启动再刷新。
            Err(e) if in_use(&e) && verify_path(dest, false).is_ok() => {
                let _ = fs::remove_file(&stage);
                crate::log!(
                    "installed logon component is in use; keeping the current copy until it can be replaced"
                );
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&stage);
    }
    result
}

// 映射中的 DLL 无法覆盖（访问被拒/占用）；此时当前副本仍是已注册的受保护文件。
fn in_use(e: &std::io::Error) -> bool {
    matches!(e.raw_os_error(), Some(5 | 32))
}

pub(crate) fn register(exe: &Path) -> Result<()> {
    let (provider, clsid) = registration_keys();
    let path = installed_path()?;
    let registered_path = path.to_str().context("non-Unicode Program Files path")?;
    // Save the prior absence before touching the registry. Never replace another registration.
    if let Some(record) =
        optional(Key::open(HKEY_LOCAL_MACHINE, INSTALL_RECORD).map_err(Into::into))?
    {
        ensure!(
            record.text("Path")? == registered_path,
            "credential provider install record disagrees with Program Files"
        );
    } else {
        for key in [&provider, &clsid] {
            ensure!(
                optional(Key::open(HKEY_LOCAL_MACHINE, key).map_err(Into::into))?.is_none(),
                "credential provider CLSID is already registered without an install record"
            );
        }
    }
    stage_dll(exe, &path)?;
    Key::create(HKEY_LOCAL_MACHINE, INSTALL_RECORD)?.set_text("Path", registered_path)?;
    let inproc = Key::create(HKEY_LOCAL_MACHINE, &format!(r"{clsid}\InprocServer32"))?;
    inproc.set_text("", registered_path)?;
    inproc.set_text("ThreadingModel", "Apartment")?;
    Key::create(HKEY_LOCAL_MACHINE, &provider)?.set_text("", CP_NAME)?;
    Ok(())
}

pub(crate) fn installed() -> bool {
    let (provider, clsid) = registration_keys();
    let Ok(path) = installed_path() else {
        return false;
    };
    Key::open(HKEY_LOCAL_MACHINE, &provider)
        .and_then(|k| k.text(""))
        .is_ok_and(|v| v == CP_NAME)
        && Key::open(HKEY_LOCAL_MACHINE, &format!(r"{clsid}\InprocServer32"))
            .and_then(|k| k.text(""))
            .is_ok_and(|v| path.to_str() == Some(&v))
        && verify_path(&path, false).is_ok()
}

#[cfg(plus_bundled_logon)]
pub(crate) fn refresh_installed() -> Result<()> {
    // 仅刷新已注册的自用组件；升级不代替用户安装或授权解锁。
    // installed() 会验证 DLL 存在，文件丢失时它恒为 false，等于永不修复，所以
    // 这里改看安装记录：记录在、CLSID 仍指向我们的路径，就说明用户装过、只是文件没了。
    let (_, clsid) = registration_keys();
    let dest = installed_path()?;
    let ours = Key::open(HKEY_LOCAL_MACHINE, INSTALL_RECORD).is_ok()
        && Key::open(HKEY_LOCAL_MACHINE, &format!(r"{clsid}\InprocServer32"))
            .and_then(|k| k.text(""))
            .is_ok_and(|v| dest.to_str() == Some(&v));
    if ours {
        let bytes = fs::read(&dest).unwrap_or_default();
        if bytes.as_slice() != &include_bytes!(env!("RC_PLUS_LOGON_DLL"))[..] {
            stage_dll(&std::env::current_exe()?, &dest)?;
            crate::log!("restored the Windows unlock credential provider");
        }
    }
    Ok(())
}

pub(crate) fn unregister() -> Result<()> {
    let Some(record) = optional(Key::open(HKEY_LOCAL_MACHINE, INSTALL_RECORD).map_err(Into::into))?
    else {
        return Ok(());
    };
    let path = installed_path()?;
    ensure!(
        path.to_str() == Some(&record.text("Path")?),
        "credential provider install record disagrees with Program Files"
    );
    let (provider, clsid) = registration_keys();
    for key in [&provider, &clsid] {
        optional(delete_tree(HKEY_LOCAL_MACHINE, key).map_err(Into::into))?;
    }
    let logon = path.parent().unwrap();
    let app = logon.parent().unwrap();
    if let Some(_app) = optional(verify_path(app, true))?
        && let Some(_logon) = optional(verify_path(logon, true))?
    {
        for file in [&path, &path.with_extension("installing")] {
            if optional(verify_path(file, false))?.is_some() {
                fs::remove_file(file)?;
            }
        }
    }
    // Don't remove unrelated files or directories.
    let _ = fs::remove_dir(logon);
    let _ = fs::remove_dir(app);
    drop(record);
    delete_tree(HKEY_LOCAL_MACHINE, INSTALL_RECORD)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::in_use;

    #[test]
    fn only_locked_or_shared_targets_keep_the_installed_copy() {
        for code in [5, 32] {
            assert!(in_use(&std::io::Error::from_raw_os_error(code)));
        }
        for code in [2, 87] {
            assert!(!in_use(&std::io::Error::from_raw_os_error(code)));
        }
    }
}
