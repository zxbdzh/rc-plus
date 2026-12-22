//! Windows 大厅双栏：一次连接只处理一个相对路径，不使用收件箱、离线队列或公共目录。
use super::*;
use std::{path::Path, sync::mpsc};

#[derive(Debug)]
pub(crate) struct Work {
    pub action: Action,
    pub reply: mpsc::Sender<Result<Outcome>>,
}

#[derive(Debug)]
pub(crate) enum Action {
    List(FilePath),
    Send(PathBuf, FilePath),
    Fetch(FilePath, PathBuf),
}

#[derive(Debug)]
pub(crate) enum Outcome {
    Entries(Vec<Offer>),
    Saved(String),
}

pub(crate) fn check_root(path: &str) -> Result<()> {
    let path = Path::new(path);
    ensure!(path.file_name().is_some(), "请选择文件夹，不能共享整个磁盘");
    Dir::open(path, false)?;
    Ok(())
}

pub(crate) fn list(path: &Path) -> Result<Vec<Offer>> {
    let (entries, _) = Dir::open(path, false)?.entries()?;
    let mut items: Vec<_> = entries.into_iter().map(|(name, folder, len)| Offer {
        name, len, kind: if folder { EntryKind::Directory } else { EntryKind::File }, id: 0, modified_ms: 0,
    }).collect();
    items.sort_by_cached_key(|e| (e.kind != EntryKind::Directory, e.name.to_lowercase()));
    Ok(items)
}

fn filename(path: &Path) -> Result<String> {
    Ok(path.file_name().and_then(|v| v.to_str()).context("invalid file name")?.to_owned())
}

pub(crate) async fn execute(conn: &Connection, action: Action) -> Result<Outcome> {
    match action {
        Action::List(path) => {
            let (mut out, mut input, mut page) = client::start(conn, Request::ListShared(path)).await?;
            out.finish()?;
            let mut entries = Vec::new();
            while let Reply::Listing(batch) = page {
                ensure!(!batch.is_empty() && entries.len() + batch.len() <= 100_000, "directory too large");
                for entry in &batch {
                    ensure!(entry.kind != EntryKind::Text, "invalid file entry");
                    platform::validate(&entry.name)?;
                }
                entries.extend(batch);
                page = Reply::decode(read(&mut input).await?)?;
            }
            ensure!(page == Reply::Done, "cannot read shared folder");
            Ok(Outcome::Entries(entries))
        }
        Action::Send(local, folder) => {
            let file = child(&folder, &filename(&local)?)?;
            let (mut source, stamp) = Dir::source(&local)?;
            let (mut out, mut input, ready) = client::start(conn, Request::WriteShared { file, len: stamp.len }).await?;
            ensure!(matches!(ready, Reply::Ready { len, resume_offset: 0, .. } if len == stamp.len), "upload refused");
            send_file(&mut out, &mut source, &stamp, 0, |_| {}).await?;
            out.finish()?;
            let Reply::Stored { file } = Reply::decode(read(&mut input).await?)? else { bail!("upload not confirmed") };
            Ok(Outcome::Saved(file.relative))
        }
        Action::Fetch(file, folder) => {
            // 本地目标名来自用户选中的那一行，绝不使用对端回传的路径。
            let name = file.relative.rsplit('/').next().context("missing file name")?;
            platform::validate(name)?;
            let target = folder.join(name);
            let (mut out, mut input, ready) = client::start(conn, Request::ReadShared(file)).await?;
            out.finish()?;
            let Reply::Ready { len, resume_offset: 0, .. } = ready else { bail!("download refused") };
            let mut part = Part::create(&target, len)?;
            receive_file(&mut input, Some(&mut part), len, 0, |_| {}).await?;
            part.sync(len)?;
            Ok(Outcome::Saved(filename(&part.publish()?)?))
        }
    }
}

