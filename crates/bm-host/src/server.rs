//! 本機介面伺服器：只聽 127.0.0.1，用瀏覽器當介面。只用標準函式庫。
//!
//! 安全：只接受本機連線；檢查 Host 標頭（防 DNS rebinding）；API 需要每次啟動隨機產生的
//! 通行碼（嵌在介面頁面裡，其他網站讀不到）。
//!
//! 不當機：每個連線一條執行緒、有逾時、有數量上限；請求處理包了 panic 保護；
//! 分析與安裝都在背景執行緒，介面請求永遠不會等它們。

use crate::home::Home;
use crate::http::{self, Request, Response};
use crate::inspect;
use crate::install::{self, InstallItem, InstallStatus, ItemState};
use crate::jobs::{lock, JobKind, Jobs};
use crate::projectops;
use crate::registry::{self, Registry};
use crate::tactics;
use crate::templates;
use bm_core::catalog::{version_cmp, Catalog, CatalogPlugin};
use bm_core::court::Handedness;
use bm_core::finding::{Finding, FindingLog, RevisionKind};
use bm_core::plugin::{read_json, resolve, write_json_safe, PluginStatus, Warmup};
use bm_core::project::{Discipline, ProjectFile, SourceRef, FINDINGS_FILE, PROJECT_FILE, RUNS_FILE, SIGNALS_FILE};
use bm_core::report::RunSummary;
use bm_core::signal::{kinds, SignalIndex};
use bm_core::time::{clock, unix_now};
use serde_json::{json, Value};
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 8737;
const MAX_CONNS: usize = 48;
const INDEX_HTML: &str = include_str!("../ui/index.html");
const APP_JS: &str = include_str!("../ui/app.js");
const TACTICS_JS: &str = include_str!("../ui/tactics.js");
const APP_CSS: &str = include_str!("../ui/app.css");

#[derive(Default)]
struct CatalogCache {
    location: Option<String>,
    catalog: Option<Catalog>,
    error: Option<String>,
}

pub struct App {
    home: Home,
    token: String,
    port: u16,
    install: Arc<Mutex<InstallStatus>>,
    queue: Mutex<Vec<CatalogPlugin>>,
    catalog: Mutex<CatalogCache>,
    jobs: Arc<Jobs>,
    conns: AtomicUsize,
}

fn random_hex() -> String {
    let mut s = String::new();
    for i in 0..2u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_u32(std::process::id());
        s.push_str(&format!("{:016x}", h.finish()));
    }
    s
}

/// UTC 時間戳記（專案資料夾名稱用）：20261123-081300
pub fn stamp(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let secs = unix % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe as i64 + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn open_browser(url: &str) {
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    } else if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    if let Ok(mut child) = cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// 已經有一個 bmcoach 在這個連接埠上跑了嗎？
fn existing_instance(port: u16) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_millis(800)));
    let req = format!("GET /api/ping HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if s.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = String::new();
    let _ = s.read_to_string(&mut buf);
    buf.contains("\"app\":\"bmcoach\"")
}

/// 慢的外掛（例如姿態模型）可以在開啟時先在背景暖機；一般外掛不會。
fn warmup(reg: &Registry) {
    for p in reg.plugins.iter().filter(|p| p.manifest.warmup == Warmup::Background) {
        if let Some(l) = p.launch() {
            if let Ok(mut child) = l.command().arg("--warmup").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
        }
    }
}

pub fn serve(port: Option<u16>, open: bool) -> Result<(), String> {
    let home = Home::resolve();
    home.ensure()?;
    let pref = port.unwrap_or(DEFAULT_PORT);
    if port.is_none() && existing_instance(pref) {
        let url = format!("http://127.0.0.1:{pref}/");
        println!("羽球 AI 教練已經在執行：{url}");
        if open {
            open_browser(&url);
        }
        return Ok(());
    }
    let listener = match TcpListener::bind(("127.0.0.1", pref)) {
        Ok(l) => l,
        Err(e) if port.is_some() && pref != 0 => return Err(format!("連接埠 {pref} 無法使用：{e}")),
        Err(_) => (1..=10)
            .find_map(|i| TcpListener::bind(("127.0.0.1", pref + i)).ok())
            .or_else(|| TcpListener::bind(("127.0.0.1", 0)).ok())
            .ok_or("找不到可用的連接埠")?,
    };
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let install = Arc::new(Mutex::new(InstallStatus::default()));
    let jobs = Jobs::new(home.clone());
    let inst2 = Arc::clone(&install);
    jobs.start_worker(Arc::new(move || lock(&inst2).running));
    let app = Arc::new(App {
        home,
        token: random_hex(),
        port,
        install,
        queue: Mutex::new(Vec::new()),
        catalog: Mutex::new(CatalogCache::default()),
        jobs,
        conns: AtomicUsize::new(0),
    });
    warmup(&registry::discover());
    let url = format!("http://127.0.0.1:{port}/");
    println!("羽球 AI 教練已啟動：{url}");
    println!("資料夾：{}", app.home.root.display());
    println!("（關掉這個視窗會停止程式；關掉瀏覽器分頁不影響背景分析，之後再打開網址就能看結果）");
    if open {
        open_browser(&url);
    }
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        if app.conns.load(Ordering::Relaxed) >= MAX_CONNS {
            let _ = http::write_response(&mut stream, &Response::error(503, "忙碌中，請稍後再試"));
            continue;
        }
        app.conns.fetch_add(1, Ordering::Relaxed);
        let app2 = Arc::clone(&app);
        let spawned = std::thread::Builder::new().name("bmcoach-http".into()).spawn(move || {
            handle(&app2, stream);
            app2.conns.fetch_sub(1, Ordering::Relaxed);
        });
        if spawned.is_err() {
            app.conns.fetch_sub(1, Ordering::Relaxed);
        }
    }
    Ok(())
}

fn handle(app: &Arc<App>, mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
    let Ok(mut req) = http::read_request(&mut stream) else { return };
    let resp = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| route(app, &mut req, &mut stream)))
        .unwrap_or_else(|_| Response::error(500, "內部錯誤（已攔下，程式繼續執行）"));
    let _ = http::write_response(&mut stream, &resp);
    http::finish(&mut stream, &req);
}

fn host_ok(app: &App, req: &Request) -> bool {
    let Some(h) = req.header("host") else { return false };
    let p = app.port;
    [format!("127.0.0.1:{p}"), format!("localhost:{p}"), format!("[::1]:{p}")].iter().any(|ok| ok == h)
}

