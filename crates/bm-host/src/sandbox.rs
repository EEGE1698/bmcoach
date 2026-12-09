//! 外掛的權限範圍。
//!
//! - 所有系統：外掛只拿到白名單裡的環境變數（金鑰、權杖之類的不會漏給外掛）。
//! - Linux（核心支援 Landlock 時）：外掛只能寫自己的工作資料夾、說明檔 `writes` 宣告的家目錄子資料夾
//!   （例：模型、Python 環境）、`/dev/shm`，以及寫入既有的裝置檔（`/dev/null`）；讀檔不限制。
//!   這樣就算外掛被竄改，也刪不掉、改不了你的影片和其他檔案（不刪檔原則延伸到外掛）。
//!   macOS、Windows 目前只有環境變數白名單。

use std::path::{Path, PathBuf};
use std::process::Command;

/// 外掛看得到的環境變數：執行需要的（路徑、語系、暫存、Windows 系統變數）、顯示卡、代理伺服器（第一次使用要下載模型）、本程式自己的設定。
const ENV_KEEP: &[&str] = &[
    "PATH", "HOME", "USER", "LOGNAME", "LANG", "LANGUAGE", "TZ", "SHELL",
    "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC", "PATHEXT", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA",
    "PROGRAMFILES", "PROGRAMFILES(X86)", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE",
    "LD_LIBRARY_PATH", "SSL_CERT_FILE", "SSL_CERT_DIR", "REQUESTS_CA_BUNDLE",
    "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "http_proxy", "https_proxy", "no_proxy",
    // 本程式自己的設定：只列外掛會讀的（自訂的 BMCOACH_ 開頭變數，例如權杖，不會跟著過去）
    "BMCOACH_DETECT_STRIDE", "BMCOACH_MODELS", "BMCOACH_PYTHON", "BMCOACH_DEVICE",
];
/// 主程式在清空環境之後另外設定的（見 `run.rs`），不必放行
#[cfg(test)]
const ENV_SET_BY_HOST: &[&str] = &["BMCOACH_HOME", "BMCOACH_THREADS"];
const ENV_KEEP_PREFIX: &[&str] = &["LC_", "CUDA_", "NVIDIA_"];

/// 清空環境變數再放回白名單；暫存資料夾指到工作資料夾裡（不用系統共用的暫存區）。
pub fn scrub_env(cmd: &mut Command, tmp: &Path) {
    let keep: Vec<(std::ffi::OsString, std::ffi::OsString)> = std::env::vars_os()
        .filter(|(k, _)| {
            let k = k.to_string_lossy();
            ENV_KEEP.iter().any(|w| w.eq_ignore_ascii_case(&k)) || ENV_KEEP_PREFIX.iter().any(|p| k.starts_with(p))
        })
        .collect();
    cmd.env_clear().envs(keep);
    for k in ["TMPDIR", "TMP", "TEMP"] {
        cmd.env(k, tmp);
    }
}

/// 外掛可以寫的地方（工作資料夾以外）：說明檔可以要，但給不給由主程式決定——
/// 只有共用的 `models`，以及它自己的 `envs/<編號>`、`cache/<編號>`。
/// 資料夾先建好再確認：實際位置（解開符號連結之後）必須還在家目錄裡，不然整個外掛不跑。
pub fn declared_writes(home: &Path, plugin_id: &str, writes: &[String]) -> Result<Vec<PathBuf>, String> {
    let allowed = |w: &str| w == "models" || w == format!("envs/{plugin_id}") || w == format!("cache/{plugin_id}");
    if let Some(w) = writes.iter().find(|w| !allowed(w)) {
        return Err(format!("外掛要求寫入「{w}」，不在允許的範圍（models、envs/{plugin_id}、cache/{plugin_id}）"));
    }
    if writes.is_empty() {
        return Ok(Vec::new());
    }
    // 第一次用的家目錄可能還沒建立
    std::fs::create_dir_all(home).map_err(|e| format!("無法建立家目錄 {}：{e}", home.display()))?;
    let root = home.canonicalize().map_err(|e| format!("找不到家目錄 {}：{e}", home.display()))?;
    let mut out = Vec::new();
    for w in writes {
        let d = home.join(w);
        std::fs::create_dir_all(&d).map_err(|e| format!("無法建立 {}：{e}", d.display()))?;
        let real = d.canonicalize().map_err(|e| format!("{}：{e}", d.display()))?;
        if !real.starts_with(&root) {
            return Err(format!("{} 實際指到家目錄外面（符號連結），不給外掛寫", d.display()));
        }
        out.push(real);
    }
    Ok(out)
}

/// 準備好的寫入限制；`None` 表示這台電腦不支援（照樣跑，只是沒有限制）。
pub struct Limits {
    #[cfg(target_os = "linux")]
    ruleset: Option<std::os::fd::OwnedFd>,
    pub note_zh: String,
}

