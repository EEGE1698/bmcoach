//! 能力圖排程（§13.10）。
//!
//! 每次執行都從使用者的來源重新開始（不沿用上次的中間結果當輸入），反覆找「必要輸入都滿足」
//! 的外掛來跑，直到沒有新的可跑為止。外掛失敗只影響用到它產出的下游；跑不了的外掛整理成
//! 解鎖清單（缺什麼、補了能多看什麼）。
//!
//! 快取：外掛版本、執行檔與輸入（含檔案大小、修改時間）都沒變時，直接沿用上次的產出，
//! 例如只改「哪個是你」時不必重跑姿態估計。

use crate::projectops;
use crate::fingerprint::fingerprint;
use crate::registry::{Installed, Launch, Registry};
use bm_core::finding::{Finding, FindingLog};
use bm_core::plugin::{
    read_json, resolve, write_json, write_json_safe, Job, Manifest, PluginResult, PluginStatus, Progress, Requirement, ResultStatus, JOB_FILE, PROGRESS_FILE, PROTOCOL,
    RESULT_FILE,
};
use bm_core::project::{FINDINGS_FILE, JOBS_DIR, RUNS_FILE, SIGNALS_FILE};
use bm_core::report::{ModuleRecord, ModuleStatus, RunSummary, UnlockItem};
use bm_core::signal::{kinds, SignalEntry, SignalIndex};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

pub const CACHE_FILE: &str = "cache.json";
pub const RUN_METRICS_FILE: &str = "run_metrics.json";
const USER: &str = "user";

/// 執行中的事件（介面顯示進度用）。
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunEvent {
    /// `step`／`total`：這是第幾個開始跑的（從 1 起）／這次要試的功能總數
    Started { id: String, title_zh: String, step: usize, total: usize },
    Progress { id: String, frac: f64, message_zh: String },
    Finished { id: String, title_zh: String, status: ModuleStatus, elapsed_ms: u64, detail_zh: String, reused: bool },
}

#[derive(Default)]
pub struct RunOptions<'a> {
    pub skip: BTreeSet<String>,
    pub quiet: bool,
    /// 不用快取，全部重算
    pub fresh: bool,
    pub cancel: Option<&'a AtomicBool>,
    pub on_event: Option<&'a dyn Fn(RunEvent)>,
}

impl RunOptions<'_> {
    fn emit(&self, e: RunEvent) {
        if let Some(f) = self.on_event {
            f(e);
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    }
}

