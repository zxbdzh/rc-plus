//! First switch from the official Windows service. Never move or recreate its identity.
use super::*;
use crate::{install, store};
use anyhow::ensure;
use std::{collections::BTreeMap, fs};

#[derive(Default, PartialEq, Eq)]
struct Profile {
    id: String,
    devices: BTreeMap<String, bool>,
    relays: Vec<String>,
    settings: String,
}

struct Snapshot {
    profile: Profile,
    online: Vec<String>,
    busy: bool,
}

impl Snapshot {
    fn read() -> Result<Self> {
        // peek 不刷新大厅租约，也不会作废已签发的连接码。
        let reply = crate::pipe::call(crate::node::PIPE, "peek", Duration::from_secs(2))?;
        Self::parse(&reply)
    }

    fn parse(reply: &str) -> Result<Self> {
        let mut profile = Profile::default();
        let mut online = Vec::new();
        let mut busy = false;
        let mut rows = reply.strip_prefix("ok\t").context("service snapshot refused")?.lines();
        let mut me = rows.next().context("empty service snapshot")?.split('\t');
        ensure!(me.next() == Some("me"), "missing service identity");
        profile.id = me.next().filter(|s| !s.is_empty()).context("empty device id")?.to_owned();
        ensure!(me.next() == Some("1"), "not a service node");
        for row in rows {
            let fields: Vec<_> = row.split('\t').collect();
            match fields.as_slice() {
                ["settings", _shown_name, ..] => profile.settings = row.to_owned(),
                ["relay", group, ..] => profile.relays.push(group.to_string()),
                ["dev", id, "1", auto @ ("0" | "1"), _, status, ..] => {
                    profile.devices.insert(id.to_string(), *auto == "1");
                    if *status == "online" { online.push(id.to_string()); }
                }
                ["dev", _, "0", ..] => {} // 临时发现的设备不能作为旧配对的连通证据。
                ["dev" | "relay" | "me", ..] => bail!("unexpected service snapshot"),
                ["hosting" | "asking" | "files-active" | "vdisplay-recovery", ..] => busy = true,
                _ => {}
            }
        }
        ensure!(!profile.settings.is_empty(), "missing service settings");
        Ok(Self { profile, online, busy })
    }

    fn ready(&self) -> Result<()> {
        ensure!(!self.busy, "end remote sessions and transfers before takeover");
        ensure!(self.profile.devices.is_empty() || !self.online.is_empty(),
            "keep at least one previously paired device online during takeover");
        Ok(())
    }

    fn reconnected(&self, next: &Self) -> Result<bool> {
        ensure!(self.profile == next.profile, "device identity, pairing permissions, relay or settings changed");
        Ok(self.profile.devices.is_empty() || self.online.iter().any(|id| next.online.contains(id)))
    }
}

pub(super) struct Source {
    pub(super) version: String,
    key: PathBuf,
    before: Snapshot,
    files: Vec<(PathBuf, &'static str, String)>,
}

fn running_version(target: &Path) -> Result<String> {
    let pid = install::service_pid().context("start the original service before switching versions")?;
    verify_service_image(pid, target)?;
    wait_helper_ready(None, Duration::from_secs(4))
}

pub(crate) fn require_plus_service(target: &Path) -> Result<()> {
    let version = running_version(target)?;
    ensure!(is_plus_version(&version), "首次切换请保持原版服务在线，在本机管理员终端运行 remote-control.exe takeover latest.json");
    Ok(())
}

fn check_version(old: &str, new: &str) -> Result<()> {
    let v = parse_semver(old).context("unknown service version")?;
    ensure!(old == format!("{}.{}.{}", v.major, v.minor, v.patch) && is_newer(new, old),
        "only an older official version can be migrated; use update for later RC Plus upgrades");
    Ok(())
}

impl Source {
    fn read(target: &Path) -> Result<Self> {
        let version = running_version(target)?;
        check_version(&version, APP_VERSION)?;
        let key = install::service_key_path().filter(|p| p.is_absolute()).context("cannot resolve service --key")?;
        let before = Snapshot::read()?;
        before.ready()?;
        let files = Self::fingerprints(&key)?;
        // 不能用 load_key：原文件丢失时它会生成全新身份。
        let raw = zeroize::Zeroizing::new(fs::read(&key)?);
        let id = iroh::SecretKey::from_bytes(raw.as_slice().try_into().context("invalid device key length")?).public();
        ensure!(id.to_string() == before.profile.id, "service identity differs from disk");
        let list = store::Store::load(&store::devices_path(&key)).map_err(|_| anyhow!("unreadable device list"))?;
        let devices = list.listed().map(|d| (d.id.to_string(), d.auto_accept)).collect::<BTreeMap<_, _>>();
        ensure!(devices == before.profile.devices, "pairings differ from disk");
        let settings = store::Settings::try_load(&store::settings_path(&key))?.unwrap_or_default();
        ensure!(settings.relays.iter().map(|g| store::url_list(g)).eq(before.profile.relays.iter().cloned()),
            "relay configuration differs from disk");
        Ok(Self { version, key, before, files })
    }