fn route(app: &Arc<App>, req: &mut Request, stream: &mut TcpStream) -> Response {
    if !host_ok(app, req) {
        return Response::error(403, "只接受本機網址");
    }
    let path = req.path.clone();
    match (req.method.as_str(), path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            return Response::bytes("text/html; charset=utf-8", INDEX_HTML.replace("__BM_TOKEN__", &app.token).into_bytes())
        }
        ("GET", "/app.js") => return Response::bytes("text/javascript; charset=utf-8", APP_JS.as_bytes().to_vec()),
        ("GET", "/tactics.js") => return Response::bytes("text/javascript; charset=utf-8", TACTICS_JS.as_bytes().to_vec()),
        ("GET", "/app.css") => return Response::bytes("text/css; charset=utf-8", APP_CSS.as_bytes().to_vec()),
        ("GET", "/favicon.ico") => return Response { status: 204, content_type: "text/plain", body: Vec::new() },
        ("GET", "/api/ping") => return Response::json(&json!({ "app": "bmcoach", "version": bm_core::VERSION })),
        _ => {}
    }
    if !path.starts_with("/api/") {
        return Response::error(404, "找不到");
    }
    if req.header("x-bm-token") != Some(app.token.as_str()) {
        return Response::error(403, "通行碼不符（請重新整理頁面）");
    }
    if req.chunked {
        return Response::error(501, "不支援分段傳輸（Transfer-Encoding）；請用一般上傳");
    }
    if req.bad_length {
        return Response::error(400, "Content-Length 格式錯誤");
    }
    match api(app, req, stream, &path) {
        Ok(r) => r,
        Err((code, msg)) => Response::error(code, &msg),
    }
}

type ApiResult = Result<Response, (u16, String)>;

fn bad(msg: impl Into<String>) -> (u16, String) {
    (400, msg.into())
}

fn body_json(stream: &mut TcpStream, req: &mut Request) -> Result<Value, (u16, String)> {
    let b = http::read_body(stream, req, 4 << 20).map_err(|e| (413, e))?;
    if b.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&b).map_err(|e| bad(format!("JSON 格式錯誤：{e}")))
}