/// 一個外掛還缺哪些必要輸入（同一個 any_of 群組只要滿足其中一個）。
pub fn unmet(m: &Manifest, idx: &SignalIndex) -> Vec<(Requirement, String)> {
    let mut out = Vec::new();
    let mut groups: BTreeMap<&str, Vec<&Requirement>> = BTreeMap::new();
    for r in m.requires.iter().filter(|r| !r.optional) {
        match &r.any_of {
            Some(g) => groups.entry(g.as_str()).or_default().push(r),
            None => {
                if let Err(why) = idx.check(r) {
                    out.push((r.clone(), why));
                }
            }
        }
    }
    for (_, reqs) in groups {
        if reqs.iter().all(|r| idx.check(r).is_err()) {
            let kinds: Vec<&str> = reqs.iter().map(|r| r.kind.as_str()).collect();
            out.push(((*reqs[0]).clone(), format!("缺少其中一項：{}", kinds.join(" 或 "))));
        }
    }
    out
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CacheEntry {
    key: String,
    job_dir: String,
    /// 跑完當下整個工作資料夾的指紋；沿用前重算比對，被改過或少了檔案就重跑
    #[serde(default)]
    outputs: String,
}

type Cache = BTreeMap<String, CacheEntry>;

/// 外掛的行程編號（也是它的行程群組編號），寫在 job 資料夾
pub const PID_FILE: &str = "plugin.pid";

/// 上次主程式閃退時留下、還在跑的外掛：只有指令列真的含它 job.json 路徑的才結束（行程編號可能被別的程式重用）。
/// Windows 目前不處理。
pub fn kill_leftovers(project_dir: &Path) -> usize {
    let mut n = 0;
    #[cfg(unix)]
    {
        let Ok(rd) = std::fs::read_dir(project_dir.join(JOBS_DIR)) else { return 0 };
        for e in rd.flatten() {
            let jd = e.path();
            if jd.join(RESULT_FILE).exists() {
                continue;
            }
            let Ok(pid) = std::fs::read_to_string(jd.join(PID_FILE)) else { continue };
            let pid = pid.trim().to_string();
            if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(out) = Command::new("ps").args(["-o", "args=", "-p", &pid]).output() else { continue };
            if String::from_utf8_lossy(&out.stdout).contains(&*jd.join(JOB_FILE).to_string_lossy()) {
                let _ = Command::new("kill").args(["-KILL", "--"]).arg(format!("-{pid}")).stderr(Stdio::null()).status();
                n += 1;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = project_dir;
    n
}

/// 專案資料夾裡的鎖檔（空檔，從不刪）；拿鎖的是開著它的程式，結束或當掉時作業系統自動放開。
pub const LOCK_FILE: &str = "run.lock";

/// 拿到專案的分析鎖；別的程式（另一個主程式、命令列）正在分析同一個專案就馬上回報，不排隊、不覆寫。
pub fn lock_project(project_dir: &Path) -> Result<std::fs::File, String> {
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(project_dir.join(LOCK_FILE))
        .map_err(|e| format!("無法建立專案鎖 {}：{e}", project_dir.join(LOCK_FILE).display()))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => Err("這個專案正在被另一個程式分析（另一個視窗或命令列）；等它跑完再試".into()),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("無法鎖定專案：{e}")),
    }
}

/// 狀態檔本檔和副本都讀不懂：停下來，不把整份歷史當成空的覆寫掉
fn broken_state_zh(e: &str) -> String {
    format!("{e}\n專案的紀錄檔壞了（本檔和 .copy 副本都讀不懂），為了不覆寫掉之前的結果，這次先不分析。可以把這個檔和它的 .copy 移到別處後重跑（會從空的紀錄開始）。")
}

pub fn run_project(project_dir: &Path, reg: &Registry, opts: &RunOptions) -> Result<RunSummary, String> {
    let t_all = Instant::now();
    let project_dir = project_dir.canonicalize().map_err(|e| format!("找不到專案 {}：{e}", project_dir.display()))?;
    // 同一個專案一次只能有一個分析在跑（介面、命令列、兩個主程式都算）：鎖由作業系統管，程式結束自動放開
    let _lock = lock_project(&project_dir)?;
    let pf = projectops::load(&project_dir)?;
    let mut idx = projectops::base_index(&project_dir, &pf)?;
    let mut log = FindingLog::try_load(&project_dir.join(FINDINGS_FILE)).map_err(|e| broken_state_zh(&e))?;
    let old_cache: Cache = if opts.fresh { Cache::new() } else { read_json(&project_dir.join(CACHE_FILE)).unwrap_or_default() };
    let mut new_cache = Cache::new();
    let run_no = log.begin_run();
    let skip: BTreeSet<String> = pf.skip_plugins.iter().cloned().chain(opts.skip.iter().cloned()).collect();

    let mut summary = RunSummary { run: run_no, started_unix: bm_core::time::unix_now(), ..Default::default() };
    let mut pending: Vec<&Installed> = Vec::new();
    let mut planned: Vec<&Installed> = Vec::new();
    for p in reg.analysis() {
        let m = &p.manifest;
        if m.status == PluginStatus::Planned {
            planned.push(p);
        } else if skip.contains(&m.id) {
            summary.modules.push(record(m, ModuleStatus::Skipped, "這次指定略過".into(), 0));
        } else if p.entry.is_none() {
            summary.modules.push(record(m, ModuleStatus::Failed, "找不到外掛執行檔（沒有安裝完整？）".into(), 0));
        } else {
            pending.push(p);
        }
    }

    // 開始前勾選：只跑勾的、加上它們需要的前置步驟；其他的「這次沒選」，上次確認過的發現照舊算數
    let mut unselected: BTreeSet<String> = BTreeSet::new();
    if let Some(sel) = &pf.selected {
        let need = with_prerequisites(&sel.iter().cloned().collect(), &pending, &idx);
        pending.retain(|p| {
            if need.contains(&p.manifest.id) {
                return true;
            }
            summary.modules.push(record(&p.manifest, ModuleStatus::Skipped, UNSELECTED_ZH.into(), 0));
            unselected.insert(p.manifest.id.clone());
            false
        });
    }
    let total_steps = pending.len();
    let mut step_no = 0usize;
    let mut failed_kinds: BTreeMap<String, String> = BTreeMap::new();
    let mut ran: BTreeSet<String> = BTreeSet::new();
    let mut emitted: BTreeSet<String> = BTreeSet::new();
    let mut was_cancelled = false;
    // 取消時來不及重新確認的外掛（還沒輪到、或正在跑就被取消）：上次確認過的發現照舊算數
    let mut carry: BTreeSet<String> = BTreeSet::new();
    loop {
        if opts.cancelled() {
            was_cancelled = true;
            break;
        }
        // 可以跑的外掛裡，優先選「可選輸入不會再由別的外掛產生」的，讓有可選輸入的外掛等上游都跑完
        let mut runnable: Vec<usize> = (0..pending.len()).filter(|&i| unmet(&pending[i].manifest, &idx).is_empty()).collect();
        if runnable.iter().any(|&i| !pending[i].manifest.run_last) {
            runnable.retain(|&i| !pending[i].manifest.run_last);
        }
        let Some(&first) = runnable.first() else { break };
        let pos = runnable
            .iter()
            .copied()
            .find(|&i| {
                let m = &pending[i].manifest;
                let missing: Vec<&str> = m.requires.iter().filter(|r| r.optional && idx.get(&r.kind).is_none()).map(|r| r.kind.as_str()).collect();
                if missing.is_empty() {
                    return true;
                }
                let pot = potential_kinds(&pending, &idx, &m.id);
                !missing.iter().any(|k| pot.contains(*k))
            })
            .unwrap_or(first);
        let p = pending.remove(pos);
        if !p.manifest.produces.is_empty() && p.manifest.produces.iter().all(|k| idx.get(k).is_some_and(|e| e.producer == USER)) {
            summary.modules.push(record(&p.manifest, ModuleStatus::Skipped, "已經有你提供的資料，不必再算".into(), 0));
            continue;
        }
        let m = &p.manifest;
        step_no += 1;
        opts.emit(RunEvent::Started { id: m.id.clone(), title_zh: m.title_zh.clone(), step: step_no, total: total_steps });
        if !opts.quiet {
            eprint!("▶ {}（{}）… ", m.title_zh, m.id);
        }
        let t0 = Instant::now();
        let inputs = collect_inputs(&project_dir, m, &idx);
        let params = serde_json::Value::Null;
        let key = cache_key(&project_dir, p, &inputs, &params);
        let cached = old_cache.get(&m.id).filter(|c| c.key == key).and_then(reuse);
        let reused = cached.is_some();
        let outcome = match cached {
            Some(hit) => Ok(hit),
            None => run_plugin(&project_dir, run_no, p, inputs, opts),
        };
        let ms = t0.elapsed().as_millis() as u64;
        let (status, detail) = match outcome {
            // 先讀發現檔、再登記產出：外掛回報成功卻留下壞掉的發現檔，只算這個外掛失敗（不登記它的產出、
            // 不動發現紀錄），其他外掛照跑，尾端照常存檔。
            Ok((res, job_dir)) if res.status == ResultStatus::Ok => match read_findings(&job_dir, &res).and_then(|list| register(&project_dir, &job_dir, m, &res, &mut idx).map(|()| list)) {
                Ok(list) => {
                    let n_new = merge_findings(list, m, &res, &pf.policy, &mut log, &mut emitted);
                    ran.insert(m.id.clone());
                    if !res.metrics.is_empty() {
                        summary.metrics.extend(res.metrics.iter().map(|(k, v)| (k.clone(), *v)));
                        write_json_safe(&project_dir.join(RUN_METRICS_FILE), &summary.metrics)?;
                        idx.set(SignalEntry {
                            kind: kinds::RUN_METRICS.into(),
                            file: RUN_METRICS_FILE.into(),
                            quality: 1.0,
                            coverage: 1.0,
                            n: summary.metrics.len() as u64,
                            producer: "host".into(),
                            note_zh: None,
                            deps: Vec::new(),
                        });
                    }
                    new_cache.insert(m.id.clone(), CacheEntry { key, outputs: fingerprint(&job_dir, &job_dir), job_dir: job_dir.to_string_lossy().into_owned() });
                    let mut detail = res.messages_zh.join("；");
                    if n_new > 0 {
                        detail = format!("{detail}（提出 {n_new} 條發現）");
                    }
                    if reused {
                        detail = format!("沿用上次結果（輸入沒變）：{detail}");
                    }
                    (ModuleStatus::Ran, detail)
                }
                Err(e) => (ModuleStatus::Failed, e),
            },
            Ok((res, _)) => (ModuleStatus::Failed, res.error_zh.unwrap_or_else(|| "外掛回報失敗".into())),
            Err(e) => (ModuleStatus::Failed, e),
        };
        if status == ModuleStatus::Failed {
            fail_kinds(m, &mut failed_kinds);
            if opts.cancelled() {
                was_cancelled = true;
                carry.insert(m.id.clone());
            }
        }
        if !opts.quiet {
            eprintln!("{} {ms} ms{}", status.label_zh(), if reused { "（沿用）" } else { "" });
        } else if status == ModuleStatus::Failed {
            // 安靜模式也要說出哪個功能失敗、為什麼
            eprintln!("「{}」失敗：{detail}", m.title_zh);
        }
        opts.emit(RunEvent::Finished { id: m.id.clone(), title_zh: m.title_zh.clone(), status, elapsed_ms: ms, detail_zh: detail.clone(), reused });
        summary.modules.push(record(m, status, detail, ms));
    }

    // 跑不了的：整理原因與解鎖清單
    let mut unlock: BTreeMap<String, UnlockItem> = BTreeMap::new();
    for p in pending {
        let m = &p.manifest;
        if was_cancelled {
            carry.insert(m.id.clone());
            summary.modules.push(record(m, ModuleStatus::Skipped, "分析已取消".into(), 0));
            continue;
        }
        // 它要產生的東西你都已經提供了（例：已經有骨架資料，就不需要影片轉骨架）：不算缺資料，也不列進解鎖清單
        if !m.produces.is_empty() && m.produces.iter().all(|k| idx.get(k).is_some_and(|e| e.producer == USER)) {
            summary.modules.push(record(m, ModuleStatus::Skipped, "已經有你提供的資料，不必再算".into(), 0));
            continue;
        }
        let reasons = unmet(m, &idx);
        let mut detail = Vec::new();
        for (req, why) in &reasons {
            match failed_kinds.get(&req.kind) {
                Some(src) => detail.push(format!("上游外掛「{src}」失敗，沒有產生「{}」", req.kind)),
                None => detail.push(why.clone()),
            }
            if !failed_kinds.contains_key(&req.kind) {
                let item = unlock.entry(req.kind.clone()).or_insert_with(|| UnlockItem {
                    kind: req.kind.clone(),
                    hint_zh: if req.hint_zh.is_empty() { format!("需要「{}」", req.kind) } else { req.hint_zh.clone() },
                    unlocks: Vec::new(),
                });
                item.unlocks.push(m.title_zh.clone());
            }
        }
        summary.modules.push(record(m, ModuleStatus::Blocked, detail.join("；"), 0));
    }
    let mut unlock: Vec<UnlockItem> = unlock.into_values().collect();
    unlock.sort_by_key(|u| std::cmp::Reverse(u.unlocks.len()));
    summary.unlock = unlock;

    for p in planned {
        let m = &p.manifest;
        let reasons = unmet(m, &idx);
        let detail = if reasons.is_empty() {
            "條件已滿足，等外掛實作".to_string()
        } else {
            let hints: Vec<String> = reasons
                .iter()
                .map(|(r, _)| if r.hint_zh.is_empty() { format!("「{}」", r.kind) } else { r.hint_zh.clone() })
                .collect();
            format!("還需要：{}", hints.join("；"))
        };
        summary.planned.push(record(m, ModuleStatus::Planned, detail, 0));
    }

    if !unselected.is_empty() {
        // 沒選的外掛不算「這次沒有再確認」：上次確認過的發現照舊算數（介面標「這次沒選」）
        log.carry_unselected(&unselected);
    }
    if was_cancelled {
        // 沒輪到的外掛不算「這次沒有再確認」；不延續的話，取消一次整份報告就變空（全部變過期）
        log.carry_over(&carry);
    } else {
        log.withdraw_not_reemitted(&ran, &emitted);
    }
    write_json_safe(&project_dir.join(SIGNALS_FILE), &idx)?;
    // 影片轉骨架這次有跑（或資料換了）：補上／更新「哪個是你」的清單
    if idx.get(kinds::PERCEPTION_CONTRACT).is_some_and(|e| e.producer != USER) {
        projectops::refresh_tracks(&project_dir, &idx)?;
    }
    write_json_safe(&project_dir.join(FINDINGS_FILE), &log)?;
    // 快取只增不減：這次沒跑到的外掛保留舊紀錄
    let mut cache = old_cache;
    cache.extend(new_cache);
    write_json_safe(&project_dir.join(CACHE_FILE), &cache)?;
    summary.total_ms = t_all.elapsed().as_millis() as u64;
    let runs_path = project_dir.join(RUNS_FILE);
    let mut runs: Vec<RunSummary> = if runs_path.exists() { read_json(&runs_path).map_err(|e| broken_state_zh(&e))? } else { Vec::new() };
    runs.push(summary.clone());
    write_json_safe(&runs_path, &runs)?;
    if was_cancelled {
        return Err("分析已取消（已完成的部分有保存）".into());
    }
    Ok(summary)
}

/// 假設現在等待中的外掛（不含 `exclude`）都順利跑完，可能還會出現哪些訊號（只看種類，不看品質門檻）。
fn potential_kinds(pending: &[&Installed], idx: &SignalIndex, exclude: &str) -> BTreeSet<String> {
    let mut have: BTreeSet<String> = idx.entries.keys().cloned().collect();
    let mut produced: BTreeSet<String> = BTreeSet::new();
    let mut done: BTreeSet<String> = BTreeSet::new();
    loop {
        let mut changed = false;
        for p in pending.iter() {
            let m = &p.manifest;
            if m.id == exclude || done.contains(&m.id) {
                continue;
            }
            let mut groups: BTreeMap<&str, bool> = BTreeMap::new();
            let mut ok = true;
            for r in m.requires.iter().filter(|r| !r.optional) {
                match &r.any_of {
                    Some(g) => *groups.entry(g.as_str()).or_insert(false) |= have.contains(&r.kind),
                    None => ok &= have.contains(&r.kind),
                }
            }
            if ok && groups.values().all(|v| *v) {
                done.insert(m.id.clone());
                for k in &m.produces {
                    produced.insert(k.clone());
                    have.insert(k.clone());
                }
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    produced
}

fn record(m: &Manifest, status: ModuleStatus, detail: String, ms: u64) -> ModuleRecord {
    ModuleRecord { id: m.id.clone(), title_zh: m.title_zh.clone(), status, detail_zh: detail, elapsed_ms: ms }
}

fn fail_kinds(m: &Manifest, failed: &mut BTreeMap<String, String>) {
    for k in &m.produces {
        failed.entry(k.clone()).or_insert_with(|| m.title_zh.clone());
    }
}

/// 這次可給外掛的輸入（必要＋有提供的可選），路徑轉成絕對路徑。
fn collect_inputs(project_dir: &Path, m: &Manifest, idx: &SignalIndex) -> BTreeMap<String, SignalEntry> {
    let mut inputs = BTreeMap::new();
    for r in &m.requires {
        if let Some(e) = idx.get(&r.kind) {
            if idx.check(r).is_ok() {
                let mut e = e.clone();
                e.file = resolve(project_dir, &e.file).to_string_lossy().into_owned();
                inputs.insert(r.kind.clone(), e);
            }
        }
    }
    inputs
}

/// 進度檔有沒有更新（大小＋修改時間就夠，不必讀內容）。
fn progress_stamp(p: &Path) -> String {
    match std::fs::metadata(p) {
        Ok(md) => {
            let mt = md.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
            format!("{}:{mt}", md.len())
        }
        Err(_) => "missing".into(),
    }
}

/// 快取鍵：外掛（編號、版本、說明檔內容、執行檔）＋參數＋每個輸入（種類、品質、內容指紋）。
fn cache_key(project_dir: &Path, p: &Installed, inputs: &BTreeMap<String, SignalEntry>, params: &serde_json::Value) -> String {
    let manifest = std::fs::read(p.dir.join(bm_core::plugin::MANIFEST_FILE)).map(|d| bm_core::sha256::sha256_hex(&d)).unwrap_or_default();
    let entry = p.entry.as_deref().map(|e| fingerprint(e, project_dir)).unwrap_or_default();
    let mut s = format!("{}@{}|m={manifest}|e={entry}|p={params}", p.manifest.id, p.manifest.version);
    for (k, e) in inputs {
        s.push_str(&format!("|{k}={}:{:.4}:{:.4}:{}:{}", e.file, e.quality, e.coverage, e.n, fingerprint(Path::new(&e.file), project_dir)));
        for d in &e.deps {
            s.push_str(&format!("+{d}:{}", fingerprint(Path::new(d), project_dir)));
        }
    }
    bm_core::sha256::sha256_hex(s.as_bytes())
}

/// 上次的結果能不能沿用：結果檔、產出檔都在，而且工作資料夾跟當時一模一樣。
fn reuse(c: &CacheEntry) -> Option<(PluginResult, PathBuf)> {
    let job_dir = Path::new(&c.job_dir);
    if c.outputs.is_empty() || fingerprint(job_dir, job_dir) != c.outputs {
        return None;
    }
    let res: PluginResult = read_json(&job_dir.join(RESULT_FILE)).ok()?;
    if res.status != ResultStatus::Ok || res.produced.iter().any(|p| job_file(&job_dir, &p.file).is_err()) {
        return None;
    }
    if let Some(ff) = &res.findings_file {
        if !job_dir.join(ff).is_file() {
            return None;
        }
    }
    Some((res, job_dir.to_path_buf()))
}

fn run_plugin(
    project_dir: &Path,
    run_no: u32,
    p: &Installed,
    inputs: BTreeMap<String, SignalEntry>,
    opts: &RunOptions,
) -> Result<(PluginResult, PathBuf), String> {
    let m = &p.manifest;
    let launch = p.launch().ok_or("找不到外掛執行檔")?;
    let job_dir = project_dir.join(JOBS_DIR).join(format!("r{run_no:03}-{}", m.id));
    std::fs::create_dir_all(&job_dir).map_err(|e| format!("無法建立 {}：{e}", job_dir.display()))?;
    let job = Job {
        protocol: PROTOCOL,
        plugin: m.id.clone(),
        project_dir: project_dir.to_string_lossy().into_owned(),
        out_dir: job_dir.to_string_lossy().into_owned(),
        inputs,
        params: serde_json::Value::Null,
    };
    let id = m.id.clone();
    let progress = |frac: f64, msg: &str| opts.emit(RunEvent::Progress { id: id.clone(), frac, message_zh: msg.to_string() });
    run_job(&launch, &job_dir, &job, opts.cancel, Some(&progress))
}

/// 模組紀錄裡「這次沒選」的說明（介面靠這段文字標示沿用的發現）
pub const UNSELECTED_ZH: &str = "這次沒選（沿用上次的結果）";

/// 勾選的外掛＋它們用得到的輸入的產生者（一路往上游找）。
/// 可選輸入也算：少了它結果會變差（例：沒有球場標定，步法只能用畫面像素估），只勾一項不能讓那一項的結果跟全部跑時不一樣。
/// 現有輸入（例如你提供的感知資料）已經符合需求——連品質、覆蓋率、筆數門檻都過——就不必再找產生者；
/// 不符合時照樣帶入產生者。只帶「這個專案跑得了」的產生者：單機位專案不會帶入多機位校正、三角化。
fn with_prerequisites(selected: &BTreeSet<String>, plugins: &[&Installed], idx: &SignalIndex) -> BTreeSet<String> {
    let can = runnable(plugins, idx);
    let mut need: BTreeSet<String> = selected.iter().filter(|id| plugins.iter().any(|p| &p.manifest.id == *id)).cloned().collect();
    loop {
        let mut added: Vec<String> = Vec::new();
        for p in plugins.iter().filter(|p| need.contains(&p.manifest.id)) {
            let mut groups: BTreeMap<String, Vec<&Requirement>> = BTreeMap::new();
            for r in &p.manifest.requires {
                groups.entry(r.any_of.clone().unwrap_or_else(|| format!("#{}", r.kind))).or_default().push(r);
            }
            for reqs in groups.values() {
                if reqs.iter().any(|r| idx.check(r).is_ok()) {
                    continue;
                }
                for q in plugins {
                    let qid = &q.manifest.id;
                    let Some(&n) = can.get(qid) else { continue };
                    if !need.contains(qid) && !added.contains(qid) && q.manifest.produces.iter().any(|k| reqs.iter().any(|r| &r.kind == k && n >= r.min_n)) {
                        added.push(qid.clone());
                    }
                }
            }
        }
        if added.is_empty() {
            return need;
        }
        need.extend(added);
    }
}

/// 依專案現有的輸入推算哪些外掛「跑得了」，以及它們產出的筆數（n）大概多少。
/// 產出的 n 沿用輸入裡最大的 n（兩支影片 → 兩份感知資料 → 多機位 n=2；一支影片就是 1），
/// 品質、覆蓋率要跑了才知道，先當作夠；現有輸入則照實際的品質檢查。
fn runnable(plugins: &[&Installed], idx: &SignalIndex) -> BTreeMap<String, u64> {
    let mut ok: BTreeMap<String, u64> = BTreeMap::new();
    let mut made: BTreeMap<String, u64> = BTreeMap::new();
    loop {
        let mut changed = false;
        for p in plugins {
            let Some(n) = runnable_n(&p.manifest, idx, &made) else { continue };
            if ok.get(&p.manifest.id).is_some_and(|&old| old >= n) {
                continue;
            }
            ok.insert(p.manifest.id.clone(), n);
            for k in &p.manifest.produces {
                let e = made.entry(k.clone()).or_insert(0);
                *e = (*e).max(n);
            }
            changed = true;
        }
        if !changed {
            return ok;
        }
    }
}

fn runnable_n(m: &Manifest, idx: &SignalIndex, made: &BTreeMap<String, u64>) -> Option<u64> {
    // 這項需求拿得到嗎？拿得到的話 n 多少（現有輸入要真的符合門檻；產生者要產得出夠多筆）
    let avail = |r: &Requirement| -> Option<u64> {
        let base = idx.check(r).ok().map(|_| idx.get(&r.kind).map_or(1, |e| e.n));
        let prod = made.get(&r.kind).copied().filter(|&n| n >= r.min_n);
        base.max(prod).map(|n| n.max(1))
    };
    let mut n = 1u64;
    let mut groups: BTreeMap<&str, Vec<&Requirement>> = BTreeMap::new();
    for r in m.requires.iter().filter(|r| !r.optional) {
        match &r.any_of {
            Some(g) => groups.entry(g.as_str()).or_default().push(r),
            None => n = n.max(avail(r)?),
        }
    }
    for reqs in groups.values() {
        n = n.max(reqs.iter().filter_map(|r| avail(r)).max()?);
    }
    Some(n)
}

/// 用系統的背景優先序啟動外掛：別的程式要用 CPU（Linux 也包括磁碟）時，系統先給它們。
/// Linux：`ionice -c 3`（閒置 I/O）＋`nice -n 19`；macOS 等其他 Unix：`nice -n 19`；
/// Windows：閒置優先等級。兩個工具都是 exec 目標程式，行程編號不變，取消時照樣能結束整個行程群組。
fn background_command(launch: &Launch) -> Command {
    #[cfg(unix)]
    {
        let find = |name: &str| ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.is_file());
        if let Some(nice) = find("nice") {
            let ionice = if cfg!(target_os = "linux") { find("ionice") } else { None };
            let mut c = match &ionice {
                Some(io) => {
                    let mut c = Command::new(io);
                    c.args(["-c", "3"]).arg(&nice);
                    c
                }
                None => Command::new(&nice),
            };
            c.args(["-n", "19"]).arg(&launch.program).args(&launch.args);
            return c;
        }
        launch.command()
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const IDLE_PRIORITY_CLASS: u32 = 0x0000_0040;
        let mut c = launch.command();
        c.creation_flags(IDLE_PRIORITY_CLASS);
        c
    }
    #[cfg(not(any(unix, windows)))]
    {
        launch.command()
    }
}

/// 寫 job.json、啟動外掛、等它結束（期間轉送進度、可取消）、讀回 result.json。
/// stdout／stderr 存在 job 資料夾。
pub fn run_job(
    launch: &Launch,
    job_dir: &Path,
    job: &Job,
    cancel: Option<&AtomicBool>,
    progress: Option<&dyn Fn(f64, &str)>,
) -> Result<(PluginResult, PathBuf), String> {
    let job_path = job_dir.join(JOB_FILE);
    write_json(&job_path, job)?;
    let out = File::create(job_dir.join("stdout.log")).map_err(|e| e.to_string())?;
    let mut err = File::create(job_dir.join("stderr.log")).map_err(|e| e.to_string())?;
    let home = crate::home::Home::resolve();
    let settings = home.settings();
    let mut cmd = if settings.background() { background_command(launch) } else { launch.command() };
    cmd.arg("--job").arg(&job_path).current_dir(job_dir).stdin(Stdio::null());
    // 權限範圍：環境變數只給白名單、暫存放在工作資料夾裡；Linux 上只能寫工作資料夾與宣告過的地方
    let tmp = job_dir.join("tmp");
    std::fs::create_dir_all(&tmp).map_err(|e| format!("無法建立 {}：{e}", tmp.display()))?;
    let limits = if settings.sandbox() {
        crate::sandbox::scrub_env(&mut cmd, &tmp);
        let mut full = vec![job_dir.to_path_buf()];
        full.extend(crate::sandbox::declared_writes(&home.root, &job.plugin, &launch.writes)?);
        crate::sandbox::limits(&full)?
    } else {
        crate::sandbox::Limits::none("設定裡關掉了外掛的權限限制")
    };
    limits.attach(&mut cmd);
    let _ = writeln!(err, "[bmcoach] {}", limits.note_zh);
    cmd.stdout(Stdio::from(out)).stderr(Stdio::from(err));
    cmd.env("BMCOACH_HOME", &home.root);
    // 外掛裡的模型推論（onnxruntime、OpenCV）最多用幾個執行緒：保留核心給別的程式
    cmd.env("BMCOACH_THREADS", settings.analysis_threads().to_string());
    // 外掛自己再開的子行程（例如 ffmpeg）放在同一個行程群組，取消時一起結束
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(|e| {
        if limits.active() {
            format!("無法啟動 {}：{e}（寫入限制套不上；可以在設定裡把 sandbox 關掉再試）", launch.program.display())
        } else {
            format!("無法啟動 {}：{e}", launch.program.display())
        }
    })?;
    drop(limits);
    // 記下行程編號：主程式要是閃退，下次啟動才找得到還在跑的外掛
    let _ = std::fs::write(job_dir.join(PID_FILE), child.id().to_string());
    let prog_path = job_dir.join(PROGRESS_FILE);
    let mut last_stamp = String::new();
    let mut wait = Duration::from_millis(5);
    // 卡住偵測：進度檔、stdout、stderr 都沒變超過時限就結束它（不然後面的工作永遠排不到）
    let stall = settings.stall_limit(launch.stall_timeout_s);
    let mut activity = String::new();
    let mut last_active = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {}
            Err(e) => return Err(format!("等待外掛時出錯：{e}")),
        }
        let now_activity = format!("{}|{}|{}", progress_stamp(&prog_path), progress_stamp(&job_dir.join("stdout.log")), progress_stamp(&job_dir.join("stderr.log")));
        if now_activity != activity {
            activity = now_activity;
            last_active = Instant::now();
        }
        let stalled = stall.is_some_and(|d| last_active.elapsed() > d);
        if stalled || cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            #[cfg(unix)]
            {
                // `--` 不能省：Linux（procps）的 kill 會把 `-1234` 當成選項、什麼也不殺卻回報成功，
                // 外掛開的子行程（ffmpeg、影片轉骨架的 Python）就會變孤兒繼續跑。
                let _ = Command::new("kill").args(["-KILL", "--"]).arg(format!("-{}", child.id())).stderr(Stdio::null()).status();
            }
            // Windows：連同外掛開的子行程（ffmpeg、Python 環境）一起結束
            #[cfg(windows)]
            {
                let _ = Command::new("taskkill").args(["/T", "/F", "/PID"]).arg(child.id().to_string()).stdout(Stdio::null()).stderr(Stdio::null()).status();
            }
            let _ = child.kill();
            let _ = child.wait();
            if stalled {
                let secs = stall.map_or(0, |d| d.as_secs());
                let span = if secs >= 120 { format!("{} 分鐘", secs / 60) } else { format!("{secs} 秒") };
                return Err(format!("逾時：{span}沒有任何進度，外掛可能卡住，已結束它（真的需要更久，可在設定調 stall_timeout_min）"));
            }
            return Err("已取消".into());
        }
        if let Some(cb) = progress {
            let stamp = progress_stamp(&prog_path);
            if stamp != "missing" && stamp != last_stamp {
                last_stamp = stamp;
                if let Ok(p) = read_json::<Progress>(&prog_path) {
                    cb(p.frac, &p.message_zh);
                }
            }
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(Duration::from_millis(200));
    };
    let res_path = job_dir.join(RESULT_FILE);
    if !res_path.exists() {
        let tail = std::fs::read_to_string(job_dir.join("stderr.log")).unwrap_or_default();
        let tail: String = tail.lines().rev().take(5).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" / ");
        return Err(format!("外掛沒有寫出 result.json（結束碼 {:?}）。stderr：{tail}", status.code()));
    }
    let res: PluginResult = read_json(&res_path)?;
    if res.protocol != PROTOCOL {
        return Err(format!("外掛回傳的協定版本 {} 不符", res.protocol));
    }
    // 協定：成功結束碼 0、失敗 1（都會寫 result.json）。寫了「成功」卻不是 0，多半是寫完結果才當掉，不能當成功
    if res.status == ResultStatus::Ok && !status.success() {
        let tail = std::fs::read_to_string(job_dir.join("stderr.log")).unwrap_or_default();
        let tail: String = tail.lines().rev().take(5).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" / ");
        let code = status.code().map(|c| c.to_string()).unwrap_or_else(|| "（被系統中止）".into());
        return Err(format!("外掛寫出「成功」的結果，但結束碼是 {code}（可能寫完結果後當掉）。stderr：{tail}"));
    }
    Ok((res, job_dir.to_path_buf()))
}