    fn fingerprints(key: &Path) -> Result<Vec<(PathBuf, &'static str, String)>> {
        let mut files = vec![];
        for (path, name) in [(key.to_owned(), "device.key"), (store::devices_path(key), "devices.txt"),
            (store::settings_path(key), "settings.txt")] {
            if path != key && !path.try_exists()? { continue; }
            ensure!(path.symlink_metadata()?.is_file(), "expected regular service data files");
            let hash = file_sha256(&path)?;
            files.push((path, name, hash));
        }
        Ok(files)
    }

    pub(super) fn verify_files(&self, target: &Path, hash: &str) -> Result<()> {
        ensure!(install::service_exe().as_deref() == Some(target) && install::service_key_path().as_ref() == Some(&self.key)
            && file_sha256(target)? == hash && Self::fingerprints(&self.key)? == self.files,
            "original service or data changed; retry after it settles");
        Ok(())
    }

    pub(super) fn backup(&self, target: &Path, hash: &str) -> Result<()> {
        self.verify_files(target, hash)?;
        ensure!(running_version(target)? == self.version, "service version changed");
        let mut files = vec![(target, "original.exe.bak", hash)];
        files.extend(self.files.iter().map(|(p, name, sum)| (p.as_path(), *name, sum.as_str())));
        let dir = crate::logon_install::backup_service_files(&files)?;
        println!("Protected backup: {}", dir.display());
        // 托盘“退出”会把原版服务也停掉。备份完成后只关闭这一份大厅，不让它继续检查官方更新。
        if let Some(lobby) = crate::lobby::handoff::capture(target)? {
            crate::lobby::handoff::close_for_update(lobby)?;
        }
        let current = Snapshot::read()?;
        current.ready()?;
        ensure!(self.before.reconnected(&current)?, "previous device went offline");
        Ok(())
    }