pub(crate) async fn serve(conn: Connection, service: bool, root: String, valid: impl Fn() -> bool + Send + 'static) -> Result<()> {
    let (mut out, mut input) = timeout(IO_WAIT, conn.accept_bi()).await??;
    let request = Request::decode(read(&mut input).await?)?;
    let rt = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        // 整次访问固定在登录用户的线程上；服务模式不得退回 SYSTEM 或默认下载目录。
        crate::term_proc::as_file_user(service, |_| rt.block_on(async {
            let allowed = || conn.close_reason().is_none() && valid();
            ensure!(allowed(), "file access revoked");
            check_root(&root)?;
            let root = Path::new(&root);
            let transfer = async {
                match request {
                    Request::ListShared(dir) => {
                        let entries = list(&platform::resolve(root, &dir.relative)?)?;
                        for batch in entries.chunks(MAX_OFFERS) {
                            ensure!(allowed(), "file access revoked");
                            reply(&mut out, Reply::Listing(batch.to_vec())).await?;
                        }
                        reply(&mut out, Reply::Done).await?;
                    }
                    Request::ReadShared(file) => {
                        let (mut source, stamp) = Dir::source(&platform::resolve(root, &file.relative)?)?;
                        reply(&mut out, Reply::Ready { len: stamp.len, modified_ms: 0, resume_offset: 0 }).await?;
                        send_file(&mut out, &mut source, &stamp, 0, |_| {}).await?;
                    }
                    Request::WriteShared { file, len } => {
                        ensure!(!file.relative.is_empty(), "missing destination name");
                        let mut part = Part::create(&platform::resolve(root, &file.relative)?, len)?;
                        reply(&mut out, Reply::Ready { len, modified_ms: 0, resume_offset: 0 }).await?;
                        receive_file(&mut input, Some(&mut part), len, 0, |_| {}).await?;
                        part.sync(len)?;
                        ensure!(allowed(), "file access revoked");
                        let relative = filename(&part.publish()?)?;
                        reply(&mut out, Reply::Stored { file: FilePath { relative } }).await?;
                    }
                    _ => bail!("not a shared folder request"),
                }
                out.finish()?;
                timeout(IO_WAIT, out.stopped()).await??;
                Ok(())
            };
            tokio::select! {
                result = transfer => result,
                _ = async { while allowed() { tokio::time::sleep(Duration::from_millis(250)).await; } } => bail!("file access revoked"),
            }
        }))
    }).await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use iroh::{Endpoint, RelayMode, endpoint::presets::Minimal};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn shared_folder_roundtrip_is_scoped_and_never_overwrites() -> Result<()> {
        let root = std::env::temp_dir().join(format!("rc-share-{:032x}", nonce()?));
        let shared = root.join("shared");
        fs::create_dir_all(shared.join("dir"))?;
        let source = root.join("sample.txt");
        fs::write(&source, b"original")?;
        fs::write(shared.join("dir/sample.txt"), b"old")?;
        let bind = || Endpoint::builder(Minimal).alpns(vec![FILES_ALPN.to_vec()]).relay_mode(RelayMode::Disabled)
            .bind_addr("127.0.0.1:0").unwrap().bind();
        let (a, b) = tokio::try_join!(bind(), bind())?;
        let addr = b.bound_sockets().into_iter().find(|a| a.is_ipv4() && a.ip().is_loopback()).unwrap();
        let run = async |action, allowed: bool| -> Result<Outcome> {
            let (client, server) = tokio::join!(a.connect(crate::net::dial_addr(b.id(), &[addr], &[]), FILES_ALPN),
                async { b.accept().await.unwrap().await });
            let (client, server) = (client?, server?);
            let task = tokio::spawn(serve(server, false, shared.to_str().unwrap().into(), move || allowed));
            let result = execute(&client, action).await;
            drop(client);
            task.await??;
            result
        };
        let rel = |s: &str| FilePath { relative: s.to_owned() };
        assert!(run(Action::List(rel("")), false).await.is_err());
        assert!(run(Action::Fetch(rel("sample.txt"), root.clone()), true).await.is_err());
        run(Action::Send(source.clone(), rel("dir")), true).await?;
        let Outcome::Entries(items) = run(Action::List(rel("dir")), true).await? else { panic!() };
        assert_eq!(items.len(), 2);
        run(Action::Fetch(rel("dir/sample (1).txt"), root.clone()), true).await?;
        assert_eq!(fs::read(shared.join("dir/sample.txt"))?, b"old");
        assert_eq!(fs::read(root.join("sample (1).txt"))?, b"original");
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