impl Limits {
    pub fn none(note_zh: &str) -> Limits {
        Limits {
            #[cfg(target_os = "linux")]
            ruleset: None,
            note_zh: note_zh.into(),
        }
    }

    pub fn active(&self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.ruleset.is_some()
        }
        #[cfg(not(target_os = "linux"))]
        {
            false
        }
    }

    /// 在子行程 exec 之前套用（`pre_exec` 裡只做兩個系統呼叫，不配置記憶體）。
    pub fn attach(&self, cmd: &mut Command) {
        #[cfg(target_os = "linux")]
        if let Some(fd) = &self.ruleset {
            use std::os::fd::AsRawFd;
            use std::os::unix::process::CommandExt;
            let raw = fd.as_raw_fd();
            // SAFETY: 閉包只呼叫 prctl 與 landlock_restrict_self（async-signal-safe），不碰鎖或配置記憶體
            unsafe {
                cmd.pre_exec(move || linux::restrict_self(raw));
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = cmd;
    }
}

/// 準備寫入限制：`full` 裡的資料夾可以建立、修改、刪除檔案；`/dev` 只能寫既有的裝置檔。
pub fn limits(full: &[PathBuf]) -> Result<Limits, String> {
    #[cfg(target_os = "linux")]
    {
        linux::build(full)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = full;
        Ok(Limits::none("這個系統還沒有寫入限制（只有環境變數白名單）"))
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Limits;
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::raw::{c_char, c_int, c_long};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;

    extern "C" {
        fn syscall(num: c_long, ...) -> c_long;
        fn prctl(option: c_int, ...) -> c_int;
        fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    }

    // x86_64 與 aarch64 的編號相同（新系統呼叫共用一張表）
    const SYS_LANDLOCK_CREATE_RULESET: c_long = 444;
    const SYS_LANDLOCK_ADD_RULE: c_long = 445;
    const SYS_LANDLOCK_RESTRICT_SELF: c_long = 446;
    const LANDLOCK_CREATE_RULESET_VERSION: c_long = 1;
    const LANDLOCK_RULE_PATH_BENEATH: c_long = 1;
    const PR_SET_NO_NEW_PRIVS: c_int = 38;
    const O_PATH: c_int = 0o10000000;
    const O_CLOEXEC: c_int = 0o2000000;

    const WRITE_FILE: u64 = 1 << 1;
    const REMOVE_DIR: u64 = 1 << 4;
    const REMOVE_FILE: u64 = 1 << 5;
    const MAKE_CHAR: u64 = 1 << 6;
    const MAKE_DIR: u64 = 1 << 7;
    const MAKE_REG: u64 = 1 << 8;
    const MAKE_SOCK: u64 = 1 << 9;
    const MAKE_FIFO: u64 = 1 << 10;
    const MAKE_BLOCK: u64 = 1 << 11;
    const MAKE_SYM: u64 = 1 << 12;
    const REFER: u64 = 1 << 13; // ABI 2
    const TRUNCATE: u64 = 1 << 14; // ABI 3

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
    }

    #[repr(C, packed)]
    struct PathBeneath {
        allowed_access: u64,
        parent_fd: i32,
    }

    pub fn build(full: &[PathBuf]) -> Result<Limits, String> {
        // SAFETY: 查版本：attr 為空指標、大小 0
        let abi = unsafe { syscall(SYS_LANDLOCK_CREATE_RULESET, std::ptr::null::<u8>(), 0 as c_long, LANDLOCK_CREATE_RULESET_VERSION) };
        if abi < 1 {
            return Ok(Limits::none("這台電腦的核心不支援 Landlock，外掛沒有寫入限制"));
        }
        let mut handled = WRITE_FILE | REMOVE_DIR | REMOVE_FILE | MAKE_CHAR | MAKE_DIR | MAKE_REG | MAKE_SOCK | MAKE_FIFO | MAKE_BLOCK | MAKE_SYM;
        if abi >= 2 {
            handled |= REFER;
        }
        if abi >= 3 {
            handled |= TRUNCATE;
        }
        let attr = RulesetAttr { handled_access_fs: handled };
        // SAFETY: attr 是有效的結構，大小照實傳
        let fd = unsafe { syscall(SYS_LANDLOCK_CREATE_RULESET, &attr as *const RulesetAttr, std::mem::size_of::<RulesetAttr>() as c_long, 0 as c_long) };
        if fd < 0 {
            return Err(format!("無法建立寫入限制：{}", std::io::Error::last_os_error()));
        }
        // SAFETY: 核心剛回傳的新檔案描述子（已設 close-on-exec）
        let ruleset = unsafe { OwnedFd::from_raw_fd(fd as c_int) };
        let mut granted: Vec<String> = Vec::new();
        for p in full {
            if add(&ruleset, p, handled)? {
                granted.push(p.display().to_string());
            }
        }
        add(&ruleset, &PathBuf::from("/dev/shm"), handled)?;
        add(&ruleset, &PathBuf::from("/dev"), handled & (WRITE_FILE | TRUNCATE))?;
        let note_zh = if abi >= 3 {
            format!("寫入限制（Landlock v{abi}）：只能寫 {}", granted.join("、"))
        } else {
            // v1、v2 管不到用路徑直接截斷檔案（truncate）：開檔寫入、建立、刪除、改名擋得住，截斷擋不住
            format!("部分寫入限制（Landlock v{abi}，核心太舊）：建立、刪除、改名、開檔寫入只限 {}；但擋不住直接截斷其他檔案（truncate）", granted.join("、"))
        };
        Ok(Limits { ruleset: Some(ruleset), note_zh })
    }

    /// 資料夾不存在就略過（回傳 false）
    fn add(ruleset: &OwnedFd, p: &PathBuf, access: u64) -> Result<bool, String> {
        let Ok(c) = CString::new(p.as_os_str().as_bytes()) else { return Ok(false) };
        // SAFETY: c 是以 NUL 結尾的有效路徑
        let pfd = unsafe { open(c.as_ptr(), O_PATH | O_CLOEXEC) };
        if pfd < 0 {
            return Ok(false);
        }
        // SAFETY: open 剛回傳的描述子
        let pfd = unsafe { OwnedFd::from_raw_fd(pfd) };
        let attr = PathBeneath { allowed_access: access, parent_fd: pfd.as_raw_fd() };
        // SAFETY: ruleset 與 attr 都有效
        let r = unsafe { syscall(SYS_LANDLOCK_ADD_RULE, ruleset.as_raw_fd() as c_long, LANDLOCK_RULE_PATH_BENEATH, &attr as *const PathBeneath, 0 as c_long) };
        if r < 0 {
            return Err(format!("寫入限制加不上 {}：{}", p.display(), std::io::Error::last_os_error()));
        }
        Ok(true)
    }

    /// 子行程裡呼叫：先保證不能再提權，再把自己（與之後 exec 的程式）關進規則。
    pub fn restrict_self(ruleset: c_int) -> std::io::Result<()> {
        // SAFETY: 兩個系統呼叫，參數都是整數
        unsafe {
            if prctl(PR_SET_NO_NEW_PRIVS, 1 as c_long, 0 as c_long, 0 as c_long, 0 as c_long) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            if syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset as c_long, 0 as c_long) != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{declared_writes, ENV_KEEP, ENV_SET_BY_HOST};
    use std::path::Path;

    fn tmp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("bm-sandbox-{name}-{}-{}", std::process::id(), bm_core::time::unix_now()))
    }

    /// 外掛讀的 BMCOACH_ 環境變數都要能穿過沙箱（或由主程式另外設定）；
    /// 漏了的話，開著沙箱時使用者的設定會被默默清掉（例：BMCOACH_DEVICE=cuda 變回自動）。
    #[test]
    fn every_variable_a_plugin_reads_survives_the_scrub() {
        fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if p.is_dir() {
                    if name != "target" && !name.starts_with('.') {
                        walk(&p, out);
                    }
                } else if (name.ends_with(".py") || name.ends_with(".rs")) && !name.starts_with("test_") {
                    out.push(p);
                }
            }
        }
        let plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
        let mut files = Vec::new();
        walk(&plugins, &mut files);
        let mut seen = std::collections::BTreeSet::new();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap_or_default();
            for (i, _) in text.match_indices("BMCOACH_") {
                let name: String = text[i..].chars().take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '_').collect();
                seen.insert((name, f.display().to_string()));
            }
        }
        assert!(seen.iter().any(|(n, _)| n == "BMCOACH_DEVICE"), "掃描沒找到任何外掛讀的變數，路徑不對？{plugins:?}");
        for (name, file) in &seen {
            assert!(ENV_KEEP.contains(&name.as_str()) || ENV_SET_BY_HOST.contains(&name.as_str()), "{file} 讀 {name}，但沙箱會把它清掉");
        }
    }

    #[test]
    fn only_the_plugins_own_folders_and_models_can_be_declared() {
        let home = tmp("decl").join("home"); // 還沒建立的家目錄
        let got = declared_writes(&home, "perception", &["models".into(), "envs/perception".into()]).unwrap();
        assert_eq!(got.len(), 2);
        assert!(declared_writes(&home, "perception", &["envs/other".into()]).is_err(), "不能寫別的外掛的環境");
        assert!(declared_writes(&home, "perception", &["..".into()]).is_err());
        assert!(declared_writes(&home, "perception", &["projects".into()]).is_err(), "不能寫專案資料夾");
        assert!(declared_writes(&home, "perception", &[]).unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_declared_folder_that_is_a_symlink_out_of_home_is_refused() {
        let root = tmp("link");
        let home = root.join("home");
        let outside = root.join("outside");
        std::fs::create_dir_all(home.join("cache")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, home.join("cache").join("perception")).unwrap();
        let e = declared_writes(&home, "perception", &["cache/perception".into()]).unwrap_err();
        assert!(e.contains("符號連結"), "{e}");
    }
}