/// 外掛宣告的檔案（產出、發現檔）必須在它自己的工作資料夾裡：
/// 只能是相對路徑、不能有 `..`，符號連結也不能指到外面。
fn job_file(job_dir: &Path, rel: &str) -> Result<PathBuf, String> {
    use std::path::Component;
    let p = Path::new(rel);
    if rel.is_empty() || p.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(format!("外掛宣告的檔案「{rel}」不在它的工作資料夾裡（只能用相對路徑、不能有 ..）"));
    }
    let f = job_dir.join(p);
    if !f.is_file() {
        return Err(format!("外掛宣稱產出 {}，但檔案不存在", f.display()));
    }
    let inside = match (f.canonicalize(), job_dir.canonicalize()) {
        (Ok(cf), Ok(cj)) => cf.starts_with(&cj),
        _ => false,
    };
    if !inside {
        return Err(format!("外掛宣告的檔案「{rel}」實際指到工作資料夾外面（符號連結）"));
    }
    Ok(f)
}

/// 把產出登記到能力圖；產出種類必須在說明檔裡宣告過，檔案必須存在。
fn register(project_dir: &Path, job_dir: &Path, m: &Manifest, res: &PluginResult, idx: &mut SignalIndex) -> Result<(), String> {
    // 先全部驗過、再登記：只要有一筆不合格，整個外掛的產出都不登記（不能留下登記到一半的狀態）
    for pr in &res.produced {
        if !m.produces.contains(&pr.kind) {
            return Err(format!("外掛產出了沒宣告的種類「{}」", pr.kind));
        }
        job_file(job_dir, &pr.file)?;
    }
    for pr in &res.produced {
        let f = job_file(job_dir, &pr.file)?;
        if idx.get(&pr.kind).is_some_and(|e| e.producer == USER) {
            continue; // 使用者手動提供的優先（例：手動點的球場角點）
        }
        let rel = f.strip_prefix(project_dir).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| f.to_string_lossy().into_owned());
        idx.set(SignalEntry {
            kind: pr.kind.clone(),
            file: rel,
            quality: pr.quality,
            coverage: pr.coverage,
            n: pr.n,
            producer: m.id.clone(),
            note_zh: pr.note_zh.clone(),
            deps: pr.deps.iter().map(|d| job_dir.join(d).to_string_lossy().into_owned()).collect(),
        });
    }
    Ok(())
}

