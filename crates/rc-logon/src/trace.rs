//! 锁屏凭据组件的排障日志。
//!
//! 这个 DLL 由 LogonUI 加载，跑在安全桌面上：没有控制台、也没有用户会话的
//! AppData 可用，出问题时 Windows 不会留下任何痕迹。所以这里只做一件事——
//! 把关键分支追加到 ProgramData 下的一个文本文件，供装完日志后排查。

use std::{fs::OpenOptions, io::Write, path::Path};

/// 放在 ProgramData 而不是 Program Files：后者带锁定 DACL，只给 SYSTEM/管理员。
const PATH: &str = r"C:\ProgramData\Remote Control\logon.log";
const CAP: u64 = 512 * 1024;

pub fn log(line: &str) {
    if cfg!(test) {
        return;
    }
    let path = Path::new(PATH);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() > CAP) {
        let _ = std::fs::rename(path, path.with_extension("old.log"));
    }
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let _ = writeln!(file, "{stamp} {line}");
}

#[macro_export]
macro_rules! trace {
    ($($arg:tt)*) => {
        $crate::trace::log(&format!($($arg)*))
    };
}