    pub(super) fn verify_reconnect(&self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if self.before.reconnected(&Snapshot::read()?)? { return Ok(()); }
            ensure!(Instant::now() < deadline, "previous device did not reconnect within 60 seconds");
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

pub(crate) fn run(manifest: &Path, apply: bool) -> Result<()> {
    let release: Manifest = serde_json::from_slice(&fs::read(manifest)?)?;
    verify_manifest(&release)?;
    let exe = install::live_exe()?;
    ensure!(release.version == APP_VERSION && file_sha256(&exe)?.eq_ignore_ascii_case(&release.sha256),
        "this executable does not match the signed release");
    let target = install::service_exe().context("no Windows service installed")?;
    ensure!(target.is_absolute() && target.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        && target.symlink_metadata()?.is_file() && !install::same_file(&exe, &target),
        "run takeover from a separate copy; do not overwrite the original executable");
    let source = Source::read(&target)?;
    let source_had_devices = !source.before.profile.devices.is_empty();
    let state_dir = store::data_dir(&source.key);
    let _ = crate::lobby::handoff::capture(&target)?;
    ensure!(!journal_path(&state_dir).try_exists()? && !with_suffix(&target, ".update-backup").try_exists()?,
        "original update is incomplete");
    println!("{} -> RC Plus {APP_VERSION}; {} paired devices; {} relay groups; target: {}",
        source.version, source.before.profile.devices.len(), source.before.profile.relays.len(), target.display());
    if !apply {
        println!("Preflight only. Keep the paired device online. --apply backs up, closes the lobby and restarts the service.");
        return Ok(());
    }
    ensure!(is_user_admin() && is_interactive_console(), "use an administrator terminal on this computer");
    // 同卷独占新建，绝不覆盖其他更新的暂存文件。复制后仍由现有更新器重新校验。
    let staged = with_suffix(&target, ".plus-new");
    let mut file = fs::File::create_new(&staged)?;
    let result = (|| {
        io::copy(&mut fs::File::open(&exe)?, &mut file)?;
        file.sync_all()?;
        drop(file);
        apply_update_inner(ApplyUpdateArgs {
            target: target.clone(), staged: Some(staged.clone()), expected_sha256: Some(release.sha256),
            pid: 0, service: true, open_lobby: false, expected_version: Some(release.version),
            state_dir: Some(state_dir.clone()), attempt_id: None, takeover: Some(source),
        }, target, state_dir, true)
    })();
    if result.is_err() { let _ = fs::remove_file(staged); }
    result?;
    if !source_had_devices {
        println!("No previous pairings: verified service and profile only.");
    }
    println!("RC Plus is running. Reopen the installed program at its original path.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: &str = "ok\tme\tlocal\t1\t2\nsettings\tPC\t\t1\nrelay\tone\thome\n\
        dev\tknown\t1\t1\tcode\tonline\n\
        dev\tother\t1\t0\t-\toffline\n\
        dev\tvisitor\t0\t0\tlan\tonline\n";

    #[test]
    fn plus_takeover_rejects_unknown_or_newer_versions() {
        assert!(check_version("1.3.6", "1.3.6-1").is_ok());
        for old in ["1.3.6-1", "1.3.7", "1.3.6-rc", "1.3", ""] {
            assert!(check_version(old, "1.3.6-2").is_err());
        }
    }

    #[test]
    fn plus_takeover_must_see_the_same_previously_online_peer() {
        let old = Snapshot::parse(BEFORE).unwrap();
        old.ready().unwrap();
        let stale = BEFORE.replace("code\tonline", "code\toffline");
        let gone = Snapshot::parse(&stale).unwrap();
        assert!(gone.ready().is_err()); // LAN visitor doesn't count
        let other = Snapshot::parse(&stale.replace("-\toffline", "-\tonline")).unwrap();
        assert!(!old.reconnected(&other).unwrap());
        let fresh = Snapshot::parse(&BEFORE.replace("home", "wait").replace("code", "lan")).unwrap();
        assert!(old.reconnected(&fresh).unwrap());
        let empty = Snapshot::parse("ok\tme\tlocal\t1\nsettings\tPC\n").unwrap();
        assert!(empty.reconnected(&empty).unwrap());
    }

    #[test]
    fn plus_takeover_blocks_active_use_and_profile_drift() {
        for busy in ["asking\tx", "hosting\tx", "files-active", "vdisplay-recovery"] {
            assert!(Snapshot::parse(&format!("{BEFORE}{busy}")).unwrap().ready().is_err());
        }
        assert!(Snapshot::parse("ok\tme\tlocal\t0\nsettings\tPC").is_err());
        assert!(Snapshot::parse("err\tservice unavailable").is_err());
        let old = Snapshot::parse(BEFORE).unwrap();
        for (a, b) in [("local", "new"), ("known", "new"), ("1\t1\tcode", "1\t0\tcode"), ("one", "two"), ("PC", "other")] {
            let changed = Snapshot::parse(&BEFORE.replace(a, b)).unwrap();
            assert!(old.reconnected(&changed).is_err());
        }
    }

    #[test]
    fn plus_takeover_never_creates_an_identity_or_ignores_a_changed_file() {
        let dir = std::env::temp_dir().join(format!("rc-plus-{}-{}", std::process::id(), now_unix()));
        fs::create_dir(&dir).unwrap();
        let key = dir.join("custom.key");
        assert!(Source::fingerprints(&key).is_err());
        assert!(!key.exists());
        fs::write(&key, [1u8; 32]).unwrap();
        let initial = Source::fingerprints(&key).unwrap();
        assert_eq!(initial.len(), 1);
        fs::write(dir.join("devices.txt"), "test").unwrap();
        fs::write(dir.join("settings.txt"), "test").unwrap();
        let files = Source::fingerprints(&key).unwrap();
        assert_eq!(files.len(), 3);
        fs::write(dir.join("settings.txt"), "changed").unwrap();
        assert_ne!(files, Source::fingerprints(&key).unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn plus_takeover_interrupted_start_never_retires_the_backup() {
        let json = r#"{"old_sha256":"a","new_sha256":"b","old_version":"1.3.6","expected_version":"1.3.6-1","service":true}"#;
        let mut state: UpdateState = serde_json::from_str(json).unwrap();
        assert!(!state.takeover);
        let exe = std::env::current_exe().unwrap();
        state.takeover = true;
        state.new_sha256 = file_sha256(&exe).unwrap();
        assert!(!confirm_interrupted_start(&exe, &state, exe.parent().unwrap()).unwrap());
    }
}