/// 讀外掛的發現檔（沒有宣告發現檔＝沒有發現）。讀不了只算這個外掛失敗，不能拖垮整次分析。
fn read_findings(job_dir: &Path, res: &PluginResult) -> Result<Vec<Finding>, String> {
    let Some(ff) = &res.findings_file else { return Ok(Vec::new()) };
    let f = job_file(job_dir, ff).map_err(|e| format!("外掛回報成功，但發現檔有問題：{e}"))?;
    read_json(&f).map_err(|e| format!("外掛回報成功，但發現檔 {ff} 讀不了：{e}"))
}

/// 合併發現：等級由主程式依專案門檻重新計算，外掛不能自己決定。回傳這次提出幾條有等級的發現。
fn merge_findings(
    list: Vec<Finding>,
    m: &Manifest,
    res: &PluginResult,
    policy: &bm_core::evidence::TierPolicy,
    log: &mut FindingLog,
    emitted: &mut BTreeSet<String>,
) -> usize {
    // 外掛說這次沒辦法判斷的：當成有提出（不撤回），但不更新確認時間＝過期
    for id in &res.unverifiable {
        emitted.insert(id.clone());
    }
    let mut n = 0;
    for mut f in list {
        f.producer = m.id.clone();
        f.decide(policy);
        emitted.insert(f.id.clone());
        if f.tier().is_some() {
            n += 1;
        }
        log.upsert(f);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use bm_core::signal::SignalEntry;

    fn plugin(id: &str, requires: serde_json::Value, produces: &[&str]) -> Installed {
        let m = serde_json::json!({ "protocol": 1, "id": id, "version": "0.1.0", "title_zh": id, "kind": "analysis", "status": "ready",
                                    "stage": "initial", "requires": requires, "produces": produces });
        Installed { manifest: serde_json::from_value(m).unwrap(), dir: PathBuf::new(), entry: None }
    }

    fn pipeline() -> Vec<Installed> {
        vec![
            plugin("import", serde_json::json!([{ "kind": "perception_contract", "any_of": "source" }, { "kind": "gb_output", "any_of": "source" }]),
                   &["pose2d", "court_corners", "multicam"]),
            plugin("court", serde_json::json!([{ "kind": "court_corners", "min_quality": 0.3 }]), &["court_map"]),
            plugin("multiview", serde_json::json!([{ "kind": "multicam", "min_n": 2 }]), &["multiview_calib"]),
            plugin("triangulate", serde_json::json!([{ "kind": "multicam", "min_n": 2 }, { "kind": "multiview_calib" }]), &["pose3d", "shuttle3d"]),
            plugin("footwork", serde_json::json!([{ "kind": "pose2d", "min_coverage": 0.3 }, { "kind": "court_map", "optional": true }, { "kind": "pose3d", "optional": true }]), &["split_steps"]),
            plugin("stroke", serde_json::json!([{ "kind": "shuttle3d", "any_of": "traj" }, { "kind": "court_map", "any_of": "traj" }]), &["stroke_types"]),
        ]
    }

    fn base(entries: &[(&str, f64, u64)]) -> SignalIndex {
        let mut idx = SignalIndex::default();
        for (kind, coverage, n) in entries {
            idx.set(SignalEntry { kind: kind.to_string(), file: "x".into(), quality: 1.0, coverage: *coverage, n: *n, producer: "user".into(), note_zh: None, deps: Vec::new() });
        }
        idx
    }

    fn need(sel: &[&str], idx: &SignalIndex) -> Vec<String> {
        let ps = pipeline();
        let refs: Vec<&Installed> = ps.iter().collect();
        with_prerequisites(&sel.iter().map(|s| s.to_string()).collect(), &refs, idx).into_iter().collect()
    }

    #[test]
    fn single_camera_does_not_pull_in_3d_steps() {
        let one = base(&[("perception_contract", 1.0, 1)]);
        assert_eq!(need(&["footwork"], &one), ["court", "footwork", "import"]);
        assert_eq!(need(&["stroke"], &one), ["court", "import", "stroke"], "有單機位的路（球場標定）就夠，不帶三角化");
        // 兩支機位：3D 那一路跑得了，照樣帶入（結果要跟全部跑時一樣）
        let two = base(&[("perception_contract", 1.0, 2)]);
        assert_eq!(need(&["footwork"], &two), ["court", "footwork", "import", "multiview", "triangulate"]);
    }

    #[test]
    fn existing_input_below_the_bar_still_pulls_in_its_producer() {
        // 你給的骨架覆蓋率 10%，步法要 30%：要帶入能重新產生骨架的匯入
        let low = base(&[("pose2d", 0.1, 1), ("court_map", 1.0, 1), ("perception_contract", 1.0, 1)]);
        assert!(need(&["footwork"], &low).contains(&"import".to_string()));
        let fine = base(&[("pose2d", 0.5, 1), ("court_map", 1.0, 1), ("perception_contract", 1.0, 1)]);
        assert_eq!(need(&["footwork"], &fine), ["footwork"], "現有輸入夠好就不必重跑上游");
    }

    #[test]
    fn a_second_lock_on_the_same_project_is_refused() {
        let d = std::env::temp_dir().join(format!("bm-lock-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let first = lock_project(&d).unwrap();
        let again = lock_project(&d);
        assert!(again.is_err_and(|e| e.contains("另一個程式")), "同一個專案不能同時分析兩次");
        drop(first);
        assert!(lock_project(&d).is_ok(), "第一個放開之後就能再分析");
    }
}
