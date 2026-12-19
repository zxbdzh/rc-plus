use anyhow::Result;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// The digest is scoped to this authenticated peer and exact account. Never use an account display name.
pub(super) fn entry_name(peer: iroh::EndpointId, account: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(peer.to_string().as_bytes());
    hash.update([0]);
    hash.update(account);
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(super) trait Credentials {
    fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>>;
    fn contains(&self, name: &str) -> Result<bool> { Ok(self.read(name)?.is_some()) }
    /// Replace exactly this peer/account entry, never another account's entry.
    fn write(&self, name: &str, secret: &[u8]) -> Result<()>;
    /// Deleting an already absent entry succeeds. Backend errors are not absence.
    fn delete(&self, name: &str) -> Result<()>;
}

pub(super) struct SystemCredentials;
const SERVICE: &str = "remote-control.unlock";

#[cfg(not(windows))]
impl Credentials for SystemCredentials {
    fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        match keyring::Entry::new(SERVICE, name)?.get_secret() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn write(&self, name: &str, secret: &[u8]) -> Result<()> {
        Ok(keyring::Entry::new(SERVICE, name)?.set_secret(secret)?)
    }

    fn delete(&self, name: &str) -> Result<()> {
        match keyring::Entry::new(SERVICE, name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(err) => Err(err.into()),
        }
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::{
        Win32::{
            Foundation::ERROR_NOT_FOUND,
            Security::Credentials::{
                CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
                CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
            },
        },
        core::{PCWSTR, PWSTR},
    };

    fn target(name: &str) -> Vec<u16> {
        format!("{SERVICE}:{name}")
            .encode_utf16()
            .chain([0])
            .collect()
    }

    impl Credentials for SystemCredentials {
        fn contains(&self, name: &str) -> Result<bool> {
            let mut raw = std::ptr::null_mut();
            let target = target(name);
            match unsafe { CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut raw) } {
                Ok(()) => { unsafe { CredFree(raw.cast()) }; Ok(true) }
                Err(err) if err.code() == ERROR_NOT_FOUND.to_hresult() => Ok(false),
                Err(err) => Err(err.into()),
            }
        }
        fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
            let mut raw = std::ptr::null_mut();
            let target = target(name);
            match unsafe { CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut raw) } {
                Ok(()) => {
                    let cred = unsafe { &*raw };
                    let mut secret = Zeroizing::new(Vec::new());
                    if cred.CredentialBlobSize != 0 {
                        let blob = unsafe {
                            std::slice::from_raw_parts(
                                cred.CredentialBlob,
                                cred.CredentialBlobSize as usize,
                            )
                        };
                        secret.extend_from_slice(blob);
                    }
                    unsafe { CredFree(raw.cast()) };
                    Ok(Some(secret))
                }
                Err(err) if err.code() == ERROR_NOT_FOUND.to_hresult() => Ok(None),
                Err(err) => Err(err.into()),
            }
        }

        fn write(&self, name: &str, secret: &[u8]) -> Result<()> {
            anyhow::ensure!(secret.len() <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize);
            let mut target = target(name);
            let cred = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: PWSTR(target.as_mut_ptr()),
                CredentialBlobSize: secret.len() as u32,
                CredentialBlob: secret.as_ptr().cast_mut(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                ..Default::default()
            };
            Ok(unsafe { CredWriteW(&cred, 0) }?)
        }

        fn delete(&self, name: &str) -> Result<()> {
            let target = target(name);
            match unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) } {
                Ok(()) => Ok(()),
                Err(err) if err.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
                Err(err) => Err(err.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use iroh::SecretKey;
    use sha2::{Digest, Sha256};

    use super::entry_name;

    #[test]
    fn entry_name_uses_canonical_peer_nul_and_raw_account_bytes() {
        let peer = SecretKey::generate().public();
        let account = [0, 5, 1, 2];
        let mut material = peer.to_string().into_bytes();
        material.push(0);
        material.extend_from_slice(&account);
        assert_eq!(
            entry_name(peer, &account),
            Sha256::digest(material)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        assert_ne!(entry_name(peer, &account), entry_name(peer, &[0, 5, 1, 3]));
    }
}
