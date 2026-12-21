//! 每台电脑一份待核对密码。显示名仅用于核对，自动解锁始终按设备和账号的精确编号匹配。
use anyhow::{Result, ensure};
use iroh::EndpointId;
use rc_proto::proto::UnlockAccess;
use zeroize::Zeroizing;
use super::{credentials::{Credentials, SystemCredentials, win::{self, Record}}, flow::{self, ValidatedOffer}};
use crate::{i18n::tr, store};

fn locked<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    store::with_file_lock(&crate::net::default_key_path().with_file_name("viewer-unlock"), f)
}
fn prefix(peer: EndpointId) -> String { format!("v2:{peer}:") }
fn legacy_key(s: &str) -> bool { s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()) }

#[derive(PartialEq, Eq)]
pub(crate) struct Accounts {
    pub peer: EndpointId,
    pub entries: Vec<Record>,
    // 旧记录没有设备索引。撤权后保留墓碑，重新配对也不能恢复这些旧记录。
    revoked: Option<Record>,
}

impl Accounts {
    #[cfg(test)]
    pub(crate) fn preview(peer: EndpointId) -> Self { Self { peer, entries: vec![], revoked: None } }
    pub fn load(peer: EndpointId) -> Result<Self> {
        let root = prefix(peer);
        let mut entries = win::records(&root)?;
        let revoked = entries.iter().find(|r| r.target == format!("{root}blocked")).cloned();
        entries.retain(|r| r.target.strip_prefix(&root).is_some_and(|k| k == "pending" || legacy_key(k)));
        Ok(Self { peer, entries, revoked })
    }
    pub fn pending(&self) -> String { format!("{}pending", prefix(self.peer)) }
    pub fn get(&self, key: &str) -> Option<&Record> { self.entries.iter().find(|r| r.target == key) }

    fn check_current(&self, current: &Self) -> Result<()> {
        ensure!(self == current, "{}", tr("解锁设置已变化，请重试", "Unlock settings changed. Try again."));
        Ok(())
    }

    // 大厅和远控窗口是两个进程。验证期间可能发生改密、删除或撤权，旧回执不得覆盖新决定。
    pub fn checked<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        locked(|| {
            self.check_current(&Self::load(self.peer)?)?;
            f()
        })
    }
    pub fn delete(&self, key: &str) -> Result<()> {
        ensure!(self.get(key).is_some());
        self.checked(|| SystemCredentials.delete(key))
    }
    pub fn replace(&self, key: &str, secret: &[u8]) -> Result<()> {
        rc_unlock::validate_password(secret)?;
        let label = match self.get(key) {
            Some(r) => &r.name[..],
            None => { ensure!(key == self.pending()); "" }
        };
        self.checked(|| win::save(key, label, false, secret))
    }

    pub(super) fn forget(&self, account: Option<&[u8]>, store: &impl Credentials) -> Result<()> {
        store.write(&format!("{}blocked", prefix(self.peer)), b"1")?;
        for r in &self.entries { store.delete(&r.target)?; }
        // 明确撤权的邀请带有当前账号，可精确删除这条旧记录；其余旧记录只阻止复用。
        if let Some(account) = account {
            store.delete(&super::credentials::entry_name(self.peer, account))?;
        }
        Ok(())
    }
}

pub(crate) fn forget_peer(peer: EndpointId, account: Option<&[u8]>) -> Result<()> {
    locked(|| Accounts::load(peer)?.forget(account, &SystemCredentials))
}

pub(crate) fn clear_legacy() -> Result<()> {
    locked(|| {
        for r in win::records("")?.into_iter().filter(|r| legacy_key(&r.target)) { SystemCredentials.delete(&r.target)?; }
        Ok(())
    })
}

pub(super) struct Plan {
    pub accounts: Accounts,
    pub source: Option<String>,
    pub label: Option<String>,
    pub automatic: bool,
    pub remember: bool,
    legacy: String,
    bound: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unlock_only_matching_active_and_trusted_records_can_be_automatic() {
        let peer = iroh::SecretKey::generate().public();
        let key = super::super::credentials::entry_name(peer, b"A");
        let access = UnlockAccess::Trusted { name: "account".into(), initial: true };
        let plan = |record: &str, active: bool, access: &UnlockAccess, listed: bool| {
            let entry = Record { target: format!("{}{record}", prefix(peer)), name: "account".into(), active, version: 1 };
            Plan::select(Accounts { peer, entries: vec![entry], revoked: None }, key.clone(), access, listed, false)
        };
        assert!(plan(&key, true, &access, true).automatic);
        assert!(!plan(&key, false, &access, true).automatic);
        assert!(!plan(&key, true, &access, false).automatic);
        assert!(!plan(&key, true, &UnlockAccess::Unknown, true).automatic);
        assert!(plan(&key, true, &UnlockAccess::NotGranted, true).source.is_none());
        let other = super::super::credentials::entry_name(peer, b"B");
        assert!(plan(&other, true, &access, true).source.is_none());
        let pending = plan("pending", false, &access, true);
        assert!(pending.remember && !pending.automatic);
        assert!(plan("pending", false, &UnlockAccess::Unknown, true).source.is_none());
    }

