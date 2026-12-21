use anyhow::{Result, bail};
use iroh::EndpointId;
use rc_proto::proto::Msg;
use zeroize::Zeroizing;

use super::credentials::{Credentials, entry_name};

#[derive(Clone)]
pub(crate) struct Offer {
    pub nonce: Vec<u8>,
    pub recipient: Vec<u8>,
    pub account: Vec<u8>,
    pub binding: Vec<u8>,
    pub access: rc_proto::proto::UnlockAccess,
}

#[derive(Clone)]
pub(super) struct ValidatedOffer {
    pub(super) peer: EndpointId,
    pub(super) offer: Offer,
}

/// A failed check never invokes the caller's UI callback or accesses the credential store.
pub(super) fn validate_offer(
    peer: EndpointId,
    offer: Offer,
    session_binding: &[u8],
    read_only: bool,
) -> Option<ValidatedOffer> {
    if read_only
        || offer.binding.len() != session_binding.len()
        || !offer
            .binding
            .iter()
            .zip(session_binding)
            .all(|(a, b)| a == b)
        || offer.nonce.len() != 32
        || offer.recipient.len() != 32
        || offer.account.is_empty()
    {
        return None;
    }
    Some(ValidatedOffer { peer, offer })
}

impl ValidatedOffer {
    #[cfg(test)]
    pub(super) fn stored_password(
        &self,
        credentials: &impl Credentials,
    ) -> Result<Option<Zeroizing<Vec<u8>>>> {
        credentials.read(&entry_name(self.peer, &self.offer.account))
    }

    pub(super) fn submit(self, password: Zeroizing<Vec<u8>>) -> Result<Msg> {
        rc_unlock::validate_password(&password)?;
        let transcript = rc_unlock::transcript(
            &self.offer.nonce,
            &self.offer.recipient,
            &self.offer.account,
            &self.offer.binding,
        );
        let (enc, ciphertext) = rc_unlock::seal(&self.offer.recipient, &transcript, &password)?;
        Ok(Msg::UnlockSubmit {
            nonce: self.offer.nonce,
            enc,
            ciphertext,
        })
    }

    pub(super) fn credential_name(&self) -> String {
        entry_name(self.peer, &self.offer.account)
    }

}

/// Only a rejected sign-in invalidates the stored password. Other failures do not establish that it was wrong.
pub(super) fn handle_result(
    source: Option<&str>,
    status: u8,
    credentials: &impl Credentials,
) -> Result<ResultMessage> {
    match status {
        0 => Ok(ResultMessage::Accepted),
        1 => {
            if let Some(key) = source { credentials.delete(key)?; }
            Ok(ResultMessage::Rejected)
        }
        2 => Ok(ResultMessage::Expired),
        3 => Ok(ResultMessage::Invalid),
        4 => Ok(ResultMessage::WindowsTimeout),
        5 => Ok(ResultMessage::WindowsUnavailable),
        _ => bail!("unknown unlock result status {status}"),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ResultMessage {
    Accepted,
    Rejected,
    Expired,
    Invalid,
    WindowsTimeout,
    WindowsUnavailable,
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
    };

    use anyhow::Result;
    use iroh::SecretKey;

    use super::*;

    #[derive(Default)]
    struct MemoryCredentials {
        entries: RefCell<HashMap<String, Vec<u8>>>,
        reads: Cell<usize>,
        deletes: Cell<usize>,
    }

    impl Credentials for MemoryCredentials {
        fn read(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
            self.reads.set(self.reads.get() + 1);
            Ok(self.entries.borrow().get(name).cloned().map(Zeroizing::new))
        }
        fn write(&self, name: &str, secret: &[u8]) -> Result<()> {
            self.entries
                .borrow_mut()
                .insert(name.to_owned(), secret.to_vec());
            Ok(())
        }
        fn delete(&self, name: &str) -> Result<()> {
            self.deletes.set(self.deletes.get() + 1);
            self.entries.borrow_mut().remove(name);
            Ok(())
        }
    }

    fn offer(binding: &[u8]) -> Offer {
        Offer {
            nonce: vec![1; 32],
            recipient: vec![2; 32],
            account: vec![0, 5],
            binding: binding.to_vec(),
            access: rc_proto::proto::UnlockAccess::Unknown,
        }
    }

    #[test]
    fn invalid_binding_does_not_continue_or_read_credentials() {
        let peer = SecretKey::generate().public();
        let store = MemoryCredentials::default();
        let prompted = Cell::new(false);
        let checked = validate_offer(peer, offer(&[4; 32]), &[3; 32], false);
        if let Some(validated) = checked {
            prompted.set(true);
            let _ = validated.stored_password(&store).unwrap();
        }
        assert!(!prompted.get());
        assert_eq!(store.reads.get(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn unlock_revocation_removes_only_identifiable_records_for_this_pc() {
        let peer = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        let mut accounts = crate::viewer_unlock::Accounts::preview(peer);
        let pending = accounts.pending();
        accounts.entries.push(super::super::credentials::win::Record {
            target: pending.clone(), name: String::new(), active: false, version: 1,
        });
        let (known, unknown, unrelated) = (entry_name(peer, b"A"), entry_name(peer, b"B"), entry_name(other, b"A"));
        let store = MemoryCredentials::default();
        for key in [&known, &unknown, &unrelated, &pending] { store.write(key, b"test").unwrap(); }
        accounts.forget(Some(b"A"), &store).unwrap();
        assert!(!store.contains(&pending).unwrap());
        assert!(!store.contains(&known).unwrap());
        assert!(store.contains(&unknown).unwrap());
        assert!(store.contains(&unrelated).unwrap());
        assert!(store.contains(&format!("v2:{peer}:blocked")).unwrap());
    }

    #[test]
    fn read_only_session_does_not_start_unlock() {
        let peer = SecretKey::generate().public();
        let store = MemoryCredentials::default();
        assert!(validate_offer(peer, offer(&[3; 32]), &[3; 32], true).is_none());
        assert_eq!(store.reads.get(), 0);
    }

    #[test]
    fn only_explicit_sign_in_rejection_invalidates_a_saved_password() {
        let peer = SecretKey::generate().public();
        let store = MemoryCredentials::default();
        let key = entry_name(peer, &[0, 5]);
        for (status, expected) in [
            (2, ResultMessage::Expired), (3, ResultMessage::Invalid),
            (4, ResultMessage::WindowsTimeout), (5, ResultMessage::WindowsUnavailable),
        ] {
            assert_eq!(handle_result(Some(&key), status, &store).unwrap(), expected);
        }
        assert!(handle_result(Some(&key), 255, &store).is_err());
        assert_eq!(store.deletes.get(), 0);
    }
    #[test]
    fn refusal_status_deletes_only_the_matching_saved_password() {
        let peer = SecretKey::generate().public();
        let name = entry_name(peer, &[0, 5]);
        let store = MemoryCredentials::default();
        store.write(&name, b"secret").unwrap();
        assert_eq!(handle_result(None, 1, &store).unwrap(), ResultMessage::Rejected);
        assert_eq!(store.deletes.get(), 0);
        assert_eq!(
            handle_result(Some(&name), 1, &store).unwrap(),
            ResultMessage::Rejected
        );
        assert_eq!(store.deletes.get(), 1);
        assert!(store.read(&name).unwrap().is_none());
    }
}
