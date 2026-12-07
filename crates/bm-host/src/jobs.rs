//! 背景工作：一次只跑一個分析（避免同時吃滿電腦），其他排隊。
//!
//! - 關掉瀏覽器分頁不影響：工作在主程式裡跑
//! - 外掛崩潰只會讓那個外掛失敗；工作執行緒本身也包了 panic 保護，不會拖垮介面
//! - 進度寫進專案的 `status.json`；主程式重開時，沒跑完的工作標成「中斷」

use crate::home::Home;
use crate::projectops;
use crate::registry;
use crate::run::{self, RunEvent, RunOptions};
use bm_core::plugin::{read_json, write_json_safe};
use bm_core::report::ModuleStatus;
use bm_core::time::unix_now;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

pub const STATUS_FILE: &str = "status.json";

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    Analyze,
    Demo,
    DemoFull,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    WaitingInstall,
    Running,
    Done,
    Failed,
    Cancelled,
    Interrupted,
}

impl JobState {
    pub fn active(self) -> bool {
        matches!(self, JobState::Queued | JobState::WaitingInstall | JobState::Running)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepInfo {
    pub id: String,
    pub title_zh: String,
    /// running / ran / failed / blocked / skipped
    pub state: String,
    pub elapsed_ms: u64,
    pub detail_zh: String,
    pub frac: Option<f64>,
    pub reused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobInfo {
    pub id: u64,
    pub project: String,
    pub kind: JobKind,
    pub state: JobState,
    pub fresh: bool,
    pub created_unix: u64,
    pub started_unix: u64,
    pub finished_unix: u64,
    pub steps: Vec<StepInfo>,
    pub message_zh: String,
    pub run: Option<u32>,
    /// 目前是第幾步／共幾步（介面顯示「7/29」）
    #[serde(default)]
    pub step_no: usize,
    #[serde(default)]
    pub step_total: usize,
}

struct Entry {
    info: JobInfo,
    cancel: Arc<AtomicBool>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    list: Vec<Entry>,
    queue: VecDeque<u64>,
}

pub struct Jobs {
    inner: Mutex<Inner>,
    cv: Condvar,
    home: Home,
}

impl Jobs {
    pub fn new(home: Home) -> Arc<Jobs> {
        let jobs = Arc::new(Jobs { inner: Mutex::new(Inner { next: 1, ..Default::default() }), cv: Condvar::new(), home });
        jobs.mark_interrupted();
        jobs
    }

    fn project_dir(&self, project: &str) -> PathBuf {
        self.home.projects().join(project)
    }

    /// 上次沒跑完（程式被關掉）的工作標成中斷。
    fn mark_interrupted(&self) {
        let Ok(rd) = std::fs::read_dir(self.home.projects()) else { return };
        for e in rd.flatten() {
            let p = e.path().join(STATUS_FILE);
            if let Ok(mut info) = read_json::<JobInfo>(&p) {
                if info.state.active() {
                    // 專案鎖還被別人拿著＝另一個主程式正在跑它（共用同一個資料夾），不是閃退留下的：不能動
                    let Ok(_held) = crate::run::lock_project(&e.path()) else { continue };
                    // 主程式閃退時外掛不會跟著停（它們在自己的行程群組）：還在跑的先結束
                    crate::run::kill_leftovers(&e.path());
                    info.state = JobState::Interrupted;
                    info.message_zh = "上次分析沒有跑完（程式被關掉）；按「重新分析」再跑一次".into();
                    for s in info.steps.iter_mut().filter(|s| s.state == "running") {
                        s.state = "failed".into();
                        s.detail_zh = "中斷".into();
                    }
                    let _ = write_json_safe(&p, &info);
                }
            }
        }
    }

    pub fn submit(&self, project: &str, kind: JobKind, fresh: bool) -> Result<JobInfo, String> {
        let mut g = lock(&self.inner);
        if g.list.iter().any(|e| e.info.project == project && e.info.state.active()) {
            return Err("這個專案已經在分析或排隊了".into());
        }
        let id = g.next;
        g.next += 1;
        let info = JobInfo {
            id,
            project: project.to_string(),
            kind,
            state: JobState::Queued,
            fresh,
            created_unix: unix_now(),
            started_unix: 0,
            finished_unix: 0,
            steps: Vec::new(),
            message_zh: if g.queue.is_empty() { "準備開始".into() } else { format!("排隊中（前面還有 {} 個）", g.queue.len()) },
            run: None,
            step_no: 0,
            step_total: 0,
        };
        let _ = write_json_safe(&self.project_dir(project).join(STATUS_FILE), &info);
        g.list.push(Entry { info: info.clone(), cancel: Arc::new(AtomicBool::new(false)) });
        g.queue.push_back(id);
        // 只保留最近 50 筆已結束的紀錄（記憶體內；專案資料夾裡的紀錄不動）
        let finished: Vec<u64> = g.list.iter().filter(|e| !e.info.state.active()).map(|e| e.info.id).collect();
        if finished.len() > 50 {
            let drop_ids: Vec<u64> = finished[..finished.len() - 50].to_vec();
            g.list.retain(|e| !drop_ids.contains(&e.info.id));
        }
        drop(g);
        self.cv.notify_all();
        Ok(info)
    }

    /// 改了設定（哪個是你、範本、手動球場）之後重新分析。改設定前已確認沒有分析在跑（專案鎖），
    /// 所以這個專案若已經有一筆在排隊或剛開始，它會讀到剛改好的設定：沿用那一筆，不回「已經在排隊」的錯誤。
    pub fn submit_after_change(&self, project: &str) -> Result<JobInfo, String> {
        let g = lock(&self.inner);
        if let Some(e) = g.list.iter().find(|e| e.info.project == project && e.info.state.active()) {
            return Ok(e.info.clone());
        }
        drop(g);
        self.submit(project, JobKind::Analyze, false)
    }

    pub fn cancel(&self, id: u64) -> Result<(), String> {
        let mut g = lock(&self.inner);
        let e = g.list.iter_mut().find(|e| e.info.id == id).ok_or("找不到這個工作")?;
        if !e.info.state.active() {
            return Err("這個工作已經結束了".into());
        }
        e.cancel.store(true, Ordering::Relaxed);
        if e.info.state == JobState::Queued {
            e.info.state = JobState::Cancelled;
            e.info.message_zh = "已取消".into();
            e.info.finished_unix = unix_now();
            let info = e.info.clone();
            g.queue.retain(|q| *q != id);
            drop(g);
            let _ = write_json_safe(&self.project_dir(&info.project).join(STATUS_FILE), &info);
        }
        Ok(())
    }

    pub fn list(&self) -> Vec<JobInfo> {
        lock(&self.inner).list.iter().map(|e| e.info.clone()).collect()
    }

    /// 專案目前的工作狀態（記憶體裡沒有就讀專案資料夾裡的紀錄）。
    pub fn status_of(&self, project: &str) -> Option<JobInfo> {
        let g = lock(&self.inner);
        if let Some(e) = g.list.iter().rev().find(|e| e.info.project == project) {
            return Some(e.info.clone());
        }
        drop(g);
        read_json(&self.project_dir(project).join(STATUS_FILE)).ok()
    }

    fn update(&self, id: u64, f: impl FnOnce(&mut JobInfo)) {
        let mut g = lock(&self.inner);
        if let Some(e) = g.list.iter_mut().find(|e| e.info.id == id) {
            f(&mut e.info);
            let info = e.info.clone();
            drop(g);
            let _ = write_json_safe(&self.project_dir(&info.project).join(STATUS_FILE), &info);
        }
    }

    /// 背景執行緒：一個接一個跑。`installing` 回報安裝器是否還在忙（忙的時候先等）。
    pub fn start_worker(self: &Arc<Self>, installing: Arc<dyn Fn() -> bool + Send + Sync>) {
        let jobs = Arc::clone(self);
        std::thread::Builder::new()
            .name("bmcoach-jobs".into())
            .spawn(move || loop {
                let (id, cancel) = {
                    let mut g = lock(&jobs.inner);
                    loop {
                        if let Some(id) = g.queue.pop_front() {
                            let c = g.list.iter().find(|e| e.info.id == id).map(|e| Arc::clone(&e.cancel));
                            if let Some(c) = c {
                                break (id, c);
                            }
                            continue;
                        }
                        g = jobs.cv.wait(g).unwrap_or_else(|e| e.into_inner());
                    }
                };
                let jobs2 = Arc::clone(&jobs);
                let installing2 = Arc::clone(&installing);
                let cancel2 = Arc::clone(&cancel);
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || jobs2.execute(id, &cancel2, &*installing2)));
                if r.is_err() {
                    jobs.update(id, |j| {
                        j.state = JobState::Failed;
                        j.message_zh = "主程式內部錯誤（已攔下，介面不受影響）；請重新分析".into();
                        j.finished_unix = unix_now();
                    });
                }
            })
            .expect("無法啟動背景工作執行緒");
    }

    fn execute(&self, id: u64, cancel: &AtomicBool, installing: &dyn Fn() -> bool) {
        let Some(info) = self.list().into_iter().find(|j| j.id == id) else { return };
        if installing() {
            self.update(id, |j| {
                j.state = JobState::WaitingInstall;
                j.message_zh = "第一次使用：正在準備分析工具，準備好會自動開始".into();
            });
            while installing() && !cancel.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        if cancel.load(Ordering::Relaxed) {
            self.update(id, |j| {
                j.state = JobState::Cancelled;
                j.message_zh = "已取消".into();
                j.finished_unix = unix_now();
            });
            return;
        }
        self.update(id, |j| {
            j.state = JobState::Running;
            j.started_unix = unix_now();
            j.message_zh = "分析中".into();
        });
        let dir = self.project_dir(&info.project);
        let reg = registry::discover();
        if matches!(info.kind, JobKind::Demo | JobKind::DemoFull) {
            self.update(id, |j| j.message_zh = "產生示範資料".into());
            let r = match reg.find("synth") {
                Some(s) => projectops::make_demo_with(&dir, s, Some(cancel), info.kind == JobKind::DemoFull),
                None => Err("沒有安裝「示範資料產生器」外掛".into()),
            };
            if let Err(e) = r {
                self.finish(id, Err(e), cancel);
                return;
            }
        }
        let on_event = |e: RunEvent| {
            self.update(id, |j| match e {
                RunEvent::Started { id, title_zh, step, total } => {
                    j.message_zh = format!("{step}/{total}：正在跑「{title_zh}」");
                    j.step_no = step;
                    j.step_total = total;
                    j.steps.push(StepInfo { id, title_zh, state: "running".into(), elapsed_ms: 0, detail_zh: String::new(), frac: None, reused: false });
                }
                RunEvent::Progress { id, frac, message_zh } => {
                    if let Some(s) = j.steps.iter_mut().rev().find(|s| s.id == id) {
                        s.frac = Some(frac);
                        s.detail_zh = message_zh;
                    }
                }
                RunEvent::Finished { id, status, elapsed_ms, detail_zh, reused, .. } => {
                    if let Some(s) = j.steps.iter_mut().rev().find(|s| s.id == id) {
                        s.state = match status {
                            ModuleStatus::Ran => "ran",
                            ModuleStatus::Failed => "failed",
                            ModuleStatus::Blocked => "blocked",
                            ModuleStatus::Planned => "planned",
                            ModuleStatus::Skipped => "skipped",
                        }
                        .into();
                        s.elapsed_ms = elapsed_ms;
                        s.detail_zh = detail_zh;
                        s.reused = reused;
                        s.frac = Some(1.0);
                    }
                }
            })
        };
        let opts = RunOptions { quiet: true, fresh: info.fresh, cancel: Some(cancel), on_event: Some(&on_event), ..Default::default() };
        let r = run::run_project(&dir, &reg, &opts).map(|s| s.run);
        self.finish(id, r, cancel);
    }

    fn finish(&self, id: u64, r: Result<u32, String>, cancel: &AtomicBool) {
        self.update(id, |j| {
            j.finished_unix = unix_now();
            match r {
                Ok(run) => {
                    j.state = JobState::Done;
                    j.run = Some(run);
                    let failed = j.steps.iter().filter(|s| s.state == "failed").count();
                    j.message_zh = if failed > 0 { format!("完成（{failed} 個外掛失敗，詳見執行狀態）") } else { "完成".into() };
                }
                Err(e) => {
                    j.state = if cancel.load(Ordering::Relaxed) { JobState::Cancelled } else { JobState::Failed };
                    j.message_zh = e;
                }
            }
        });
    }
}