    #[test]
    fn unlock_late_reply_cannot_restore_forgotten_or_replaced_password() {
        let peer = iroh::SecretKey::generate().public();
        let preset = Record { target: format!("{}pending", prefix(peer)), name: String::new(), active: false, version: 1 };
        let before = Accounts { peer, entries: vec![preset.clone()], revoked: None };
        let mut now = Accounts { peer, entries: vec![], revoked: None };
        assert!(before.check_current(&now).is_err());
        now.entries.push(Record { version: 2, ..preset });
        assert!(before.check_current(&now).is_err());
        now.entries[0].version = 1;
        assert!(before.check_current(&now).is_ok());
        now.revoked = Some(Record { target: format!("{}blocked", prefix(peer)), name: String::new(), active: false, version: 3 });
        assert!(before.check_current(&now).is_err());
    }

    #[test]
    fn unlock_legacy_needs_opt_in_and_cannot_return_after_repairing() {
        let peer = iroh::SecretKey::generate().public();
        let access = UnlockAccess::Trusted { name: "account".into(), initial: true };
        let key = super::super::credentials::entry_name(peer, b"A");
        let select = |revoked| Plan::select(Accounts { peer, entries: vec![], revoked }, key.clone(), &access, true, true);
        let old = select(None);
        assert!(!old.automatic && !old.remember);
        assert_eq!(old.source, Some(key.clone()));
        let blocked = Record { target: format!("{}blocked", prefix(peer)), name: String::new(), active: false, version: 2 };
        assert!(select(Some(blocked)).source.is_none());
        assert!(legacy_key(&key));
        assert!(!legacy_key(&format!("{}{key}", prefix(peer))));
    }
}
impl Plan {
    pub fn for_offer(offer: &ValidatedOffer, listed: bool) -> Result<Self> {
        let key = offer.credential_name();
        let access = &offer.offer.access;
        let accounts = Accounts::load(offer.peer)?;
        let legacy = accounts.revoked.is_none() && !matches!(access, UnlockAccess::NotGranted) && SystemCredentials.contains(&key)?;
        Ok(Self::select(accounts, key, access, listed, legacy))
    }

    fn select(accounts: Accounts, legacy: String, access: &UnlockAccess, listed: bool, has_old: bool) -> Self {
        let bound = format!("{}{legacy}", prefix(accounts.peer));
        let label = match access {
            UnlockAccess::Trusted { name, .. } if listed && !name.trim().is_empty() => Some(name.clone()),
            _ => None,
        };
        let record = accounts.get(&bound);
        let automatic = label.is_some() && matches!(access, UnlockAccess::Trusted { initial: true, .. }) && record.is_some_and(|r| r.active);
        let source = match record {
            _ if matches!(access, UnlockAccess::NotGranted) => None,
            Some(r) => (r.active || label.is_some()).then(|| bound.clone()),
            None if has_old && accounts.revoked.is_none() => Some(legacy.clone()),
            None if label.is_some() && accounts.get(&accounts.pending()).is_some() => Some(accounts.pending()),
            _ => None,
        };
        let remember = label.is_some() && source.as_ref().is_some_and(|s| *s != legacy);
        Self { accounts, source, label, automatic, remember, legacy, bound }
    }

    pub fn checked<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.accounts.checked(|| {
            // 清空旧密码不会改变新索引，发送和绑定前须单独复核旧条目。
            if self.source.as_ref() == Some(&self.legacy) {
                ensure!(SystemCredentials.contains(&self.legacy)?, "{}", tr("密码已移除", "Password removed"));
            }
            f()
        })
    }

    pub fn read(&self) -> Result<Zeroizing<Vec<u8>>> {
        self.accounts.checked(|| SystemCredentials.read(self.source.as_deref().unwrap())?.ok_or_else(|| anyhow::anyhow!("{}", tr("密码已移除", "Password removed"))))
    }

    pub fn finish(&self, status: u8, to_save: Option<&[u8]>) -> Result<flow::ResultMessage> {
        let save = status == 0 && self.remember && to_save.is_some();
        if !save && status != 1 { return flow::handle_result(None, status, &SystemCredentials); }
        self.checked(|| {
            if save {
                let label = self.label.as_deref().unwrap();
                SystemCredentials.delete(&self.legacy)?;
                win::save(&self.bound, label, true, to_save.unwrap())?;
                if self.source.as_ref() == Some(&self.accounts.pending()) { SystemCredentials.delete(&self.accounts.pending())?; }
            }
            flow::handle_result(self.source.as_deref(), status, &SystemCredentials)
        })
    }
}