fn api(app: &Arc<App>, req: &mut Request, stream: &mut TcpStream, path: &str) -> ApiResult {
    let seg: Vec<&str> = path.trim_start_matches("/api/").split('/').filter(|s| !s.is_empty()).collect();
    match (req.method.as_str(), seg.as_slice()) {
        ("GET", ["state"]) => Ok(Response::json(&state(app, req.query.contains_key("reload")))),
        ("POST", ["install"]) => {
            let v = body_json(stream, req)?;
            let ids: Vec<String> = v["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            start_install(app, ids).map_err(bad)?;
            Ok(Response::json(&*lock(&app.install)))
        }
        ("POST", ["settings"]) => {
            let v = body_json(stream, req)?;
            let mut s = app.home.settings();
            if let Some(r) = v.get("repo") {
                s.repo = r.as_str().map(str::trim).filter(|x| !x.is_empty()).map(String::from);
            }
            apply_perf_settings(&mut s, &v).map_err(bad)?;
            write_json_safe(&app.home.root.join("settings.json"), &s).map_err(|e| (500, e))?;
            *lock(&app.catalog) = CatalogCache::default();
            Ok(Response::json(&state(app, true)))
        }
        ("GET", ["fs"]) => {
            let p = req.query.get("path").cloned().filter(|p| !p.is_empty()).unwrap_or_else(|| inspect::roots().first().cloned().unwrap_or_else(|| "/".into()));
            inspect::list_dir(&p).map(|l| Response::json(&l)).map_err(bad)
        }
        ("POST", ["inspect"]) => {
            let v = body_json(stream, req)?;
            let paths: Vec<String> = v["paths"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            Ok(Response::json(&paths.iter().map(|p| inspect::inspect(p)).collect::<Vec<_>>()))
        }
        ("POST", ["upload"]) => upload(app, req, stream),
        ("POST", ["projects"]) => {
            let v = body_json(stream, req)?;
            create_project(app, &v)
        }
        ("POST", ["demo"]) => {
            let v = body_json(stream, req)?;
            let full = v["full"].as_bool().unwrap_or(false);
            let id = new_project_dir(app, if full { "demo-full" } else { "demo" }).map_err(|e| (500, e))?;
            let job = app.jobs.submit(&id, if full { JobKind::DemoFull } else { JobKind::Demo }, false).map_err(|e| (409, e))?;
            Ok(Response::json(&json!({ "id": id, "job": job })))
        }
        ("GET", ["projects", id]) => project_detail(app, id),
        ("GET", ["projects", id, "anim"]) => anim(app, id),
        ("POST", ["projects", id, "run"]) => {
            let v = body_json(stream, req)?;
            project_dir(app, id)?;
            let job = app.jobs.submit(id, JobKind::Analyze, v["fresh"].as_bool().unwrap_or(false)).map_err(|e| (409, e))?;
            Ok(Response::json(&job))
        }
        ("POST", ["projects", id, "selection"]) => {
            // {"selected": ["footwork", …]} 或 {"selected": null}（＝全部）
            let v = body_json(stream, req)?;
            let dir = project_dir(app, id)?;
            let sel = match &v["selected"] {
                Value::Null => None,
                Value::Array(a) => Some(a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>()),
                _ => return Err(bad("selected 要是外掛編號的陣列或 null")),
            };
            projectops::set_selection(&dir, sel).map_err(bad)?;
            Ok(Response::json(&json!({ "ok": true })))
        }
        ("POST", ["projects", id, "identity"]) => {
            let v = body_json(stream, req)?;
            let dir = project_dir(app, id)?;
            let me = me_of(&v)?;
            let hand = if v["left_handed"].as_bool().unwrap_or(false) { Handedness::Left } else { Handedness::Right };
            projectops::set_identity(&dir, me, hand).map_err(busy_or(500))?;
            let job = app.jobs.submit_after_change(id).map_err(|e| (409, e))?;
            Ok(Response::json(&job))
        }
        // 打哪一種：{"discipline": "ms"|"ws"|"md"|"wd"|"xd"|null}。比較基準跟著換時才需要重新分析
        ("POST", ["projects", id, "discipline"]) => {
            let v = body_json(stream, req)?;
            let dir = project_dir(app, id)?;
            let changed = tactics::set_discipline(&dir, discipline_of(&v)?).map_err(busy_or(500))?;
            let analyzed = dir.join(crate::run::RUN_METRICS_FILE).is_file();
            let job = if changed && analyzed { Some(app.jobs.submit_after_change(id).map_err(|e| (409, e))?) } else { None };
            Ok(Response::json(&json!({ "ok": true, "job": job })))
        }
        // 戰術庫（全部）與職業統計；加上專案時，再依那次量到的數字排順序
        ("GET", ["tactics"]) => Ok(Response::json(&json!({ "library": tactics::library(), "reference": tactics::reference() }))),
        ("GET", ["projects", id, "tactics", d]) => {
            let dir = project_dir(app, id)?;
            let d = Discipline::parse(d).ok_or(bad("項目要是 ms、ws、md、wd 或 xd"))?;
            let metrics: std::collections::BTreeMap<String, f64> = read_json(&dir.join(crate::run::RUN_METRICS_FILE)).unwrap_or_default();
            Ok(Response::json(&tactics::plan(d, &metrics)))
        }
        ("GET", ["templates"]) => {
            let list: Vec<templates::Summary> = templates::list(&app.home).iter().map(templates::Summary::from).collect();
            Ok(Response::json(&list))
        }
        ("POST", ["templates"]) => {
            // 從一個或多個專案建範本（例：教練、想學的選手的影片）
            let v = body_json(stream, req)?;
            let name = v["name"].as_str().unwrap_or("").to_string();
            let ids: Vec<String> = v["projects"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            if ids.is_empty() {
                return Err(bad("要選至少一個專案"));
            }
            let mut ps = Vec::new();
            for pid in &ids {
                let d = project_dir(app, pid)?;
                let pname = projectops::load(&d).ok().and_then(|p| p.name).unwrap_or_else(|| pid.clone());
                ps.push((pname, d));
            }
            let t = templates::build(&name, &ps, "player").map_err(bad)?;
            let id = templates::save(&app.home, &t).map_err(|e| (500, e))?;
            Ok(Response::json(&json!({ "id": id, "name_zh": t.name_zh, "traits_zh": t.traits_zh, "n_metrics": t.metrics.len() })))
        }
        ("POST", ["projects", id, "name"]) => {
            let v = body_json(stream, req)?;
            let dir = project_dir(app, id)?;
            let name = v["name"].as_str().ok_or(bad("需要名稱"))?;
            projectops::set_name(&dir, name).map_err(busy_or(400))?;
            Ok(Response::json(&json!({ "ok": true })))
        }
        ("POST", ["projects", id, "archive"]) => {
            let v = body_json(stream, req)?;
            let dir = project_dir(app, id)?;
            let archived = v["archived"].as_bool().ok_or(bad("archived 要是 true 或 false"))?;
            projectops::set_archived(&dir, archived).map_err(busy_or(500))?;
            Ok(Response::json(&json!({ "ok": true })))
        }
        ("POST", ["projects", id, "template"]) => {
            let v = body_json(stream, req)?;
            let dir = project_dir(app, id)?;
            let t = match v["template"].as_str() {
                Some(tid) => Some(templates::get(&app.home, tid).ok_or(bad("找不到這個範本"))?),
                None => None,
            };
            templates::apply(&dir, t.as_ref()).map_err(busy_or(500))?;
            let job = if v["run"].as_bool().unwrap_or(true) { Some(app.jobs.submit_after_change(id).map_err(|e| (409, e))?) } else { None };
            Ok(Response::json(&json!({ "ok": true, "job": job })))
        }
        ("GET", ["projects", id, "frame"]) => {
            let dir = project_dir(app, id)?;
            let p = frame_path(&dir).ok_or((404, "沒有畫面可以點（只有從影片分析的專案才有）".to_string()))?;
            let data = std::fs::read(&p).map_err(|e| (404, e.to_string()))?;
            Ok(Response::bytes("image/jpeg", data))
        }
        ("POST", ["projects", id, "court"]) => {
            let v = body_json(stream, req)?;
            let dir = project_dir(app, id)?;
            let corners = match v["corners"].as_array() {
                Some(a) if a.len() == 4 => {
                    let mut c = [[0.0f64; 2]; 4];
                    for (i, p) in a.iter().enumerate() {
                        c[i] = [p[0].as_f64().ok_or(bad("角點要是數字"))?, p[1].as_f64().ok_or(bad("角點要是數字"))?];
                    }
                    Some(c)
                }
                Some(_) => return Err(bad("要剛好四個角")),
                None => None,
            };
            projectops::set_manual_court(&dir, corners).map_err(busy_or(400))?;
            let job = app.jobs.submit_after_change(id).map_err(|e| (409, e))?;
            Ok(Response::json(&json!({ "ok": true, "job": job })))
        }
        ("GET", ["progress"]) => Ok(Response::json(&crate::progress::progress(&app.home))),
        ("POST", ["jobs", id, "cancel"]) => {
            let id: u64 = id.parse().map_err(|_| bad("工作編號錯誤"))?;
            app.jobs.cancel(id).map_err(bad)?;
            Ok(Response::json(&json!({ "ok": true })))
        }
        _ => Err((404, format!("沒有這個 API：{} {path}", req.method))),
    }
}

// ── 狀態 ──────────────────────────────────────────────

fn catalog(app: &App, reload: bool) -> (Option<String>, Option<Catalog>, Option<String>) {
    let mut c = lock(&app.catalog);
    let loc = install::repo_location(&app.home);
    if reload || c.location != loc || (c.catalog.is_none() && c.error.is_none()) {
        c.location = loc.clone();
        c.catalog = None;
        c.error = None;
        match &loc {
            Some(l) => match install::load_catalog(l) {
                Ok(cat) => c.catalog = Some(cat),
                Err(e) => c.error = Some(e),
            },
            None => c.error = Some("沒有設定外掛庫".into()),
        }
    }
    (c.location.clone(), c.catalog.clone(), c.error.clone())
}

fn state(app: &App, reload: bool) -> Value {
    let reg = registry::discover();
    let (loc, cat, cat_err) = catalog(app, reload);
    let plugins: Vec<Value> = reg
        .plugins
        .iter()
        .map(|p| {
            let m = &p.manifest;
            json!({
                "id": m.id, "version": m.version, "title_zh": m.title_zh, "description_zh": m.description_zh,
                "status": m.status, "stage": m.stage, "kind": m.kind,
                "ready": m.status == PluginStatus::Ready && p.entry.is_some(),
                "dir": p.dir.to_string_lossy(),
            })
        })
        .collect();
    let catalog_view: Option<Vec<Value>> = cat.as_ref().map(|c| {
        c.plugins
            .iter()
            .map(|p| {
                let inst = reg.find(&p.id).filter(|i| i.entry.is_some() || i.manifest.status == PluginStatus::Planned);
                let iv = inst.map(|i| i.manifest.version.clone());
                let update = iv.as_ref().is_some_and(|v| version_cmp(&p.version, v) == std::cmp::Ordering::Greater);
                json!({
                    "id": p.id, "version": p.version, "title_zh": p.title_zh, "description_zh": p.description_zh,
                    "group": p.group, "required": p.required, "recommended": p.recommended, "depends": p.depends,
                    "status": p.status, "stage": p.stage, "kind": p.kind, "size": p.size(),
                    "installed_version": iv, "update_available": update,
                })
            })
            .collect()
    });
    let jobs = app.jobs.list();
    let busy = jobs.iter().any(|j| j.state.active()) || lock(&app.install).running;
    json!({
        "app": "bmcoach",
        "version": bm_core::VERSION,
        "platform": bm_core::catalog::platform(),
        "home": app.home.root.to_string_lossy(),
        "repo": { "location": loc, "error": cat_err, "platform": cat.as_ref().map(|c| c.platform.clone()) },
        "install": &*lock(&app.install),
        "plugins": plugins,
        "catalog": catalog_view,
        "projects": project_list(app),
        "disciplines": Discipline::ALL.map(|d| json!({ "id": d, "name_zh": d.name_zh() })),
        "settings": perf_settings_view(&app.home.settings()),
        "jobs": jobs,
        "busy": busy,
        "warnings": reg.warnings,
    })
}

/// 介面看得到、改得到的執行設定（都有預設值；外掛沙箱這種安全設定不放在介面上）
fn perf_settings_view(s: &crate::home::Settings) -> Value {
    json!({
        "background_priority": s.background(),
        "reserve_cores": s.reserve_cores.unwrap_or(1),
        "stall_timeout_min": s.stall_timeout_min.unwrap_or(30),
        "upload_limit_mb": s.upload_limit_mb.unwrap_or(20 * 1024),
        "cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2),
    })
}

/// 從介面改執行設定：只改有給的欄位；範圍不對就整個不存，說清楚哪一欄、可以填多少。
fn apply_perf_settings(s: &mut crate::home::Settings, v: &Value) -> Result<(), String> {
    let int = |key: &str, lo: u64, hi: u64, what: &str| -> Result<Option<u64>, String> {
        match v.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(x) => x.as_u64().filter(|n| (lo..=hi).contains(n)).map(Some).ok_or_else(|| format!("{what}要是 {lo} 到 {hi} 的整數")),
        }
    };
    let cores = std::thread::available_parallelism().map(|n| n.get() as u64).unwrap_or(2);
    if let Some(n) = int("reserve_cores", 0, cores.saturating_sub(1), "保留的核心數")? {
        s.reserve_cores = Some(n as u32);
    }
    if let Some(n) = int("stall_timeout_min", 0, 24 * 60, "卡住判定（分鐘）")? {
        s.stall_timeout_min = Some(n);
    }
    if let Some(n) = int("upload_limit_mb", 1, 1024 * 1024, "單檔上傳上限（MB）")? {
        s.upload_limit_mb = Some(n);
    }
    match v.get("background_priority") {
        None | Some(Value::Null) => {}
        Some(Value::Bool(b)) => s.background_priority = Some(*b),
        Some(_) => return Err("背景優先序要是 true 或 false".into()),
    }
    Ok(())
}

// ── 安裝 ──────────────────────────────────────────────

fn start_install(app: &Arc<App>, ids: Vec<String>) -> Result<(), String> {
    let (loc, cat, err) = catalog(app, false);
    let (Some(loc), Some(cat)) = (loc, cat) else { return Err(err.unwrap_or_else(|| "沒有外掛庫".into())) };
    let mut order: Vec<CatalogPlugin> = cat.install_order(&ids).into_iter().cloned().collect();
    // 規劃中的外掛只有說明檔（很小）：一起裝，報告的解鎖清單才看得到
    order.extend(cat.plugins.iter().filter(|p| p.status == PluginStatus::Planned && !p.files.is_empty()).cloned());
    let mut st = lock(&app.install);
    let mut q = lock(&app.queue);
    for p in order {
        let busy = st.items.iter().any(|i| i.id == p.id && matches!(i.state, ItemState::Queued | ItemState::Downloading));
        if busy {
            continue;
        }
        let item = InstallItem {
            id: p.id.clone(),
            version: p.version.clone(),
            title_zh: p.title_zh.clone(),
            planned: p.status == PluginStatus::Planned,
            state: ItemState::Queued,
            done: 0,
            total: p.size(),
            message_zh: String::new(),
        };
        match st.items.iter().position(|i| i.id == p.id) {
            Some(i) => st.items[i] = item,
            None => st.items.push(item),
        }
        q.push(p);
    }
    if st.running {
        return Ok(());
    }
    st.running = true;
    drop(q);
    drop(st);
    let app2 = Arc::clone(app);
    std::thread::Builder::new()
        .name("bmcoach-install".into())
        .spawn(move || {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| install_worker(&app2, &loc)));
            let mut st = lock(&app2.install);
            if r.is_err() {
                for i in st.items.iter_mut().filter(|i| matches!(i.state, ItemState::Queued | ItemState::Downloading)) {
                    i.state = ItemState::Failed;
                    i.message_zh = "安裝程序內部錯誤".into();
                }
            }
            st.running = false;
            st.finished_unix = unix_now();
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn install_worker(app: &Arc<App>, loc: &str) {
    let plugins_dir = app.home.plugins();
    let throttle = app.home.settings().throttle_kbps.or_else(|| std::env::var("BMCOACH_THROTTLE_KBPS").ok().and_then(|v| v.parse().ok()));
    let mut failed: Vec<String> = Vec::new();
    loop {
        // 佇列空了才結束；檢查與結束在同一把鎖裡，不會漏掉剛加入的
        let next = {
            let mut st = lock(&app.install);
            let mut q = lock(&app.queue);
            if q.is_empty() {
                st.running = false;
                st.finished_unix = unix_now();
                return;
            }
            let p = q.remove(0);
            if let Some(i) = st.item_mut(&p.id) {
                i.state = ItemState::Downloading;
            }
            p
        };
        if let Some(d) = next.depends.iter().find(|d| failed.contains(d)) {
            let mut st = lock(&app.install);
            if let Some(i) = st.item_mut(&next.id) {
                i.state = ItemState::Failed;
                i.message_zh = format!("相依的「{d}」沒有裝好");
            }
            failed.push(next.id.clone());
            continue;
        }
        let id = next.id.clone();
        let r = install::install_one(&next, loc, &plugins_dir, throttle, &mut |done, total| {
            let mut st = lock(&app.install);
            if let Some(i) = st.item_mut(&id) {
                i.done = done;
                i.total = total;
            }
        });
        let mut st = lock(&app.install);
        if let Some(i) = st.item_mut(&next.id) {
            match r {
                Ok(true) => i.state = ItemState::Installed,
                Ok(false) => i.state = ItemState::AlreadyInstalled,
                Err(e) => {
                    i.state = ItemState::Failed;
                    i.message_zh = e;
                    failed.push(next.id.clone());
                }
            }
        }
    }
}

// ── 專案 ──────────────────────────────────────────────

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() < 120 && !id.starts_with('.') && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn project_dir(app: &App, id: &str) -> Result<PathBuf, (u16, String)> {
    if !valid_id(id) {
        return Err(bad("專案編號錯誤"));
    }
    let d = app.home.projects().join(id);
    if !d.is_dir() {
        return Err((404, "找不到這個專案".into()));
    }
    Ok(d)
}

fn slug(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let s: String = s.split('-').filter(|x| !x.is_empty()).collect::<Vec<_>>().join("-");
    let s: String = s.chars().take(32).collect();
    if s.is_empty() {
        "project".into()
    } else {
        s
    }
}

/// 「哪個是你」的編號：沒給或 null＝不指定；給了就要是 0 以上的整數
/// （以前 "abc"、1.5、-1 都會被當成「不指定」，默默清掉原本的設定）。
fn me_of(v: &Value) -> Result<Option<u32>, (u16, String)> {
    match &v["me"] {
        Value::Null => Ok(None),
        x => x.as_u64().and_then(|n| u32::try_from(n).ok()).map(Some).ok_or_else(|| bad(format!("「哪個是你」的編號要是 0 以上的整數，收到 {x}"))),
    }
}

fn new_project_dir(app: &App, name: &str) -> Result<String, String> {
    let base = format!("{}-{}", stamp(unix_now()), slug(name));
    for i in 0..100 {
        let id = if i == 0 { base.clone() } else { format!("{base}-{}", i + 1) };
        let d = app.home.projects().join(&id);
        if std::fs::create_dir(&d).is_ok() {
            return Ok(id);
        }
    }
    Err("無法建立專案資料夾".into())
}

/// 沒填或 null＝還不知道；填了就一定要認得，不默默忽略。
fn discipline_of(v: &Value) -> Result<Option<Discipline>, (u16, String)> {
    match &v["discipline"] {
        Value::Null => Ok(None),
        x => x.as_str().and_then(Discipline::parse).map(Some).ok_or(bad("項目要是 ms、ws、md、wd 或 xd")),
    }
}

fn create_project(app: &App, v: &Value) -> ApiResult {
    let srcs = v["sources"].as_array().ok_or(bad("需要來源"))?;
    // 先認出每個來源是什麼，再決定擊球聲用哪個：有另外給聲音檔（例如 WAV）就用它，
    // 不管它排在影片前面還是後面；都沒有才用第一支影片的聲音
    let mut sources = Vec::new();
    for s in srcs {
        let path = s["path"].as_str().ok_or(bad("來源缺路徑"))?.to_string();
        let info = inspect::inspect(&path);
        let kind = info.kind.ok_or(bad(format!("認不出「{}」是什麼檔案", info.name)))?;
        sources.push(SourceRef { kind: kind.into(), path, note_zh: None });
    }
    if !sources.iter().any(|s| s.kind == kinds::AUDIO_SOURCE) {
        if let Some(v) = sources.iter().find(|s| s.kind == kinds::VIDEO).map(|s| s.path.clone()) {
            sources.push(SourceRef { kind: kinds::AUDIO_SOURCE.into(), path: v, note_zh: Some("取自影片的聲音".into()) });
        }
    }
    if sources.is_empty() {
        return Err(bad("至少要一個來源"));
    }
    // 建資料夾之前檢查完：沒傳完的上傳、內容跟種類對不上，都在這裡擋下
    let incomplete: Vec<Value> = read_json(&app.home.uploads().join("incomplete.json")).unwrap_or_default();
    for s in &sources {
        let canon = Path::new(&s.path).canonicalize().ok();
        if incomplete.iter().any(|x| x["path"].as_str().map(|p| Path::new(p).canonicalize().ok() == canon && canon.is_some()).unwrap_or(false)) {
            return Err(bad(format!("「{}」沒有上傳完整，請重新上傳", Path::new(&s.path).file_name().map(|n| n.to_string_lossy()).unwrap_or_default())));
        }
        if let Some(why) = upload_unfinished(Path::new(&s.path)) {
            return Err(bad(why));
        }
        projectops::validate_source(s).map_err(bad)?;
    }
    let name = v["name"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| {
        let first = Path::new(sources[0].path.as_str()).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        format!("分析 {first}")
    });
    let me = me_of(v)?;
    let discipline = discipline_of(v)?;
    let hand = if v["left_handed"].as_bool().unwrap_or(false) { Handedness::Left } else { Handedness::Right };
    // 檢查（含骨架配回原片）全部過了，才在專案區保留資料夾：失敗時不會留下空資料夾
    let prepared = projectops::prepare(sources).map_err(bad)?;
    let id = new_project_dir(app, &name).map_err(|e| (500, e))?;
    let dir = app.home.projects().join(&id);
    // 「哪個是你」清單（tracks.json）由 projectops 寫，命令列建的專案也有
    projectops::create_prepared(&dir, prepared, me, hand, Some(name)).map_err(bad)?;
    if discipline.is_some() {
        tactics::set_discipline(&dir, discipline).map_err(|e| (500, e))?;
    }
    let job = if v["run"].as_bool().unwrap_or(true) { Some(app.jobs.submit(&id, JobKind::Analyze, false).map_err(|e| (409, e))?) } else { None };
    Ok(Response::json(&json!({ "id": id, "job": job })))
}

/// 沒傳完的上傳記在 uploads/incomplete.json（檔案保留，不刪；介面可以提醒）。
fn log_incomplete(app: &App, path: &Path, expected: u64, received: u64, why: &str) {
    let entry = json!({ "path": path.to_string_lossy(), "expected": expected, "received": received, "unix": unix_now(), "error_zh": why });
    append_json_list(&app.home.uploads().join("incomplete.json"), entry);
}

/// 讀 → 加一筆 → 寫回；同時有好幾個上傳失敗時要排隊，不然後寫的會蓋掉前面的紀錄。
fn append_json_list(log: &Path, entry: Value) {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut list: Vec<Value> = read_json(log).unwrap_or_default();
    list.push(entry);
    let _ = write_json_safe(log, &list);
}

/// 上傳檔的存檔名：去掉路徑與控制字元，並截短（前面還要加時間戳，整個檔名不能超過檔案系統上限 255 位元組）。
fn upload_file_name(raw: &str) -> String {
    let base = Path::new(raw).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "upload.bin".into());
    let safe: String = base.chars().map(|c| if c == '/' || c == '\\' || c == ':' || c.is_control() { '_' } else { c }).collect();
    const MAX: usize = 180;
    if safe.len() <= MAX {
        return safe;
    }
    // 保留副檔名，從中間截（在字元邊界）
    let ext = Path::new(&safe).extension().map(|e| format!(".{}", e.to_string_lossy())).filter(|e| e.len() <= 16).unwrap_or_default();
    let mut stem = String::new();
    for ch in safe.chars() {
        if stem.len() + ch.len_utf8() + ext.len() > MAX {
            break;
        }
        stem.push(ch);
    }
    stem + &ext
}

fn upload(app: &App, req: &mut Request, stream: &mut TcpStream) -> ApiResult {
    if !req.has_length {
        return Err((411, "上傳需要 Content-Length（檔案大小）".into()));
    }
    if req.content_length == 0 {
        return Err(bad("上傳的檔案是空的"));
    }
    let limit = app.home.settings().upload_limit_mb.unwrap_or(20 * 1024) * 1024 * 1024;
    if req.content_length > limit {
        return Err((413, format!("檔案太大（{:.1} GB，上限 {:.1} GB；可在設定調整）", req.content_length as f64 / 1e9, limit as f64 / 1e9)));
    }
    let dir = app.home.uploads();
    std::fs::create_dir_all(&dir).map_err(|e| (500, e.to_string()))?;
    if let Some(free) = http::free_bytes(&dir) {
        let margin = 512 * 1024 * 1024;
        if req.content_length + margin > free {
            return Err((507, format!("磁碟空間不夠（需要 {:.1} GB，剩 {:.1} GB）", (req.content_length + margin) as f64 / 1e9, free as f64 / 1e9)));
        }
    }
    let raw = req.query.get("name").cloned().unwrap_or_else(|| "upload.bin".into());
    let safe = upload_file_name(&raw);
    let (path, file) = (0..100)
        .find_map(|i| {
            let name = if i == 0 { format!("{}-{safe}", stamp(unix_now())) } else { format!("{}-{i}-{safe}", stamp(unix_now())) };
            let p = dir.join(name);
            std::fs::OpenOptions::new().write(true).create_new(true).open(&p).ok().map(|f| (p, f))
        })
        .ok_or((500, "無法建立上傳檔案".to_string()))?;
    let mut w = std::io::BufWriter::new(file);
    let expected = req.content_length;
    // 先記下「上傳中、預期多大」再開始收：傳到一半當機或斷電時來不及記錄失敗，建專案時靠這份紀錄擋下半截檔
    let meta = upload_meta_path(&path);
    let _ = bm_core::plugin::write_json(&meta, &json!({ "expected": expected, "done": false, "started_unix": unix_now() }));
    let n = match http::stream_body(stream, req, &mut w) {
        Ok(n) => n,
        Err((got, e)) => {
            drop(w);
            log_incomplete(app, &path, expected, got, &e);
            return Err((400, format!("{e}；未完成的檔案留在 {}（已記錄，不會拿去分析）", path.display())));
        }
    };
    if let Err(e) = w.flush() {
        log_incomplete(app, &path, expected, n, &e.to_string());
        return Err((500, format!("寫入上傳檔失敗：{e}")));
    }
    drop(w);
    let _ = bm_core::plugin::write_json(&meta, &json!({ "expected": expected, "received": n, "done": true, "finished_unix": unix_now() }));
    let info = inspect::inspect(&path.to_string_lossy());
    Ok(Response::json(&json!({ "path": path.to_string_lossy(), "size": n, "info": info })))
}

/// 分析正在跑而拒絕的錯誤回 409（介面會顯示訊息，不會當成伺服器壞掉）；其他照原本的代碼
fn busy_or(code: u16) -> impl Fn(String) -> (u16, String) {
    move |e| (if e.starts_with(projectops::BUSY_ZH) { 409 } else { code }, e)
}

/// 上傳檔旁邊的紀錄：`match.mp4` → `match.mp4.upload.json`
fn upload_meta_path(p: &Path) -> PathBuf {
    let mut name = p.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".upload.json");
    p.with_file_name(name)
}

/// 透過介面上傳的檔案：紀錄沒寫「完成」、或檔案大小跟預期不同，就是沒傳完（傳到一半當機、斷電、檔案被截斷）
fn upload_unfinished(p: &Path) -> Option<String> {
    let meta = upload_meta_path(p);
    if !meta.is_file() {
        return None;
    }
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let Ok(m) = read_json::<Value>(&meta) else { return Some(format!("「{name}」的上傳紀錄讀不懂，可能沒傳完；請重新上傳")) };
    let size = std::fs::metadata(p).map(|x| x.len()).unwrap_or(0);
    let expected = m["expected"].as_u64().unwrap_or(0);
    if m["done"] != true || size != expected {
        return Some(format!("「{name}」沒有上傳完整（應有 {expected} 位元組，實際 {size}；可能傳到一半當機或斷電），請重新上傳"));
    }
    None
}

fn top_finding(log: &FindingLog) -> Value {
    log.ranked().first().map(|f| json!({ "title_zh": f.title_zh, "tier": f.tier(), "kind": f.kind })).unwrap_or(Value::Null)
}

fn project_list(app: &App) -> Vec<Value> {
    let Ok(rd) = std::fs::read_dir(app.home.projects()) else { return Vec::new() };
    let mut v: Vec<(u64, Value)> = rd
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            let id = e.file_name().to_string_lossy().into_owned();
            let job = app.jobs.status_of(&id);
            let pf: Option<ProjectFile> = read_json(&dir.join(PROJECT_FILE)).ok();
            if pf.is_none() && job.is_none() {
                return None;
            }
            let runs: Vec<RunSummary> = read_json(&dir.join(RUNS_FILE)).unwrap_or_default();
            let log = FindingLog::load(&dir.join(FINDINGS_FILE));
            let created = pf.as_ref().map(|p| p.created_unix).filter(|t| *t > 0).or(job.as_ref().map(|j| j.created_unix)).unwrap_or(0);
            let name = pf.as_ref().and_then(|p| p.name.clone()).unwrap_or_else(|| id.clone());
            let sources: Vec<Value> = pf
                .as_ref()
                .map(|p| {
                    p.sources
                        .iter()
                        .map(|s| json!({ "kind": s.kind, "name": Path::new(&s.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }))
                        .collect()
                })
                .unwrap_or_default();
            Some((
                created,
                json!({
                    "id": id, "name": name, "created_unix": created, "sources": sources,
                    "archived": pf.as_ref().is_some_and(|p| p.archived),
                    "me": pf.as_ref().and_then(|p| p.me),
                    "last_run": runs.last().map(|r| json!({ "run": r.run, "started_unix": r.started_unix, "total_ms": r.total_ms })),
                    "n_findings": log.ranked().len(),
                    "top": top_finding(&log),
                    "job": job,
                }),
            ))
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().map(|(_, x)| x).collect()
}

/// 發現的介面版：附上等級、可給／暫不給的建議、覆蓋率文字（跟文字報告同一套規則）。
fn finding_view(f: &Finding) -> Value {
    let (allowed, withheld) = f.advice_split();
    let advice = |a: &bm_core::finding::Advice, role: &str| json!({ "role": role, "text_zh": a.text_zh, "risk": a.risk, "risk_zh": a.risk.label_zh() });
    let role = |a: &bm_core::finding::Advice| if Some(a) == f.cue.as_ref() { "cue" } else { "practice" };
    json!({
        "id": f.id,
        "kind": f.kind,
        "kind_zh": f.kind.label_zh(),
        "title_zh": f.title_zh,
        "situation_zh": f.situation_zh,
        "tier": f.tier(),
        "tier_zh": f.tier().map(|t| t.label_zh()),
        "tier_notes_zh": f.decision.as_ref().map(|d| d.notes_zh.clone()).unwrap_or_default(),
        "coverage": f.coverage,
        "coverage_zh": f.coverage.as_ref().map(|c| c.describe_zh(f.coverage_label_zh.as_deref().unwrap_or("出現"))),
        "metrics": f.metrics,
        "causes_zh": f.causes_zh,
        "advice": allowed.iter().map(|a| advice(a, role(a))).collect::<Vec<_>>(),
        "withheld": withheld.iter().map(|a| advice(a, role(a))).collect::<Vec<_>>(),
        "target_zh": f.target_zh,
        "clips": f.clips.iter().map(|c| json!({ "t_us": c.t_us, "clock": clock(c.t_us), "note_zh": c.note_zh })).collect::<Vec<_>>(),
        "stage": f.stage,
        "stage_zh": f.stage.label_zh(),
        "producer": f.producer,
        "is_risk": f.evidence.is_risk,
        "upstream_rank": f.upstream_rank,
    })
}

fn project_detail(app: &App, id: &str) -> ApiResult {
    let dir = project_dir(app, id)?;
    // 先看工作狀態、再讀檔：工作要等分析把檔案全部寫完才會變成「完成／取消」，
    // 反過來讀的話，可能拿到寫完之前的檔案卻配上「已結束」的狀態
    let job = app.jobs.status_of(id);
    let pf: Option<ProjectFile> = read_json(&dir.join(PROJECT_FILE)).ok();
    let mut runs: Vec<RunSummary> = read_json(&dir.join(RUNS_FILE)).unwrap_or_default();
    runs.reverse();
    runs.truncate(20);
    let log = FindingLog::try_load(&dir.join(FINDINGS_FILE)).map_err(|e| (500, format!("讀不到發現紀錄：{e}")))?;
    let findings: Vec<Value> = log.ranked().into_iter().map(finding_view).collect();
    let last = runs.first().cloned().unwrap_or_default();
    let stale: Vec<Value> = log
        .stale()
        .into_iter()
        .map(|f| {
            let mut v = finding_view(f);
            v["stale_reason_zh"] = json!(bm_core::report::stale_reason_zh(f, log.verified_run(&f.id), &last));
            v["verified_run"] = json!(log.verified_run(&f.id));
            v
        })
        .collect();
    let revisions: Vec<Value> = log
        .revisions_this_run()
        .into_iter()
        .map(|(fid, r)| {
            let kind = match &r.kind {
                RevisionKind::New => "new",
                RevisionKind::TierChanged { .. } => "tier",
                RevisionKind::Updated => "updated",
                RevisionKind::Withdrawn => "withdrawn",
            };
            let title = log.current.get(fid).or_else(|| log.withdrawn.get(fid)).map(|f| f.title_zh.clone()).unwrap_or_default();
            json!({ "id": fid, "kind": kind, "note_zh": r.note_zh, "title_zh": title })
        })
        .collect();
    let signals: SignalIndex = read_json(&dir.join(SIGNALS_FILE)).unwrap_or_default();
    let has_anim = signals.get(kinds::COURT_ANIM).is_some_and(|e| resolve(&dir, &e.file).is_file());
    // 舊版跑過的影片專案沒有清單：現在補（之後每次分析完都會更新）
    if !dir.join(projectops::TRACKS_FILE).is_file() && job.as_ref().is_none_or(|j| !j.state.active()) {
        let _ = projectops::refresh_tracks(&dir, &signals);
    }
    let tracks: Value = read_json(&dir.join(projectops::TRACKS_FILE)).unwrap_or(Value::Array(vec![]));
    let sources: Vec<Value> = pf
        .as_ref()
        .map(|p| {
            p.sources
                .iter()
                .map(|s| {
                    let (_, label) = inspect::kind_of(Path::new(&s.path));
                    json!({ "kind": s.kind, "path": s.path, "label_zh": label, "note_zh": s.note_zh,
                            "name": Path::new(&s.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() })
                })
                .collect()
        })
        .unwrap_or_default();
    // 範本：目前選的、找影子（你最像哪個存下來的選手）
    let metrics: std::collections::BTreeMap<String, f64> = read_json(&dir.join(crate::run::RUN_METRICS_FILE)).unwrap_or_default();
    let tpl_id = pf.as_ref().and_then(|p| p.template.clone());
    let tpl = tpl_id.as_deref().and_then(|t| templates::get(&app.home, t));
    let tpl_view = json!({
        "id": tpl_id.clone().unwrap_or_else(|| "baseline".into()),
        "name_zh": tpl.as_ref().map(|t| t.name_zh.clone()).unwrap_or_else(|| templates::baseline().name_zh),
        "hand_note_zh": tpl.as_ref().zip(pf.as_ref()).and_then(|(t, p)| templates::hand_note(t, p.handedness)),
        "missing": tpl_id.is_some() && tpl.is_none(),
    });
    let shadows = templates::shadows(&app.home, &metrics);
    let manual_court: Option<bm_core::files::CourtCornersFile> =
        if pf.as_ref().is_some_and(|p| !p.manual_court_off) { read_json(&dir.join(projectops::MANUAL_COURT_FILE)).ok() } else { None };
    // 勾選清單：已安裝、可以執行的分析功能
    let modules: Vec<Value> = registry::discover()
        .analysis()
        .filter(|p| p.entry.is_some() && p.manifest.status != PluginStatus::Planned)
        .map(|p| {
            let m = &p.manifest;
            json!({ "id": m.id, "title_zh": m.title_zh, "description_zh": m.description_zh, "stage": m.stage, "downloads": m.downloads })
        })
        .collect();
    Ok(Response::json(&json!({
        "id": id,
        "dir": dir.to_string_lossy(),
        "modules": modules,
        "name": pf.as_ref().and_then(|p| p.name.clone()).unwrap_or_else(|| id.to_string()),
        "template": tpl_view,
        "disciplines": Discipline::ALL.map(|d| json!({ "id": d, "name_zh": d.name_zh() })),
        "shadows": shadows,
        "has_metrics": !metrics.is_empty(),
        "has_frame": frame_path(&dir).is_some(),
        "manual_court": manual_court.map(|c| c.corners_px),
        "project": pf,
        "sources": sources,
        "tracks": tracks,
        "runs": runs,
        "findings": findings,
        "stale": stale,
        "revisions": revisions,
        "withdrawn": log.withdrawn.values().map(|f| json!({ "id": f.id, "title_zh": f.title_zh })).collect::<Vec<_>>(),
        "carried": log.carried_this_run().into_iter().map(finding_view).collect::<Vec<_>>(),
        "job": job,
        "anim": has_anim,
        "signals": signals.entries.values().map(|e| json!({ "kind": e.kind, "producer": e.producer, "quality": e.quality, "coverage": e.coverage, "n": e.n })).collect::<Vec<_>>(),
    })))
}

/// 影片轉骨架時存下的第一支機位畫面（手動點球場角用）。
fn frame_path(dir: &Path) -> Option<PathBuf> {
    let signals: SignalIndex = read_json(&dir.join(SIGNALS_FILE)).ok()?;
    let e = signals.get(kinds::PERCEPTION_CONTRACT)?;
    if e.producer == "user" {
        return None;
    }
    let p = resolve(dir, &e.file).parent()?.join("cam1_frame.jpg");
    p.is_file().then_some(p)
}

fn anim(app: &App, id: &str) -> ApiResult {
    let dir = project_dir(app, id)?;
    let signals: SignalIndex = read_json(&dir.join(SIGNALS_FILE)).unwrap_or_default();
    let e = signals.get(kinds::COURT_ANIM).ok_or((404, "這個專案還沒有動畫資料（需要「球場骨架動畫」外掛）".to_string()))?;
    let data = std::fs::read(resolve(&dir, &e.file)).map_err(|e| (404, format!("讀不到動畫資料：{e}")))?;
    Ok(Response::bytes("application/json; charset=utf-8", data))
}

#[cfg(test)]
mod tests {

    /// 檔名接近 255 位元組時，加上時間戳就超過上限 → 以前 500「無法建立上傳檔案」。
    #[test]
    fn long_upload_names_are_shortened_on_char_boundary() {
        let raw = format!("{}.mp4", "羽".repeat(90)); // 270 位元組
        let n = upload_file_name(&raw);
        assert!(n.len() <= 180 && n.ends_with(".mp4"), "{} 位元組：{n}", n.len());
        let n = upload_file_name("a/b\\c:d.mp4");
        assert!(n.ends_with("d.mp4") && !n.contains(['/', '\\', ':']), "{n}");
    }

    /// 同時好幾個上傳失敗：每一筆都要留下紀錄（以前 12 個只剩 4 筆）。
    #[test]
    fn concurrent_incomplete_records_are_all_kept() {
        let d = std::env::temp_dir().join(format!("bm-incomplete-{}-{}", std::process::id(), bm_core::time::unix_now()));
        std::fs::create_dir_all(&d).unwrap();
        let log = d.join("incomplete.json");
        let hs: Vec<_> = (0..12)
            .map(|i| {
                let log = log.clone();
                std::thread::spawn(move || append_json_list(&log, serde_json::json!({ "i": i })))
            })
            .collect();
        for h in hs {
            h.join().unwrap();
        }
        let list: Vec<Value> = read_json(&log).unwrap();
        assert_eq!(list.len(), 12);
    }

    use super::*;

    #[test]
    fn stamps() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_795_478_400), "20261124-000000");
        assert_eq!(stamp(951_782_400 + 3_661), "20000229-010101");
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("分析 demo.perception"), "demo-perception");
        assert_eq!(slug("羽球"), "project");
        assert!(valid_id("20261123-081300-demo"));
        assert!(!valid_id("../etc"));
        assert!(!valid_id(".hidden"));
    }
}
