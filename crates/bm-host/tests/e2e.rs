//! 端到端測試：真的啟動主程式與外掛執行檔。
//!
//! 需要外掛執行檔已經建好（`cargo test --workspace` 會一起建）；只測主程式時找不到外掛就略過。

use bm_core::catalog::{platform, Catalog, CatalogFile, CatalogPlugin, SCHEMA};
use bm_core::plugin::{read_json, Manifest, PluginStatus};
use bm_core::sha256::sha256_hex;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn host() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bmcoach"))
}

fn bin_dir() -> PathBuf {
    host().parent().unwrap().to_path_buf()
}

/// `cargo test` 不會建其他套件的執行檔，外掛要先 `cargo build --workspace`。
/// 本機沒建就略過；CI（環境變數 CI）一律要建好，不能默默略過整批端到端測試。
fn plugins_built() -> bool {
    let ok = ["synth", "import", "court", "audio", "hits", "footwork", "contrast", "court-anim"]
        .iter()
        .all(|p| bin_dir().join(format!("bm-plug-{p}{}", std::env::consts::EXE_SUFFIX)).is_file());
    if !ok {
        assert!(std::env::var_os("CI").is_none(), "CI 上外掛執行檔不存在：先跑 cargo build --workspace 再測試");
        eprintln!("略過：外掛執行檔還沒建（先 cargo build --workspace）");
    }
    ok
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("bmcoach-e2e-{name}-{}-{}", std::process::id(), bm_core::time::unix_now()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn run(args: &[&str], home: &Path) -> (String, String, bool) {
    let out = Command::new(host()).args(args).env("BMCOACH_HOME", home).output().unwrap();
    (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned(), out.status.success())
}

#[test]
fn cli_demo_then_cached_rerun() {
    if !plugins_built() {
        return;
    }
    let root = tmp("cli");
    let home = root.join("home");
    let demo = root.join("demo");
    let (out, err, ok) = run(&["demo", demo.to_str().unwrap()], &home);
    assert!(ok, "demo 失敗：{err}");
    for want in ["墊步 6/12，另 4 球看不到", "對手出手時常沒有分腿墊步　　確認級", "第一步啟動偏晚　　確認級", "疑似級", "排除 3 個只有聲音的候選", "球場骨架動畫　完成"] {
        assert!(out.contains(want), "報告裡缺「{want}」：\n{out}");
    }
    let project = demo.join("project");
    // 第二次：輸入沒變，全部沿用
    let (out2, err2, ok2) = run(&["run", project.to_str().unwrap()], &home);
    assert!(ok2, "{err2}");
    assert!(err2.matches("（沿用）").count() >= 6, "應該沿用上次結果：\n{err2}");
    assert!(out2.contains("墊步 6/12，另 4 球看不到"));
    // --fresh：全部重算
    let (_, err3, ok3) = run(&["run", project.to_str().unwrap(), "--fresh"], &home);
    assert!(ok3);
    assert!(!err3.contains("（沿用）"), "--fresh 不應沿用：\n{err3}");
}

/// 建一個本機外掛庫（跟 bm-pack 的格式相同），用來測安裝。
fn make_repo(dir: &Path) -> PathBuf {
    let src_plugins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let mut plugins = Vec::new();
    // 一個假的「規劃中」外掛（只有說明檔）
    let fut = dir.join("_src_future");
    std::fs::create_dir_all(&fut).unwrap();
    std::fs::write(
        fut.join("plugin.json"),
        r#"{"protocol":1,"id":"future-x","version":"0.0.1","title_zh":"未來功能","kind":"analysis","status":"planned","stage":"deep","requires":[{"kind":"pose3d"}],"produces":[]}"#,
    )
    .unwrap();
    for id in ["import", "court", "audio", "hits", "footwork", "synth", "future-x"] {
        let mpath = if id == "future-x" { fut.join("plugin.json") } else { src_plugins.join(id).join("plugin.json") };
        let m: Manifest = read_json(&mpath).unwrap();
        let sub = format!("{}@{}", m.id, m.version);
        let pdir = dir.join(&sub);
        std::fs::create_dir_all(&pdir).unwrap();
        let man = std::fs::read(&mpath).unwrap();
        std::fs::write(pdir.join("plugin.json"), &man).unwrap();
        let mut files = vec![CatalogFile { path: "plugin.json".into(), url: format!("{sub}/plugin.json"), sha256: sha256_hex(&man), size: man.len() as u64, executable: false }];
        if m.status == PluginStatus::Ready {
            let exe = format!("{}{}", m.entry.clone().unwrap(), std::env::consts::EXE_SUFFIX);
            let data = std::fs::read(bin_dir().join(&exe)).unwrap();
            std::fs::write(pdir.join(&exe), &data).unwrap();
            files.push(CatalogFile { path: exe.clone(), url: format!("{sub}/{exe}"), sha256: sha256_hex(&data), size: data.len() as u64, executable: true });
        }
        plugins.push(CatalogPlugin {
            id: m.id.clone(),
            version: m.version.clone(),
            title_zh: m.title_zh.clone(),
            description_zh: String::new(),
            kind: m.kind,
            status: m.status,
            stage: m.stage,
            group: if ["import", "court", "audio", "hits"].contains(&id) { "core".into() } else { "x".into() },
            required: ["import", "court", "audio", "hits"].contains(&id),
            recommended: id == "footwork",
            depends: vec![],
            files,
        });
    }
    let cat = Catalog { schema: SCHEMA.into(), host_version: bm_core::VERSION.into(), platform: platform(), plugins };
    let p = dir.join("catalog.json");
    std::fs::write(&p, serde_json::to_vec_pretty(&cat).unwrap()).unwrap();
    p
}

#[test]
fn cli_install_from_local_repo() {
    if !plugins_built() {
        return;
    }
    let root = tmp("install");
    let home = root.join("home");
    let repo = make_repo(&root.join("repo"));
    let (out, err, ok) = run(&["install", "--repo", repo.to_str().unwrap()], &home);
    assert!(ok, "{out}\n{err}");
    // 版本照各外掛的說明檔（外掛改版時測試不用跟著改）
    let version = |id: &str| -> String {
        let m: Value = serde_json::from_slice(&std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins").join(id).join("plugin.json")).unwrap()).unwrap();
        m["version"].as_str().unwrap().to_string()
    };
    let mut ids: Vec<String> = ["import", "court", "audio", "hits", "footwork"].iter().map(|id| format!("{id}@{}", version(id))).collect();
    ids.push("future-x@0.0.1".into());
    for id in &ids {
        assert!(home.join("plugins").join(id).is_dir(), "{id} 沒裝：{out}");
    }
    assert!(!home.join("plugins").join("synth@0.1.0").exists(), "沒選的不該裝");
    let exe = home.join("plugins/footwork@0.1.0").join(format!("bm-plug-footwork{}", std::env::consts::EXE_SUFFIX));
    assert_eq!(sha256_hex(&std::fs::read(&exe).unwrap()), sha256_hex(&std::fs::read(bin_dir().join(exe.file_name().unwrap())).unwrap()));
    let (out2, _, ok2) = run(&["install", "--repo", repo.to_str().unwrap()], &home);
    assert!(ok2 && out2.matches("本來就裝好了").count() >= 5, "{out2}");
}

// ── 介面伺服器 ──────────────────────────────────

struct Server {
    child: Child,
    port: u16,
    token: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn http(port: u16, method: &str, path: &str, token: Option<&str>, body: Option<&str>) -> (u16, Vec<u8>) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let body = body.unwrap_or("");
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    if let Some(t) = token {
        req.push_str(&format!("X-BM-Token: {t}\r\n"));
    }
    req.push_str("Content-Type: application/json\r\n\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).unwrap();
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let code: u16 = head.split(' ').nth(1).unwrap().parse().unwrap();
    (code, buf[split + 4..].to_vec())
}

fn json(port: u16, method: &str, path: &str, token: &str, body: Option<&str>) -> Value {
    let (code, b) = http(port, method, path, Some(token), body);
    let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
    assert!(code == 200, "{method} {path} → {code}：{v}");
    v
}

fn start_server(home: &Path) -> Server {
    start_server_env(home, None)
}

/// 啟動介面伺服器；`plugin_path` 是額外的外掛資料夾（測試用的假外掛）。
fn start_server_env(home: &Path, plugin_path: Option<&Path>) -> Server {
    let mut cmd = Command::new(host());
    cmd.args(["ui", "--port", "0", "--no-open"]).env("BMCOACH_HOME", home).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(p) = plugin_path {
        cmd.env("BMCOACH_PLUGIN_PATH", p);
    }
    let mut child = cmd.spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let first = lines.next().unwrap().unwrap();
    let port: u16 = first.rsplit(':').next().unwrap().trim_end_matches('/').parse().unwrap_or_else(|_| panic!("看不懂：{first}"));
    std::thread::spawn(move || for _ in lines {});
    let (_, page) = http(port, "GET", "/", None, None);
    let page = String::from_utf8_lossy(&page).into_owned();
    let token = page.split("name=\"bm-token\" content=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    Server { child, port, token }
}

fn wait_job(srv: &Server, id: &str) -> Value {
    let t0 = Instant::now();
    loop {
        let d = json(srv.port, "GET", &format!("/api/projects/{id}"), &srv.token, None);
        let st = d["job"]["state"].as_str().unwrap_or("").to_string();
        if ["done", "failed", "cancelled", "interrupted"].contains(&st.as_str()) {
            return d;
        }
        assert!(t0.elapsed() < Duration::from_secs(120), "分析逾時：{d}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn ui_server_demo_identity_and_security() {
    if !plugins_built() {
        return;
    }
    let root = tmp("ui");
    let srv = start_server(&root.join("home"));
    let p = srv.port;
    // 安全：沒有通行碼、錯的 Host 都要擋
    assert_eq!(http(p, "GET", "/api/state", None, None).0, 403);
    assert_eq!(http(p, "GET", "/api/state", Some("wrong"), None).0, 403);
    let mut s = TcpStream::connect(("127.0.0.1", p)).unwrap();
    s.write_all(format!("GET / HTTP/1.1\r\nHost: evil.example:{p}\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
    let mut b = String::new();
    s.read_to_string(&mut b).unwrap();
    assert!(b.starts_with("HTTP/1.1 403"), "{b}");
    assert_eq!(http(p, "GET", "/api/projects/.hidden", Some(&srv.token), None).0, 400);
    assert_eq!(http(p, "GET", "/api/projects/%2E%2E%2Fsecret", Some(&srv.token), None).0, 404);

    let st = json(p, "GET", "/api/state", &srv.token, None);
    assert_eq!(st["app"], "bmcoach");
    assert!(st["plugins"].as_array().unwrap().iter().any(|x| x["id"] == "footwork" && x["ready"] == true));

    // 示範：一鍵建立並分析
    let r = json(p, "POST", "/api/demo", &srv.token, Some("{}"));
    let id = r["id"].as_str().unwrap().to_string();
    // 同一專案不能同時跑兩次（示範資料產生＋分析至少要幾百毫秒，這時一定還在跑）
    assert_eq!(http(p, "POST", &format!("/api/projects/{id}/run"), Some(&srv.token), Some("{}")).0, 409);
    let d = wait_job(&srv, &id);
    assert_eq!(d["job"]["state"], "done", "{}", d["job"]);
    let f = d["findings"].as_array().unwrap();
    assert_eq!(f.len(), 3, "{f:?}");
    assert_eq!(f[0]["title_zh"], "對手出手時常沒有分腿墊步");
    assert_eq!(f[0]["tier"], "confirmed");
    assert_eq!(f[0]["coverage_zh"], "墊步 6/12，另 4 球看不到");
    assert!(d["anim"].as_bool().unwrap());
    let anim = json(p, "GET", &format!("/api/projects/{id}/anim"), &srv.token, None);
    assert_eq!(anim["reps"].as_array().unwrap().len(), 16);
    assert_eq!(anim["me"], 1);

    // 重新分析：輸入沒變，全部沿用
    json(p, "POST", &format!("/api/projects/{id}/run"), &srv.token, Some("{}"));
    let dr = wait_job(&srv, &id);
    assert!(dr["job"]["steps"].as_array().unwrap().iter().all(|s| s["reused"] == true), "{}", dr["job"]);

    // 改「我是哪一個」→ 重新分析；前段（匯入）沿用上次結果
    json(p, "POST", &format!("/api/projects/{id}/identity"), &srv.token, Some(r#"{"me":2,"left_handed":false}"#));
    let d2 = wait_job(&srv, &id);
    assert_eq!(d2["job"]["state"], "done");
    let steps = d2["job"]["steps"].as_array().unwrap();
    let import = steps.iter().find(|s| s["id"] == "import").unwrap();
    assert_eq!(import["reused"], true, "匯入應沿用：{import}");
    let hits = steps.iter().find(|s| s["id"] == "hits").unwrap();
    assert_eq!(hits["reused"], false, "身分變了，擊球事件要重算：{hits}");
    assert_eq!(d2["project"]["me"], 2);
    assert!(d2["runs"][0]["run"].as_u64().unwrap() >= 3);

    // 檔案瀏覽與判斷
    let demo_dir = root.join("home/projects").join(&id).join("demo-data");
    let listing = json(p, "GET", &format!("/api/fs?path={}", demo_dir.to_string_lossy().replace('/', "%2F")), &srv.token, None);
    let ents = listing["entries"].as_array().unwrap();
    assert!(ents.iter().any(|e| e["kind"] == "perception_contract"));
    let jsonl = demo_dir.join("demo.perception.jsonl");
    let body = serde_json::json!({ "paths": [jsonl.to_string_lossy()] }).to_string();
    let ins = json(p, "POST", "/api/inspect", &srv.token, Some(&body));
    let tracks = ins[0]["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 2);
    assert_eq!(tracks[0]["side"], "near");
    assert_eq!(tracks[0]["id"], 1);
}

/// 外掛崩潰或卡住都不能拖垮主程式：崩潰的標成失敗、卡住的可以取消（行程會被結束），
/// 期間介面照常回應。
#[cfg(unix)]
#[test]
fn ui_survives_crashing_and_stuck_plugins() {
    use std::os::unix::fs::PermissionsExt;
    if !plugins_built() {
        return; // 最後要再跑一次示範分析
    }
    let root = tmp("robust");
    allow_outside_writes(&root); // 這個測試的外掛要在工作資料夾外留記號（行程編號等）；寫入限制另有測試
    let pdir = root.join("extra-plugins");
    let mk = |id: &str, script: &str| {
        let d = pdir.join(id);
        std::fs::create_dir_all(&d).unwrap();
        let manifest = serde_json::json!({
            "protocol": 1, "id": id, "version": "0.1.0", "title_zh": format!("測試外掛 {id}"),
            "kind": "analysis", "status": "ready", "stage": "scan", "entry": "run.sh",
            "requires": [{ "kind": "video" }], "produces": []
        });
        std::fs::write(d.join("plugin.json"), manifest.to_string()).unwrap();
        std::fs::write(d.join("run.sh"), script).unwrap();
        std::fs::set_permissions(d.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    mk("crash", "#!/bin/sh\necho boom >&2\nexit 3\n");
    let pidfile = root.join("stuck.pid");
    mk("stuck", &format!("#!/bin/sh\necho $$ > '{}'\nOUT=$(dirname \"$3\")\nwhile true; do echo '{{\"frac\":0.5,\"message_zh\":\"卡住中\"}}' > \"$OUT/progress.json\"; sleep 0.2; done\n", pidfile.display()));
    let video = root.join("match.mp4");
    std::fs::write(&video, b"not really a video").unwrap();

    let home = root.join("home");
    let mut child = Command::new(host())
        .args(["ui", "--port", "0", "--no-open"])
        .env("BMCOACH_HOME", &home)
        .env("BMCOACH_PLUGIN_PATH", &pdir)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let first = lines.next().unwrap().unwrap();
    let port: u16 = first.rsplit(':').next().unwrap().trim_end_matches('/').parse().unwrap();
    std::thread::spawn(move || for _ in lines {});
    let (_, page) = http(port, "GET", "/", None, None);
    let page = String::from_utf8_lossy(&page).into_owned();
    let token = page.split("name=\"bm-token\" content=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    let srv = Server { child, port, token };

    let body = serde_json::json!({ "sources": [{ "path": video.to_string_lossy() }], "name": "壞外掛測試", "run": true }).to_string();
    let r = json(port, "POST", "/api/projects", &srv.token, Some(&body));
    let id = r["id"].as_str().unwrap().to_string();
    let job_id = r["job"]["id"].as_u64().unwrap();

    // 等卡住的外掛開始跑
    let t0 = Instant::now();
    loop {
        let d = json(port, "GET", &format!("/api/projects/{id}"), &srv.token, None);
        let steps = d["job"]["steps"].as_array().cloned().unwrap_or_default();
        if steps.iter().any(|s| s["id"] == "stuck" && s["state"] == "running" && s["frac"] == 0.5) {
            let crash = steps.iter().find(|s| s["id"] == "crash").expect("crash 應該先跑");
            assert_eq!(crash["state"], "failed");
            assert!(crash["detail_zh"].as_str().unwrap().contains("boom"), "{crash}");
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(30), "卡住的外掛沒有開始：{d}");
        std::thread::sleep(Duration::from_millis(100));
    }
    // 跑的時候介面照常回應
    let t1 = Instant::now();
    json(port, "GET", "/api/state", &srv.token, None);
    assert!(t1.elapsed() < Duration::from_secs(2), "介面被卡住了");

    json(port, "POST", &format!("/api/jobs/{job_id}/cancel"), &srv.token, Some("{}"));
    let d = wait_job(&srv, &id);
    assert_eq!(d["job"]["state"], "cancelled", "{}", d["job"]);
    let pid = std::fs::read_to_string(&pidfile).unwrap().trim().to_string();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!pid_alive(&pid), "卡住的外掛行程應該被結束");
    // 之後還能正常分析別的專案
    let r2 = json(port, "POST", "/api/demo", &srv.token, Some("{}"));
    let d2 = wait_job(&srv, r2["id"].as_str().unwrap());
    assert_eq!(d2["job"]["state"], "done", "{}", d2["job"]);
}

/// 舊結果過期：外掛這次沒跑（條件不足），舊發現不能留在主清單，要列在「過期」並說明原因。
#[test]
fn findings_go_stale_when_producer_is_blocked() {
    if !plugins_built() {
        return;
    }
    let root = tmp("stale");
    let home = root.join("home");
    let demo = root.join("demo");
    let (_, err, ok) = run(&["demo", demo.to_str().unwrap()], &home);
    assert!(ok, "demo 失敗：{err}");
    let project = demo.join("project");
    let (j, _, ok) = run(&["report", project.to_str().unwrap(), "--json"], &home);
    assert!(ok);
    let v: Value = serde_json::from_str(&j).unwrap();
    let before = v["findings"].as_array().unwrap().len();
    assert!(before >= 2, "示範應該有發現：{v}");
    // 取消「哪個是你」→ 擊球歸屬、步法都跑不了
    let pf_path = project.join("project.json");
    let mut pf: Value = serde_json::from_str(&std::fs::read_to_string(&pf_path).unwrap()).unwrap();
    pf["me"] = Value::Null;
    std::fs::write(&pf_path, serde_json::to_string_pretty(&pf).unwrap()).unwrap();
    let (out, err, ok) = run(&["run", project.to_str().unwrap()], &home);
    assert!(ok, "{err}");
    assert!(out.contains("過期：以前的結果，這次沒有重新確認"), "報告要列出過期的發現：\n{out}");
    let (j, _, _) = run(&["report", project.to_str().unwrap(), "--json"], &home);
    let v: Value = serde_json::from_str(&j).unwrap();
    let stale = v["stale"].as_array().unwrap();
    assert!(!stale.is_empty(), "{v}");
    // 範本比對有跑，但少了步法的數字：上次「差最多的是墊步」不能被當成推翻（撤回），只能是沒重新確認
    let log: Value = serde_json::from_str(&std::fs::read_to_string(project.join("findings.json")).unwrap()).unwrap();
    assert!(log["withdrawn"].get("template:baseline").is_none(), "缺資料不能當成推翻：{}", log["withdrawn"]);
    assert!(log["current"].get("template:baseline").is_some());
    assert_ne!(log["verified"]["template:baseline"], log["run"], "這次沒有重新確認");
    let ids: Vec<&str> = v["findings"].as_array().unwrap().iter().filter_map(|f| f["id"].as_str()).collect();
    for s in stale {
        let id = s["finding"]["id"].as_str().unwrap();
        assert!(!ids.contains(&id), "過期的 {id} 不能還在主清單");
        let why = s["reason_zh"].as_str().unwrap();
        assert!(why.contains("條件不足") || why.contains("略過") || why.contains("失敗"), "原因要說清楚：{why}");
        assert!(why.contains("第 1 次分析的結果"), "{why}");
    }
}

/// 快取指紋：Good-Badminton 輸出資料夾裡的 detections.jsonl 改了，要重新匯入（以前只看資料夾本身）。
#[test]
fn folder_input_change_invalidates_cache() {
    if !plugins_built() {
        return;
    }
    let root = tmp("gbcache");
    let home = root.join("home");
    let gb = root.join("gb-out");
    std::fs::create_dir_all(&gb).unwrap();
    std::fs::write(
        gb.join("metadata.json"),
        r#"{"video":{"fps":30,"width":1280,"height":720},"court":{"corners":[[380,300],[900,300],[1080,650],[200,650]]}}"#,
    )
    .unwrap();
    let det = |dx: f64| -> String {
        (1..=90)
            .map(|f| {
                format!(
                    "{{\"frame\":{f},\"players\":{{\"lower\":{{\"hands\":{{\"left\":[{},{}],\"right\":[620,520]}}}},\"upper\":{{\"hands\":{{\"left\":[640,260],\"right\":[660,262]}}}}}},\"shuttlecock\":{{\"image\":[700,{}]}}}}\n",
                    600.0 + dx,
                    500 + f % 7,
                    300 + f
                )
            })
            .collect()
    };
    std::fs::write(gb.join("detections.jsonl"), det(0.0)).unwrap();
    let project = root.join("proj");
    let (_, err, ok) = run(&["new", project.to_str().unwrap(), gb.to_str().unwrap()], &home);
    assert!(ok, "{err}");
    let (_, err, ok) = run(&["run", project.to_str().unwrap()], &home);
    assert!(ok, "{err}");
    let (_, err, _) = run(&["run", project.to_str().unwrap()], &home);
    assert!(err.contains("匯入感知資料（import）… 完成") && err.contains("（沿用）"), "沒變應該沿用：\n{err}");
    let import_line = |e: &str| e.lines().find(|l| l.contains("（import）")).unwrap_or("").to_string();
    assert!(import_line(&err).contains("沿用"), "{err}");
    // 改資料夾裡的檔案（資料夾本身的修改時間不一定變）
    std::fs::write(gb.join("detections.jsonl"), det(3.0)).unwrap();
    let (_, err, ok) = run(&["run", project.to_str().unwrap()], &home);
    assert!(ok, "{err}");
    assert!(!import_line(&err).contains("沿用"), "資料夾裡的檔案改了，不能沿用：\n{err}");
    // 上次的輸出被動過，也不能沿用
    let (_, err, _) = run(&["run", project.to_str().unwrap()], &home);
    assert!(import_line(&err).contains("沿用"), "{err}");
    let job_dir = std::fs::read_dir(project.join("jobs")).unwrap().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().contains("-import")).max().unwrap();
    let pose = std::fs::read_dir(&job_dir).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "bmps")).unwrap();
    let mut data = std::fs::read(&pose).unwrap();
    let k = data.len() / 2;
    data[k] ^= 0x5a;
    std::fs::write(&pose, data).unwrap();
    let (_, err, _) = run(&["run", project.to_str().unwrap()], &home);
    assert!(!import_line(&err).contains("沿用"), "輸出被改過要重算：\n{err}");
}

/// 上傳：沒有 Content-Length、分段傳輸、太大都要擋；沒傳完的檔案不能拿來建專案，建失敗也不留資料夾。
#[test]
fn upload_limits_and_project_creation_safety() {
    if !plugins_built() {
        return;
    }
    let root = tmp("upl");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("settings.json"), r#"{"upload_limit_mb": 1}"#).unwrap();
    let srv = start_server(&home);
    let p = srv.port;
    let raw = |req: String| -> String {
        let mut s = TcpStream::connect(("127.0.0.1", p)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut b = Vec::new();
        let _ = s.read_to_end(&mut b);
        String::from_utf8_lossy(&b).into_owned()
    };
    let t = &srv.token;
    let r = raw(format!("POST /api/upload?name=a.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nX-BM-Token: {t}\r\nConnection: close\r\n\r\n"));
    assert!(r.starts_with("HTTP/1.1 411"), "沒有 Content-Length 要 411：{r}");
    let r = raw(format!("POST /api/upload?name=a.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nX-BM-Token: {t}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n"));
    assert!(r.starts_with("HTTP/1.1 501"), "分段傳輸要拒絕：{r}");
    let r = raw(format!("POST /api/upload?name=a.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nX-BM-Token: {t}\r\nContent-Length: abc\r\nConnection: close\r\n\r\n"));
    assert!(r.starts_with("HTTP/1.1 400"), "{r}");
    let r = raw(format!("POST /api/upload?name=big.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nX-BM-Token: {t}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", 5 * 1024 * 1024));
    assert!(r.starts_with("HTTP/1.1 413"), "超過上限要 413：{r}");
    // 傳一半就斷線
    {
        let mut s = TcpStream::connect(("127.0.0.1", p)).unwrap();
        s.write_all(format!("POST /api/upload?name=half.jsonl HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nX-BM-Token: {t}\r\nContent-Length: 100000\r\nConnection: close\r\n\r\n").as_bytes()).unwrap();
        s.write_all(&vec![b'x'; 1000]).unwrap();
        s.shutdown(std::net::Shutdown::Write).unwrap();
        let mut b = Vec::new();
        let _ = s.read_to_end(&mut b);
    }
    let t0 = Instant::now();
    let inc = home.join("uploads").join("incomplete.json");
    while !inc.is_file() && t0.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let list: Value = serde_json::from_str(&std::fs::read_to_string(&inc).expect("沒傳完要記錄")).unwrap();
    let half = list[0]["path"].as_str().unwrap().to_string();
    assert_eq!(list[0]["received"], 1000);
    let before = std::fs::read_dir(home.join("projects")).map(|r| r.count()).unwrap_or(0);
    let body = serde_json::json!({ "sources": [{ "path": half }], "run": false }).to_string();
    let (code, b) = http(p, "POST", "/api/projects", Some(t), Some(&body));
    assert_eq!(code, 400, "{}", String::from_utf8_lossy(&b));
    // 不是骨架資料的 .jsonl
    let junk = root.join("junk.jsonl");
    std::fs::write(&junk, "{\"hello\":1}\n").unwrap();
    let body = serde_json::json!({ "sources": [{ "path": junk.to_string_lossy() }], "run": false }).to_string();
    assert_eq!(http(p, "POST", "/api/projects", Some(t), Some(&body)).0, 400);
    let after = std::fs::read_dir(home.join("projects")).map(|r| r.count()).unwrap_or(0);
    assert_eq!(before, after, "建失敗不能留下專案資料夾");
}

/// 從介面建專案時，骨架配不回原片（2 支影片、1 份骨架）要在保留專案資料夾之前就擋下：
/// 回 400、專案區不能多出空資料夾（我們不刪東西，留下來就一直在）。
/// 「哪個是你」的編號亂填（文字、小數、負數）要回 400，不能被當成「不指定」默默清掉原本的設定。
#[test]
fn ui_refusals_leave_nothing_behind() {
    if !plugins_built() {
        return;
    }
    let root = tmp("refuse");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let srv = start_server(&home);
    let (p, t) = (srv.port, srv.token.as_str());
    let videos = root.join("videos");
    std::fs::create_dir_all(&videos).unwrap();
    let (va, vb) = (videos.join("a.mp4"), videos.join("b.mp4"));
    std::fs::write(&va, vec![1u8; 3000]).unwrap();
    std::fs::write(&vb, vec![2u8; 3000]).unwrap();
    let id = bm_core::contract::video_id(&va).unwrap();
    let header = format!(
        r#"{{"type":"header","schema":"bmcoach.perception/0.1","camera_id":0,"video":{{"path":"a.mp4","width":1280,"height":720,"fps":30,"name":"a.mp4","size_bytes":3000,"id":"{id}"}},"skeleton":"blazepose33","audio":"a.mp4","has_end_record":true}}"#
    );
    let sk = root.join("colab").join("a.perception.jsonl");
    std::fs::create_dir_all(sk.parent().unwrap()).unwrap();
    std::fs::write(&sk, format!("{header}\n{}\n{}\n", r#"{"type":"frame","t_us":0,"persons":[{"track":5,"bbox":[600,400,80,200]}]}"#, r#"{"type":"end","frames":1}"#)).unwrap();
    let count = || std::fs::read_dir(home.join("projects")).map(|r| r.count()).unwrap_or(0);
    let before = count();
    let src = |x: &Path| serde_json::json!({ "path": x.to_string_lossy() });
    let body = serde_json::json!({ "sources": [src(&va), src(&vb), src(&sk)], "run": false }).to_string();
    let (code, b) = http(p, "POST", "/api/projects", Some(t), Some(&body));
    assert_eq!(code, 400, "{}", String::from_utf8_lossy(&b));
    assert!(String::from_utf8_lossy(&b).contains("骨架"), "{}", String::from_utf8_lossy(&b));
    assert_eq!(count(), before, "配不起來被擋下，不能留下空的專案資料夾");
    // 同一批檔案配得起來（只丟有骨架的那支影片）就建得成，表示上面是被配對擋下的
    let body = serde_json::json!({ "sources": [src(&va), src(&sk)], "run": false }).to_string();
    let r = json(p, "POST", "/api/projects", t, Some(&body));
    let pid = r["id"].as_str().expect("配得起來要建得成").to_string();
    assert_eq!(count(), before + 1);
    for bad_me in [r#""abc""#, "1.5", "-1"] {
        let body = format!(r#"{{"me":{bad_me},"left_handed":false}}"#);
        let (code, b) = http(p, "POST", &format!("/api/projects/{pid}/identity"), Some(t), Some(&body));
        assert_eq!(code, 400, "{bad_me}：{}", String::from_utf8_lossy(&b));
    }
    let bad_new = serde_json::json!({ "sources": [src(&va), src(&sk)], "run": false, "me": "1號" }).to_string();
    assert_eq!(http(p, "POST", "/api/projects", Some(t), Some(&bad_new)).0, 400);
    assert_eq!(count(), before + 1, "編號不對被擋下，也不能留下資料夾");
}

/// 介面上的改名、封存、執行設定：只改設定檔，範圍不對的值整個不存。
#[test]
fn ui_rename_archive_and_settings() {
    if !plugins_built() {
        return;
    }
    let root = tmp("manage");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let srv = start_server(&home);
    let (p, t) = (srv.port, srv.token.as_str());
    let wav = root.join("tone.wav");
    let mut b = Vec::new();
    for x in [b"RIFF".to_vec(), 40u32.to_le_bytes().to_vec(), b"WAVEfmt ".to_vec(), 16u32.to_le_bytes().to_vec(), 1u16.to_le_bytes().to_vec(), 1u16.to_le_bytes().to_vec(), 8000u32.to_le_bytes().to_vec(), 16000u32.to_le_bytes().to_vec(), 2u16.to_le_bytes().to_vec(), 16u16.to_le_bytes().to_vec(), b"data".to_vec(), 4u32.to_le_bytes().to_vec(), vec![0, 0, 0, 0]] {
        b.extend(x);
    }
    std::fs::write(&wav, b).unwrap();
    let body = serde_json::json!({ "sources": [{ "path": wav.to_string_lossy() }], "run": false, "name": "舊名" }).to_string();
    let pid = json(p, "POST", "/api/projects", t, Some(&body))["id"].as_str().unwrap().to_string();
    let listed = |pid: &str| -> Value {
        let st = json(p, "GET", "/api/state", t, None);
        st["projects"].as_array().unwrap().iter().find(|x| x["id"] == pid).cloned().unwrap()
    };
    json(p, "POST", &format!("/api/projects/{pid}/name"), t, Some(r#"{"name":"  週六雙打  "}"#));
    assert_eq!(listed(&pid)["name"], "週六雙打");
    assert_eq!(http(p, "POST", &format!("/api/projects/{pid}/name"), Some(t), Some(r#"{"name":"   "}"#)).0, 400);
    assert_eq!(listed(&pid)["archived"], false);
    json(p, "POST", &format!("/api/projects/{pid}/archive"), t, Some(r#"{"archived":true}"#));
    assert_eq!(listed(&pid)["archived"], true, "封存只是標記，清單裡還在、介面自己收起來");
    assert!(wav.is_file() && home.join("projects").join(&pid).is_dir());
    json(p, "POST", &format!("/api/projects/{pid}/archive"), t, Some(r#"{"archived":false}"#));
    assert_eq!(listed(&pid)["archived"], false);
    // 執行設定：合理的存下來；不合理的回 400，而且整筆不存
    let st = json(p, "POST", "/api/settings", t, Some(r#"{"reserve_cores":0,"stall_timeout_min":45,"upload_limit_mb":100,"background_priority":false}"#));
    assert_eq!(st["settings"]["reserve_cores"], 0);
    assert_eq!(st["settings"]["stall_timeout_min"], 45);
    assert_eq!(st["settings"]["upload_limit_mb"], 100);
    assert_eq!(st["settings"]["background_priority"], false);
    for bad in [r#"{"reserve_cores":99999}"#, r#"{"stall_timeout_min":-1}"#, r#"{"upload_limit_mb":0}"#, r#"{"background_priority":"yes"}"#, r#"{"stall_timeout_min":30,"upload_limit_mb":"many"}"#] {
        assert_eq!(http(p, "POST", "/api/settings", Some(t), Some(bad)).0, 400, "{bad}");
    }
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(home.join("settings.json")).unwrap()).unwrap();
    assert_eq!(saved["stall_timeout_min"], 45, "不合理的那一筆不能存進去一半：{saved}");
}

/// 選打哪一種：比較對象換成那個項目的職業基準、戰術依這次的數字排；自己選過的選手範本不能被換掉。
#[test]
fn discipline_switches_baseline_and_orders_tactics() {
    if !plugins_built() {
        return;
    }
    let root = tmp("tactics");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let srv = start_server(&home);
    let (p, t) = (srv.port, srv.token.as_str());
    let lib = json(p, "GET", "/api/tactics", t, None);
    let total = lib["library"]["tactics"].as_array().unwrap().iter().filter(|x| x["disciplines"].as_array().unwrap().contains(&serde_json::json!("xd"))).count();
    let id = json(p, "POST", "/api/demo", t, Some("{}"))["id"].as_str().unwrap().to_string();
    wait_job(&srv, &id);
    let detail = |id: &str| json(p, "GET", &format!("/api/projects/{id}"), t, None);
    assert!(detail(&id)["project"]["discipline"].is_null());
    assert_eq!(detail(&id)["template"]["id"], "baseline");

    let r = json(p, "POST", &format!("/api/projects/{id}/discipline"), t, Some(r#"{"discipline":"xd"}"#));
    assert!(r["job"].is_object(), "比較對象換了，要重新分析：{r}");
    wait_job(&srv, &id);
    let d = detail(&id);
    assert_eq!((&d["project"]["discipline"], &d["template"]["id"]), (&serde_json::json!("xd"), &serde_json::json!("baseline-xd")));
    assert_eq!(d["template"]["name_zh"], "混雙職業基準");

    let plan = json(p, "GET", &format!("/api/projects/{id}/tactics/xd"), t, None);
    assert_eq!(plan["measured"], true);
    assert_eq!(plan["items"].as_array().unwrap().len(), total, "超過能力的也要列");
    assert!(plan["unlock"][0]["n"].as_u64().unwrap() >= 1);
    // 不認得的項目：回錯誤，設定不動
    assert_eq!(http(p, "POST", &format!("/api/projects/{id}/discipline"), Some(t), Some(r#"{"discipline":"triples"}"#)).0, 400);
    assert_eq!(http(p, "GET", &format!("/api/projects/{id}/tactics/triples"), Some(t), None).0, 400);
    assert_eq!(detail(&id)["project"]["discipline"], "xd");

    // 自己選了選手範本之後再換項目：範本不動，也不用重新分析
    let tpl = json(p, "POST", "/api/templates", t, Some(&serde_json::json!({ "name": "baseline coach", "projects": [id] }).to_string()))["id"].as_str().unwrap().to_string();
    json(p, "POST", &format!("/api/projects/{id}/template"), t, Some(&serde_json::json!({ "template": tpl }).to_string()));
    wait_job(&srv, &id);
    let r = json(p, "POST", &format!("/api/projects/{id}/discipline"), t, Some(r#"{"discipline":"ms"}"#));
    assert!(r["job"].is_null(), "{r}");
    assert_eq!((&detail(&id)["project"]["discipline"], &detail(&id)["template"]["id"]), (&serde_json::json!("ms"), &serde_json::json!(tpl)));
}

// ── 假外掛（shell 腳本）：測取消與壞掉的外掛 ──────────────────────────────

/// 把一個 shell 腳本外掛寫進 `pdir/<id>/`，用 `BMCOACH_PLUGIN_PATH` 帶給主程式。
/// 腳本的工作目錄就是這次的 job 資料夾，結果檔直接寫在目前資料夾（`result.json`）。
#[cfg(unix)]
fn fake_plugin(pdir: &Path, id: &str, stage: &str, requires: &str, produces: &[&str], script: &str) {
    use std::os::unix::fs::PermissionsExt;
    let d = pdir.join(id);
    std::fs::create_dir_all(&d).unwrap();
    let manifest = serde_json::json!({
        "protocol": 1, "id": id, "version": "0.1.0", "title_zh": format!("測試外掛 {id}"),
        "kind": "analysis", "status": "ready", "stage": stage, "entry": "run.sh",
        "requires": serde_json::from_str::<Value>(requires).unwrap(), "produces": produces
    });
    std::fs::write(d.join("plugin.json"), manifest.to_string()).unwrap();
    std::fs::write(d.join("run.sh"), script).unwrap();
    std::fs::set_permissions(d.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// 關掉外掛的寫入限制（測試用的假外掛要把行程編號等寫在工作資料夾外面）
fn allow_outside_writes(root: &Path) {
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("settings.json"), r#"{"sandbox": false}"#).unwrap();
}

#[cfg(unix)]
fn run_with_plugins(args: &[&str], home: &Path, pdir: &Path) -> (String, String, bool) {
    let out = Command::new(host()).args(args).env("BMCOACH_HOME", home).env("BMCOACH_PLUGIN_PATH", pdir).output().unwrap();
    (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned(), out.status.success())
}

/// 行程還活著（殭屍不算）。
#[cfg(unix)]
/// 行程還在跑（殭屍行程 Z 算已結束）。用 ps 而不是 /proc：macOS 沒有 /proc。
#[cfg(unix)]
fn pid_alive(pid: &str) -> bool {
    Command::new("ps")
        .args(["-o", "stat=", "-p", pid])
        .output()
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            let s = s.trim();
            o.status.success() && !s.is_empty() && !s.starts_with('Z')
        })
        .unwrap_or(false)
}

/// 測試失敗時也要把卡住的假行程收掉，不能留在機器上跑。
#[cfg(unix)]
struct KillPidFile(PathBuf);

#[cfg(unix)]
impl Drop for KillPidFile {
    fn drop(&mut self) {
        if let Ok(s) = std::fs::read_to_string(&self.0) {
            let _ = Command::new("kill").args(["-KILL", "--"]).arg(s.trim()).stderr(Stdio::null()).status();
        }
    }
}

/// 取消時，外掛自己再開的子行程（ffmpeg、影片轉骨架的 Python）也要一起結束。
/// 以前用 `kill -KILL -<行程群組>`：Linux 的 kill 會把 `-1234` 當成選項，什麼也沒殺卻回報成功，子行程變孤兒繼續跑。
#[cfg(unix)]
#[test]
fn cancel_kills_children_of_the_plugin() {
    let root = tmp("pgkill");
    allow_outside_writes(&root); // 這個測試的外掛要在工作資料夾外留記號（行程編號等）；寫入限制另有測試
    let pdir = root.join("extra-plugins");
    let child_pid = root.join("child.pid");
    let _guard = KillPidFile(child_pid.clone());
    // 外掛開一個背景子行程再等它：只結束外掛本身的話，這個子行程會留下來
    fake_plugin(&pdir, "sleeper", "scan", r#"[{"kind":"video"}]"#, &[], &format!("#!/bin/sh\nsleep 300 &\necho $! > '{}'\nwait\n", child_pid.display()));
    let video = root.join("match.mp4");
    std::fs::write(&video, b"not really a video").unwrap();
    let srv = start_server_env(&root.join("home"), Some(&pdir));
    let body = serde_json::json!({ "sources": [{ "path": video.to_string_lossy() }], "name": "子行程測試", "run": true }).to_string();
    let r = json(srv.port, "POST", "/api/projects", &srv.token, Some(&body));
    let id = r["id"].as_str().unwrap().to_string();
    let job_id = r["job"]["id"].as_u64().unwrap();

    let t0 = Instant::now();
    let pid = loop {
        if let Ok(s) = std::fs::read_to_string(&child_pid) {
            if !s.trim().is_empty() {
                break s.trim().to_string();
            }
        }
        assert!(t0.elapsed() < Duration::from_secs(30), "外掛沒有開始跑");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(pid_alive(&pid), "取消之前子行程應該還活著");
    json(srv.port, "POST", &format!("/api/jobs/{job_id}/cancel"), &srv.token, Some("{}"));
    let d = wait_job(&srv, &id);
    assert_eq!(d["job"]["state"], "cancelled", "{}", d["job"]);
    let t1 = Instant::now();
    while pid_alive(&pid) && t1.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!pid_alive(&pid), "取消之後，外掛開的子行程（pid {pid}）還在跑");
}

/// 外掛回報成功、卻留下讀不了的發現檔，或登記到一半才發現有一筆產出不合格：
/// 只算這個外掛失敗，其他外掛照跑、紀錄照存，也不能留下這個外掛登記到一半的產出。
/// 以前整次分析直接中止：沒存檔、排在後面的外掛都沒跑。
#[cfg(unix)]
#[test]
fn broken_plugin_output_fails_only_that_plugin() {
    if !plugins_built() {
        return;
    }
    let root = tmp("badout");
    let home = root.join("home");
    let demo = root.join("demo");
    let (_, err, ok) = run(&["demo", demo.to_str().unwrap()], &home);
    assert!(ok, "demo 失敗：{err}");
    let project = demo.join("project");
    let (j, _, ok) = run(&["report", project.to_str().unwrap(), "--json"], &home);
    assert!(ok);
    let before: Value = serde_json::from_str(&j).unwrap();
    let n_before = before["findings"].as_array().unwrap().len();
    assert!(n_before >= 2, "示範應該有發現：{before}");

    let pdir = root.join("extra-plugins");
    let need = r#"[{"kind":"perception_contract"}]"#;
    // 發現檔不是 JSON
    fake_plugin(
        &pdir,
        "badfind",
        "scan",
        need,
        &[],
        "#!/bin/sh\necho 'this is not json' > findings.json\necho '{\"protocol\":1,\"status\":\"ok\",\"findings_file\":\"findings.json\"}' > result.json\n",
    );
    // 兩筆產出：第一筆正常，第二筆的檔案不存在
    fake_plugin(
        &pdir,
        "halfprod",
        "scan",
        need,
        &["test_a", "test_b"],
        "#!/bin/sh\necho '{}' > a.json\necho '{\"protocol\":1,\"status\":\"ok\",\"produced\":[{\"kind\":\"test_a\",\"file\":\"a.json\",\"quality\":1,\"coverage\":1,\"n\":1},{\"kind\":\"test_b\",\"file\":\"missing.json\",\"quality\":1,\"coverage\":1,\"n\":1}]}' > result.json\n",
    );
    let (_, err, ok) = run_with_plugins(&["run", project.to_str().unwrap()], &home, &pdir);
    assert!(ok, "壞掉的外掛不能讓整次分析中止：\n{err}");

    let runs: Value = serde_json::from_str(&std::fs::read_to_string(project.join("runs.json")).unwrap()).unwrap();
    let last = runs.as_array().unwrap().last().unwrap();
    assert_eq!(runs.as_array().unwrap().len(), 2, "這次分析要有紀錄");
    let module = |id: &str| last["modules"].as_array().unwrap().iter().find(|m| m["id"] == id).unwrap_or_else(|| panic!("模組紀錄裡沒有 {id}：{last}")).clone();
    let bad = module("badfind");
    assert_eq!(bad["status"], "failed", "{bad}");
    assert!(bad["detail_zh"].as_str().unwrap().contains("發現檔"), "要說明是發現檔讀不了：{bad}");
    let half = module("halfprod");
    assert_eq!(half["status"], "failed", "{half}");
    assert!(half["detail_zh"].as_str().unwrap().contains("missing.json"), "{half}");
    assert_eq!(module("footwork")["status"], "ran", "排在後面的外掛要照跑");
    // 這次的發現照常確認、存檔；壞外掛沒有動到發現紀錄
    let (j, _, ok) = run(&["report", project.to_str().unwrap(), "--json"], &home);
    assert!(ok);
    let after: Value = serde_json::from_str(&j).unwrap();
    assert_eq!(after["findings"].as_array().unwrap().len(), n_before, "{after}");
    assert!(after["stale"].as_array().unwrap().is_empty(), "不該有過期的發現：{}", after["stale"]);
    let log: Value = serde_json::from_str(&std::fs::read_to_string(project.join("findings.json")).unwrap()).unwrap();
    assert_eq!(log["run"], 2);
    // 登記到一半的產出不能留下
    let signals = std::fs::read_to_string(project.join("signals.json")).unwrap();
    assert!(!signals.contains("test_a"), "壞外掛的產出不能登記：{signals}");
}

/// 外掛的結果要和結束碼一致，宣告的檔案要在自己的工作資料夾裡（不能用 `..`、絕對路徑或符號連結指到外面）。
#[cfg(unix)]
#[test]
fn plugin_results_are_checked_against_exit_code_and_job_folder() {
    if !plugins_built() {
        return;
    }
    let root = tmp("exitpath");
    allow_outside_writes(&root); // 這個測試的外掛要在工作資料夾外留記號（行程編號等）；寫入限制另有測試
    let home = root.join("home");
    let demo = root.join("demo");
    let (_, err, ok) = run(&["demo", demo.to_str().unwrap()], &home);
    assert!(ok, "demo 失敗：{err}");
    let project = demo.join("project");
    let pdir = root.join("extra-plugins");
    let need = r#"[{"kind":"perception_contract"}]"#;
    let ok_result = r#"{"protocol":1,"status":"ok"}"#;
    // 寫了「成功」才當掉
    fake_plugin(&pdir, "okcrash", "scan", need, &[], &format!("#!/bin/sh\necho '{ok_result}' > result.json\nexit 3\n"));
    // 產出指到工作資料夾外面
    fake_plugin(
        &pdir,
        "escdot",
        "scan",
        need,
        &["test_esc"],
        "#!/bin/sh\necho '{}' > ../escape.json\necho '{\"protocol\":1,\"status\":\"ok\",\"produced\":[{\"kind\":\"test_esc\",\"file\":\"../escape.json\",\"quality\":1,\"coverage\":1,\"n\":1}]}' > result.json\n",
    );
    // 符號連結指到外面
    fake_plugin(
        &pdir,
        "esclink",
        "scan",
        need,
        &["test_link"],
        "#!/bin/sh\necho '{}' > ../escape2.json\nln -s ../escape2.json link.json\necho '{\"protocol\":1,\"status\":\"ok\",\"produced\":[{\"kind\":\"test_link\",\"file\":\"link.json\",\"quality\":1,\"coverage\":1,\"n\":1}]}' > result.json\n",
    );
    // 發現檔用絕對路徑
    let outside = root.join("outside-findings.json");
    std::fs::write(&outside, "[]").unwrap();
    fake_plugin(
        &pdir,
        "escfind",
        "scan",
        need,
        &[],
        &format!("#!/bin/sh\necho '{{\"protocol\":1,\"status\":\"ok\",\"findings_file\":\"{}\"}}' > result.json\n", outside.display()),
    );
    let (_, err, ok) = run_with_plugins(&["run", project.to_str().unwrap()], &home, &pdir);
    assert!(ok, "壞外掛不能讓整次分析中止：\n{err}");
    let runs: Value = serde_json::from_str(&std::fs::read_to_string(project.join("runs.json")).unwrap()).unwrap();
    let last = runs.as_array().unwrap().last().unwrap().clone();
    let module = |id: &str| last["modules"].as_array().unwrap().iter().find(|m| m["id"] == id).unwrap_or_else(|| panic!("模組紀錄裡沒有 {id}：{last}")).clone();
    let m = module("okcrash");
    assert_eq!(m["status"], "failed", "結束碼不是 0 就不能算成功：{m}");
    assert!(m["detail_zh"].as_str().unwrap().contains("結束碼"), "{m}");
    for id in ["escdot", "esclink", "escfind"] {
        let m = module(id);
        assert_eq!(m["status"], "failed", "{id}：檔案在工作資料夾外面不能接受：{m}");
        assert!(m["detail_zh"].as_str().unwrap().contains("工作資料夾"), "{id}：{m}");
    }
    let signals = std::fs::read_to_string(project.join("signals.json")).unwrap();
    assert!(!signals.contains("test_esc") && !signals.contains("test_link"), "外面的檔案不能登記成產出：{signals}");
    assert_eq!(module("footwork")["status"], "ran", "其他外掛照跑");
}

/// 上傳太大被拒（413）：瀏覽器還在送資料時，伺服器要讓它收到 413，不能直接重設連線（以前偶爾只看到「連線被重設」）。
#[test]
fn rejected_upload_still_gets_its_answer() {
    let root = tmp("up413");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("settings.json"), r#"{"upload_limit_mb":1}"#).unwrap();
    let srv = start_server_env(&home, None);
    let p = srv.port;
    for round in 0..5 {
        let mut s = TcpStream::connect(("127.0.0.1", p)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let size = 24 * 1024 * 1024usize;
        let head = format!(
            "POST /api/upload?name=big.mp4 HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\nConnection: close\r\nContent-Length: {size}\r\nX-BM-Token: {}\r\nContent-Type: application/octet-stream\r\n\r\n",
            srv.token
        );
        s.write_all(head.as_bytes()).unwrap();
        // 一邊送資料、一邊等回應（像瀏覽器一樣，不管伺服器有沒有回就繼續送）
        let mut w = s.try_clone().unwrap();
        let sender = std::thread::spawn(move || {
            let chunk = vec![0u8; 64 * 1024];
            let mut sent = 0;
            while sent < size {
                if w.write_all(&chunk).is_err() {
                    break;
                }
                sent += chunk.len();
            }
        });
        // 晚一點才讀（瀏覽器忙著送資料時就是這樣）：伺服器若直接關閉，RST 會把還沒讀的回應一起丟掉
        std::thread::sleep(Duration::from_millis(300));
        let mut buf = Vec::new();
        let r = s.read_to_end(&mut buf);
        let text = String::from_utf8_lossy(&buf).into_owned();
        assert!(text.starts_with("HTTP/1.1 413"), "第 {round} 次：應該收到 413，實際：{r:?} {:?}", text.chars().take(80).collect::<String>());
        let _ = s.shutdown(std::net::Shutdown::Both);
        let _ = sender.join();
    }
}

/// 外掛用背景優先序執行（別的程式要用 CPU 時先讓），並拿到執行緒上限；介面看得到「第幾步／共幾步」。
#[cfg(target_os = "linux")]
#[test]
fn plugins_run_at_background_priority_with_thread_cap_and_step_count() {
    if !plugins_built() {
        return;
    }
    let root = tmp("nice");
    allow_outside_writes(&root); // 這個測試的外掛要在工作資料夾外留記號（行程編號等）；寫入限制另有測試
    let pdir = root.join("extra-plugins");
    let probe = root.join("probe.txt");
    let script = format!(
        "#!/bin/sh\necho \"$(nice) $BMCOACH_THREADS $(ionice 2>/dev/null)\" > '{}'\necho '{{\"protocol\":1,\"status\":\"ok\"}}' > result.json\n",
        probe.display()
    );
    fake_plugin(&pdir, "aaa-probe", "scan", r#"[{"kind":"perception_contract"}]"#, &[], &script);
    let srv = start_server_env(&root.join("home"), Some(&pdir));
    let r = json(srv.port, "POST", "/api/demo", &srv.token, Some("{}"));
    let id = r["id"].as_str().unwrap().to_string();
    let d = wait_job(&srv, &id);
    assert_eq!(d["job"]["state"], "done", "{}", d["job"]);
    let text = std::fs::read_to_string(&probe).expect("假外掛要有跑");
    let mut it = text.split_whitespace();
    let niceness: i32 = it.next().unwrap().parse().unwrap();
    assert!(niceness >= 10, "外掛要用低優先序跑（nice ≥ 10），實際 {niceness}");
    let threads: usize = it.next().expect("要有 BMCOACH_THREADS").parse().unwrap();
    assert!(threads >= 1);
    if std::path::Path::new("/usr/bin/ionice").exists() || std::path::Path::new("/bin/ionice").exists() {
        assert!(text.contains("idle"), "磁碟也要用閒置優先序：{text}");
    }
    let (total, step) = (d["job"]["step_total"].as_u64().unwrap(), d["job"]["step_no"].as_u64().unwrap());
    assert!(total >= 2 && step >= 1 && step <= total, "步驟計數：{step}/{total}");
}

/// 開始前勾選：只跑勾的＋需要的前置步驟；沒選的標「這次沒選」，上次的發現照舊算數（不變成過期）。
#[test]
fn selected_modules_run_with_prerequisites_only() {
    if !plugins_built() {
        return;
    }
    let root = tmp("select");
    let home = root.join("home");
    let demo = root.join("demo");
    let (_, err, ok) = run(&["demo", demo.to_str().unwrap()], &home);
    assert!(ok, "demo 失敗：{err}");
    let project = demo.join("project");
    let p = project.to_str().unwrap();
    let (j, _, _) = run(&["report", p, "--json"], &home);
    let before: Value = serde_json::from_str(&j).unwrap();
    let n_before = before["findings"].as_array().unwrap().len();

    let (_, err, ok) = run(&["select", p, "footwork"], &home);
    assert!(ok, "{err}");
    let (_, err, ok) = run(&["run", p], &home);
    assert!(ok, "{err}");
    let runs: Value = serde_json::from_str(&std::fs::read_to_string(project.join("runs.json")).unwrap()).unwrap();
    let last = runs.as_array().unwrap().last().unwrap().clone();
    let mods = last["modules"].as_array().unwrap();
    let st = |id: &str| mods.iter().find(|m| m["id"] == id).map(|m| (m["status"].as_str().unwrap().to_string(), m["detail_zh"].as_str().unwrap_or("").to_string()));
    assert_eq!(st("footwork").unwrap().0, "ran", "{last}");
    assert_eq!(st("import").unwrap().0, "ran", "前置步驟要自動帶入：{last}");
    assert_eq!(st("hits").unwrap().0, "ran", "步法需要擊球事件：{last}");
    // 示範是單機位：多機位校正、三角化跑不了，不能被當成前置步驟帶進來（步數虛胖、多出注定「條件不足」的步驟）
    for id in ["multiview", "triangulate"] {
        let (s, d) = st(id).unwrap();
        assert!(s == "skipped" && d.contains("這次沒選"), "單機位不該帶入 {id}：{s} {d}");
    }
    let unselected: Vec<&Value> = mods.iter().filter(|m| m["detail_zh"].as_str().unwrap_or("").contains("這次沒選")).collect();
    assert!(!unselected.is_empty(), "其他功能要標「這次沒選」：{last}");
    assert!(unselected.iter().all(|m| m["status"] == "skipped"));
    let (j, _, _) = run(&["report", p, "--json"], &home);
    let after: Value = serde_json::from_str(&j).unwrap();
    let carried = after["carried"].as_array().unwrap();
    assert!(!carried.is_empty(), "沒選的功能，上次的發現要另外列成「這次沒選」：{after}");
    assert_eq!(after["findings"].as_array().unwrap().len() + carried.len(), n_before, "沒選的功能，上次的發現照舊保留、不能消失：{after}");
    assert!(carried.iter().all(|c| !after["findings"].as_array().unwrap().iter().any(|f| f["id"] == c["id"])), "沿用的不能混進這次重新確認的主清單");
    // 只勾步法，步法的結果要跟全部跑時一樣（可選輸入的產生者也要帶入：少了球場標定、擊球聲，結果會變差）
    let tiers = |v: &Value| -> Vec<(String, String)> {
        let all = v["findings"].as_array().unwrap().iter().chain(v["carried"].as_array().into_iter().flatten());
        let mut t: Vec<(String, String)> = all.map(|f| (f["id"].as_str().unwrap().to_string(), f["tier"].to_string())).collect();
        t.sort();
        t
    };
    assert_eq!(tiers(&after), tiers(&before), "只勾一項不能讓結果變了");
    assert_eq!(st("court").unwrap().0, "ran", "步法用得到球場標定：{last}");
    assert_eq!(st("audio").unwrap().0, "ran", "擊球事件用得到擊球聲：{last}");
    assert!(after["stale"].as_array().unwrap().is_empty(), "不能變成過期：{}", after["stale"]);

    // 改回全部
    let (_, err, ok) = run(&["select", p, "all"], &home);
    assert!(ok, "{err}");
    let (_, _, ok) = run(&["run", p], &home);
    assert!(ok);
    let runs: Value = serde_json::from_str(&std::fs::read_to_string(project.join("runs.json")).unwrap()).unwrap();
    let last = runs.as_array().unwrap().last().unwrap();
    assert!(!last["modules"].as_array().unwrap().iter().any(|m| m["detail_zh"].as_str().unwrap_or("").contains("這次沒選")), "{last}");
    let (_, err, ok) = run(&["select", p, "no-such-plugin"], &home);
    assert!(!ok && err.contains("沒有安裝"), "{err}");
}

/// 取消分析：沒輪到的外掛來不及重新確認，上一次確認過的發現不能整批掉進「過期」，
/// 報告要維持上次的結果（以前取消一次，整份報告就變空）。
#[cfg(unix)]
#[test]
fn cancel_keeps_the_previous_report() {
    if !plugins_built() {
        return;
    }
    let root = tmp("cancelkeep");
    allow_outside_writes(&root); // 這個測試的外掛要在工作資料夾外留記號（行程編號等）；寫入限制另有測試
    let pdir = root.join("extra-plugins");
    let arm = root.join("arm");
    let started = root.join("started");
    let _guard = KillPidFile(started.clone());
    // 排在最前面（scan 階段、編號 aaa）：沒有 arm 檔就馬上完成；有的話卡住等取消，這時其他外掛都還沒輪到
    let script = format!(
        "#!/bin/sh\nif [ -e '{}' ]; then\n  echo $$ > '{}'\n  exec sleep 300\nfi\necho '{{\"protocol\":1,\"status\":\"ok\"}}' > result.json\n",
        arm.display(),
        started.display()
    );
    fake_plugin(&pdir, "aaa-sleeper", "scan", r#"[{"kind":"perception_contract"}]"#, &[], &script);
    let srv = start_server_env(&root.join("home"), Some(&pdir));
    let p = srv.port;
    let r = json(p, "POST", "/api/demo", &srv.token, Some("{}"));
    let id = r["id"].as_str().unwrap().to_string();
    let d = wait_job(&srv, &id);
    assert_eq!(d["job"]["state"], "done", "{}", d["job"]);
    let n_before = d["findings"].as_array().unwrap().len();
    assert!(n_before >= 2, "示範應該有發現：{}", d["findings"]);
    assert!(d["stale"].as_array().unwrap().is_empty());

    // 全部重算，讓卡住的外掛先跑，然後取消
    std::fs::write(&arm, "x").unwrap();
    let job = json(p, "POST", &format!("/api/projects/{id}/run"), &srv.token, Some(r#"{"fresh":true}"#));
    let job_id = job["id"].as_u64().unwrap();
    let t0 = Instant::now();
    while !started.is_file() || std::fs::read_to_string(&started).map(|s| s.trim().is_empty()).unwrap_or(true) {
        assert!(t0.elapsed() < Duration::from_secs(30), "卡住的外掛沒有開始");
        std::thread::sleep(Duration::from_millis(50));
    }
    json(p, "POST", &format!("/api/jobs/{job_id}/cancel"), &srv.token, Some("{}"));
    let d2 = wait_job(&srv, &id);
    assert_eq!(d2["job"]["state"], "cancelled", "{}", d2["job"]);
    assert_eq!(d2["findings"].as_array().unwrap().len(), n_before, "取消之後報告要維持上次的結果：{}", d2["findings"]);
    assert!(d2["stale"].as_array().unwrap().is_empty(), "沒輪到的外掛不該被當成過期：{}", d2["stale"]);
    // 取消的那一次有留下紀錄
    assert_eq!(d2["runs"][0]["run"], 2);
}

#[test]
fn another_program_cannot_analyze_the_same_project() {
    if !plugins_built() {
        return;
    }
    let root = tmp("lock");
    let home = root.join("home");
    let demo = root.join("demo");
    let (_, err, ok) = run(&["demo", demo.to_str().unwrap()], &home);
    assert!(ok, "demo 失敗：{err}");
    let project = demo.join("project");
    // 這個測試程式扮演「另一個正在分析的程式」：拿著專案鎖
    let held = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(project.join("run.lock")).unwrap();
    held.try_lock().unwrap();
    let runs_before = std::fs::read_to_string(project.join("runs.json")).unwrap();
    let (_, err, ok) = run(&["run", project.to_str().unwrap()], &home);
    assert!(!ok && err.contains("另一個程式"), "應該拒絕同時分析：{err}");
    assert_eq!(std::fs::read_to_string(project.join("runs.json")).unwrap(), runs_before, "被拒絕的那次不能動到紀錄");
    held.unlock().unwrap();
    let (_, err, ok) = run(&["run", project.to_str().unwrap()], &home);
    assert!(ok, "放開之後就能分析：{err}");
}

#[test]
fn broken_findings_file_stops_the_run_instead_of_erasing_history() {
    if !plugins_built() {
        return;
    }
    let root = tmp("brokenlog");
    let home = root.join("home");
    let demo = root.join("demo");
    let (_, err, ok) = run(&["demo", demo.to_str().unwrap()], &home);
    assert!(ok, "demo 失敗：{err}");
    let project = demo.join("project");
    for f in ["findings.json", "findings.json.copy"] {
        std::fs::write(project.join(f), b"{\"run\": 1, \"curr").unwrap();
    }
    let (_, err, ok) = run(&["run", project.to_str().unwrap()], &home);
    assert!(!ok && err.contains("紀錄檔壞了"), "{err}");
    assert_eq!(std::fs::read(project.join("findings.json")).unwrap(), b"{\"run\": 1, \"curr", "壞檔原樣留著，不被空紀錄覆寫");
}

#[test]
fn project_page_never_shows_a_finished_job_with_unfinished_files() {
    if !plugins_built() {
        return;
    }
    let root = tmp("tornread");
    let srv = start_server(&root.join("home"));
    let p = srv.port;
    let r = json(p, "POST", "/api/demo", &srv.token, Some("{}"));
    let id = r["id"].as_str().unwrap().to_string();
    let d = wait_job(&srv, &id);
    assert_eq!(d["job"]["state"], "done", "{}", d["job"]);
    let n_before = d["findings"].as_array().unwrap().len();
    // 重算一次，同時一直讀專案頁：任何一次都不能讀到空的發現（寫到一半），結束時一定看得到這一次的紀錄
    json(p, "POST", &format!("/api/projects/{id}/run"), &srv.token, Some(r#"{"fresh":true}"#));
    let t0 = Instant::now();
    loop {
        let (code, body) = http(p, "GET", &format!("/api/projects/{id}"), Some(&srv.token), None);
        assert_eq!(code, 200, "{}", String::from_utf8_lossy(&body));
        let v: Value = serde_json::from_slice(&body).unwrap();
        assert!(v["findings"].as_array().unwrap().len() >= n_before.min(1), "讀到寫一半的發現紀錄：{}", v["findings"]);
        assert!(!v["runs"].as_array().unwrap().is_empty(), "讀到寫一半的分析紀錄");
        if v["job"]["state"] == "done" {
            assert_eq!(v["runs"][0]["run"], 2, "工作已完成，紀錄卻還是上一次的：{}", v["runs"][0]);
            break;
        }
        assert!(t0.elapsed() < Duration::from_secs(120), "重算沒有結束");
    }
}

#[test]
#[cfg(target_os = "linux")]
fn plugins_cannot_write_outside_their_folder_or_see_secrets() {
    if !plugins_built() {
        return;
    }
    let root = tmp("sandbox");
    let home = root.join("home");
    let pdir = root.join("extra-plugins");
    let outside = root.join("your-files");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("match.mp4"), b"precious").unwrap();
    // 外掛試著：在你的資料夾建檔、刪你的影片、偷看環境變數；也記下暫存資料夾在哪
    let script = format!(
        "#!/bin/sh\nif echo x > '{o}/escape.txt' 2>/dev/null; then echo write=yes >> report.txt; else echo write=no >> report.txt; fi\n\
         if rm -f '{o}/match.mp4' 2>/dev/null && [ ! -e '{o}/match.mp4' ]; then echo delete=yes >> report.txt; else echo delete=no >> report.txt; fi\n\
         echo \"tmp=$TMPDIR\" >> report.txt\nenv > env.txt\necho '{{\"protocol\":1,\"status\":\"ok\"}}' > result.json\n",
        o = outside.display()
    );
    fake_plugin(&pdir, "zzz-probe", "scan", "[]", &[], &script);
    let demo = root.join("demo");
    let out = Command::new(host())
        .args(["demo", demo.to_str().unwrap()])
        .env("BMCOACH_HOME", &home)
        .env("BMCOACH_PLUGIN_PATH", &pdir)
        .env("BM_TEST_SECRET_TOKEN", "hunter2")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let jobs = demo.join("project").join("jobs");
    let job = std::fs::read_dir(&jobs).unwrap().flatten().map(|e| e.path()).find(|p| p.to_string_lossy().contains("zzz-probe")).expect("probe 有跑");
    let report = std::fs::read_to_string(job.join("report.txt")).unwrap();
    assert!(report.contains("write=no"), "外掛不能在工作資料夾外建檔：{report}");
    assert!(report.contains("delete=no") && outside.join("match.mp4").is_file(), "外掛不能刪你的檔案：{report}");
    assert!(report.contains(&format!("tmp={}", job.join("tmp").display())), "暫存要在工作資料夾裡：{report}");
    let env = std::fs::read_to_string(job.join("env.txt")).unwrap();
    assert!(!env.contains("hunter2"), "白名單以外的環境變數不能給外掛");
    assert!(env.contains("BMCOACH_HOME="), "本程式的設定照樣給");
    assert!(std::fs::read_to_string(job.join("stderr.log")).unwrap().contains("寫入限制"), "記錄裡寫明限制");
}

#[test]
#[cfg(unix)]
fn a_plugin_with_no_progress_is_stopped_and_the_rest_still_runs() {
    if !plugins_built() {
        return;
    }
    use std::os::unix::fs::PermissionsExt;
    let root = tmp("stall");
    let home = root.join("home");
    let pdir = root.join("extra-plugins");
    let d = pdir.join("aaa-stuck");
    std::fs::create_dir_all(&d).unwrap();
    let manifest = serde_json::json!({
        "protocol": 1, "id": "aaa-stuck", "version": "0.1.0", "title_zh": "卡住的外掛", "kind": "analysis", "status": "ready",
        "stage": "scan", "entry": "run.sh", "requires": [], "produces": [], "stall_timeout_s": 2
    });
    std::fs::write(d.join("plugin.json"), manifest.to_string()).unwrap();
    // 行程編號寫在自己的工作資料夾（外面寫不進去）
    std::fs::write(d.join("run.sh"), "#!/bin/sh\necho $$ > stuck.pid\nexec sleep 300\n").unwrap();
    std::fs::set_permissions(d.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let t0 = Instant::now();
    let demo = root.join("demo");
    let (out, err, ok) = run_with_plugins(&["demo", demo.to_str().unwrap()], &home, &pdir);
    assert!(t0.elapsed() < Duration::from_secs(120), "卡住的外掛要被結束，不能讓整個分析等 300 秒");
    assert!(ok, "其他功能照樣完成：{err}");
    assert!(out.contains("逾時"), "報告要說明是逾時：{out}");
    let jobs = demo.join("project").join("jobs");
    let job = std::fs::read_dir(&jobs).unwrap().flatten().map(|e| e.path()).find(|p| p.to_string_lossy().contains("aaa-stuck")).unwrap();
    let p = std::fs::read_to_string(job.join("stuck.pid")).unwrap();
    assert!(!pid_alive(p.trim()), "卡住的行程要真的被結束");
}

#[test]
fn changing_a_file_listed_inside_another_reruns_its_users() {
    if !plugins_built() {
        return;
    }
    let root = tmp("nested");
    let home = root.join("home");
    let demo = root.join("demo");
    let (_, err, ok) = run(&["demo", demo.to_str().unwrap(), "--full"], &home);
    assert!(ok, "雙機位示範失敗：{err}");
    let project = demo.join("project");
    // 多機位清單裡列的第二支機位聲音檔：清單本身不變，內容換掉
    let signals: Value = serde_json::from_str(&std::fs::read_to_string(project.join("signals.json")).unwrap()).unwrap();
    let mc_file = signals["entries"]["multicam"]["file"].as_str().unwrap().to_string();
    let deps: Vec<String> = signals["entries"]["multicam"]["deps"].as_array().expect("多機位清單要列出引用的檔案").iter().map(|d| d.as_str().unwrap().to_string()).collect();
    let mc: Value = serde_json::from_str(&std::fs::read_to_string(project.join(&mc_file)).unwrap()).unwrap();
    let audio = mc["cameras"][1]["audio"].as_str().expect("第二支機位有聲音").to_string();
    assert!(deps.contains(&audio), "聲音檔要在引用清單裡：{deps:?}");
    let (_, err2, ok2) = run(&["run", project.to_str().unwrap()], &home);
    assert!(ok2 && err2.contains("多機位") && err2.lines().filter(|l| l.contains("multiview")).all(|l| l.contains("沿用")), "沒改東西時沿用：{err2}");
    let mut bytes = std::fs::read(&audio).unwrap();
    let n = bytes.len();
    bytes[n - 1000..].iter_mut().for_each(|b| *b = b.wrapping_add(1));
    std::fs::write(&audio, &bytes).unwrap();
    let (_, err3, ok3) = run(&["run", project.to_str().unwrap()], &home);
    assert!(ok3, "{err3}");
    let line = err3.lines().find(|l| l.contains("multiview")).unwrap_or_default();
    assert!(!line.contains("沿用"), "清單裡引用的聲音換了，多機位校正要重跑：{line}");
}

#[test]
#[cfg(unix)]
fn plugins_left_running_by_a_crashed_host_are_stopped_on_restart() {
    if !plugins_built() {
        return;
    }
    let root = tmp("orphan");
    let home = root.join("home");
    let pdir = root.join("extra-plugins");
    // 外掛本身留著（指令列含 job.json 路徑），睡覺的是它的子行程
    fake_plugin(&pdir, "aaa-long", "scan", "[]", &[], "#!/bin/sh\nsleep 300\n");
    let mut srv = start_server_env(&home, Some(&pdir));
    let r = json(srv.port, "POST", "/api/demo", &srv.token, Some("{}"));
    let id = r["id"].as_str().unwrap().to_string();
    // 等外掛開始跑、記下行程編號
    let jobs = home.join("projects").join(&id).join("jobs");
    let t0 = Instant::now();
    let pid_file = loop {
        let found = std::fs::read_dir(&jobs).ok().and_then(|rd| rd.flatten().map(|e| e.path().join("plugin.pid")).find(|p| p.to_string_lossy().contains("aaa-long") && p.is_file()));
        if let Some(p) = found {
            break p;
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "外掛沒有開始");
        std::thread::sleep(Duration::from_millis(50));
    };
    let pid = std::fs::read_to_string(&pid_file).unwrap().trim().to_string();
    let _guard = KillPidFile(pid_file.clone());
    // 主程式閃退（不是正常結束）：外掛在自己的行程群組，會留下來
    srv.child.kill().unwrap();
    let _ = srv.child.wait();
    assert!(pid_alive(&pid), "外掛應該還在跑（這正是要處理的情況）");
    // 重開：認出上次沒跑完、結束留下來的外掛
    let srv2 = start_server_env(&home, Some(&pdir));
    let t1 = Instant::now();
    while pid_alive(&pid) {
        assert!(t1.elapsed() < Duration::from_secs(20), "重開之後要結束上次留下來的外掛");
        std::thread::sleep(Duration::from_millis(50));
    }
    let d = json(srv2.port, "GET", &format!("/api/projects/{id}"), &srv2.token, None);
    assert_eq!(d["job"]["state"], "interrupted", "{}", d["job"]);
}

#[test]
fn half_uploads_and_unrunnable_selections_are_refused() {
    if !plugins_built() {
        return;
    }
    let root = tmp("halfup");
    let srv = start_server(&root.join("home"));
    let p = srv.port;
    let body = "{\"type\":\"header\",\"schema\":\"bmcoach.perception/0.1\",\"video\":{\"width\":1920,\"height\":1080,\"fps\":30},\"skeleton\":\"coco17\"}\n{\"type\":\"frame\",\"t_us\":0,\"persons\":[]}\n";
    let (code, resp) = http(p, "POST", "/api/upload?name=m.perception.jsonl", Some(&srv.token), Some(body));
    assert_eq!(code, 200, "{}", String::from_utf8_lossy(&resp));
    let up: Value = serde_json::from_slice(&resp).unwrap();
    let path = up["path"].as_str().unwrap().to_string();
    let meta = format!("{path}.upload.json");
    let done = std::fs::read_to_string(&meta).unwrap();
    assert!(done.contains("\"done\": true"), "{done}");
    let create = |p: u16| {
        let (code, b) = http(p, "POST", "/api/projects", Some(&srv.token), Some(&serde_json::json!({ "sources": [{ "path": path }], "run": false }).to_string()));
        (code, serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null))
    };
    // 傳到一半主程式就閃退：紀錄停在「上傳中」
    std::fs::write(&meta, r#"{"expected": 999, "done": false}"#).unwrap();
    let (code, r) = create(p);
    assert!(code == 400 && r.to_string().contains("沒有上傳完整"), "{code} {r}");
    // 紀錄說完成，但檔案被截斷了
    std::fs::write(&meta, &done).unwrap();
    let full = std::fs::read(&path).unwrap();
    std::fs::write(&path, &full[..full.len() - 5]).unwrap();
    let (code, r) = create(p);
    assert!(code == 400 && r.to_string().contains("沒有上傳完整"), "{code} {r}");
    std::fs::write(&path, &full).unwrap();
    let (code, r) = create(p);
    assert!(code == 200 && r["id"].is_string(), "完整的檔案可以建專案：{code} {r}");

    // 勾選：工具、規劃中、沒安裝的都不收（不然真正的分析全被當成「這次沒選」）
    let id = r["id"].as_str().unwrap();
    for bad in ["synth", "perception-rtm", "no-such-module"] {
        let (code, b) = http(p, "POST", &format!("/api/projects/{id}/selection"), Some(&srv.token), Some(&format!(r#"{{"selected":["{bad}"]}}"#)));
        assert_eq!(code, 400, "{bad} 應該被拒絕：{}", String::from_utf8_lossy(&b));
    }
    let (code, _) = http(p, "POST", &format!("/api/projects/{id}/selection"), Some(&srv.token), Some(r#"{"selected":["footwork"]}"#));
    assert_eq!(code, 200);
}

#[test]
#[cfg(unix)]
fn video_projects_get_their_player_list_after_the_first_analysis() {
    if !plugins_built() {
        return;
    }
    let root = tmp("vidtracks");
    let pdir = root.join("extra-plugins");
    // 代替「影片轉骨架」：從影片產生感知資料（兩個人）
    let mut lines = vec![r#"{"type":"header","schema":"bmcoach.perception/0.1","video":{"width":1920,"height":1080,"fps":30},"skeleton":"coco17"}"#.to_string()];
    for i in 0..30 {
        let k: Vec<String> = (0..17).map(|j| format!("[{},{},0.9]", 900 + j, 500 + 10 * j)).collect();
        lines.push(format!(
            r#"{{"type":"frame","t_us":{},"persons":[{{"track":1,"bbox":[850,450,120,300],"kpts":[{k}]}},{{"track":2,"bbox":[950,150,60,150],"kpts":[{k}]}}]}}"#,
            i * 33_333,
            k = k.join(",")
        ));
    }
    let contract = lines.join("\n") + "\n";
    let script = format!("#!/bin/sh\ncat > c.perception.jsonl <<'JSONL'\n{contract}JSONL\necho '{{\"protocol\":1,\"status\":\"ok\",\"produced\":[{{\"kind\":\"perception_contract\",\"file\":\"c.perception.jsonl\",\"quality\":0.7,\"coverage\":1.0,\"n\":1}}]}}' > result.json\n");
    fake_plugin(&pdir, "aaa-perception", "scan", r#"[{"kind":"video"}]"#, &["perception_contract"], &script);
    let video = root.join("match.mp4");
    std::fs::write(&video, b"not really a video").unwrap();
    let srv = start_server_env(&root.join("home"), Some(&pdir));
    let body = serde_json::json!({ "sources": [{ "path": video.to_string_lossy() }], "name": "影片專案", "run": false }).to_string();
    let r = json(srv.port, "POST", "/api/projects", &srv.token, Some(&body));
    let id = r["id"].as_str().unwrap().to_string();
    let before = json(srv.port, "GET", &format!("/api/projects/{id}"), &srv.token, None);
    assert!(before["tracks"].as_array().unwrap().is_empty(), "建立時還沒有骨架，清單是空的");
    json(srv.port, "POST", &format!("/api/projects/{id}/run"), &srv.token, Some("{}"));
    let d = wait_job(&srv, &id);
    let tracks = d["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 2, "跑完影片轉骨架就要有「哪個是你」的清單：{}", d["tracks"]);
}

/// 兩個主程式共用同一個資料夾：後開的那個不能把先開的那個正在跑的分析當成「閃退留下的」而砍掉。
#[cfg(unix)]
#[test]
fn a_second_host_does_not_stop_the_first_hosts_analysis() {
    if !plugins_built() {
        return;
    }
    let root = tmp("two-hosts");
    let home = root.join("home");
    let pdir = root.join("extra-plugins");
    fake_plugin(&pdir, "aaa-long", "scan", "[]", &[], "#!/bin/sh\nsleep 300\n");
    let srv = start_server_env(&home, Some(&pdir));
    let r = json(srv.port, "POST", "/api/demo", &srv.token, Some("{}"));
    let id = r["id"].as_str().unwrap().to_string();
    let job_id = r["job"]["id"].as_u64().unwrap();
    let jobs = home.join("projects").join(&id).join("jobs");
    let t0 = Instant::now();
    let pid_file = loop {
        let found = std::fs::read_dir(&jobs).ok().and_then(|rd| rd.flatten().map(|e| e.path().join("plugin.pid")).find(|p| p.to_string_lossy().contains("aaa-long") && p.is_file()));
        if let Some(p) = found {
            break p;
        }
        assert!(t0.elapsed() < Duration::from_secs(60), "外掛沒有開始");
        std::thread::sleep(Duration::from_millis(50));
    };
    let pid = std::fs::read_to_string(&pid_file).unwrap().trim().to_string();
    let _guard = KillPidFile(pid_file.clone());
    // 第二個主程式開起來（同一個資料夾）
    let srv2 = start_server_env(&home, Some(&pdir));
    std::thread::sleep(Duration::from_millis(500));
    assert!(pid_alive(&pid), "後開的主程式把先開的那個正在跑的外掛砍掉了");
    let status: Value = serde_json::from_slice(&std::fs::read(home.join("projects").join(&id).join("status.json")).unwrap()).unwrap();
    assert_ne!(status["state"], "interrupted", "還在跑的分析被標成中斷：{status}");
    let d = json(srv.port, "GET", &format!("/api/projects/{id}"), &srv.token, None);
    assert_eq!(d["job"]["state"], "running", "{}", d["job"]);
    drop(srv2);
    // 收尾：由原本的主程式取消
    json(srv.port, "POST", &format!("/api/jobs/{job_id}/cancel"), &srv.token, Some("{}"));
    let d = wait_job(&srv, &id);
    assert_eq!(d["job"]["state"], "cancelled", "{}", d["job"]);
}

/// 分析進行中不能改設定（哪個是你、範本）：同一次分析會混用新舊設定。要回 409，設定不動。
#[test]
fn settings_cannot_change_while_the_project_is_being_analyzed() {
    if !plugins_built() {
        return;
    }
    let root = tmp("busy-settings");
    let home = root.join("home");
    let srv = start_server(&home);
    let r = json(srv.port, "POST", "/api/demo", &srv.token, Some("{}"));
    let id = r["id"].as_str().unwrap().to_string();
    let d = wait_job(&srv, &id);
    assert_eq!(d["job"]["state"], "done", "{}", d["job"]);
    let project = home.join("projects").join(&id);
    let before = std::fs::read_to_string(project.join("project.json")).unwrap();
    // 這個測試程式扮演「正在分析的程式」：拿著專案鎖
    let held = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(project.join("run.lock")).unwrap();
    held.try_lock().unwrap();
    let (code, body) = http(srv.port, "POST", &format!("/api/projects/{id}/identity"), Some(&srv.token), Some(r#"{"me":2,"left_handed":true}"#));
    assert_eq!(code, 409, "{}", String::from_utf8_lossy(&body));
    assert!(String::from_utf8_lossy(&body).contains("分析正在進行中"));
    let (code, body) = http(srv.port, "POST", &format!("/api/projects/{id}/template"), Some(&srv.token), Some(r#"{"template":null}"#));
    assert_eq!(code, 409, "{}", String::from_utf8_lossy(&body));
    assert_eq!(std::fs::read_to_string(project.join("project.json")).unwrap(), before, "被拒絕時設定不能動");
    held.unlock().unwrap();
    json(srv.port, "POST", &format!("/api/projects/{id}/identity"), &srv.token, Some(r#"{"me":2,"left_handed":false}"#));
    let d = wait_job(&srv, &id);
    assert_eq!(d["job"]["state"], "done", "{}", d["job"]);
}

/// 進步頁：每項練習帶著它要看的數字，而且那些數字排在最前面（以前照字母排，練習的數字常被收進「其他」）。
#[test]
fn progress_puts_the_practiced_metrics_first() {
    if !plugins_built() {
        return;
    }
    let root = tmp("progress-order");
    let home = root.join("home");
    let srv = start_server(&home);
    let r = json(srv.port, "POST", "/api/demo", &srv.token, Some("{}"));
    let id = r["id"].as_str().unwrap().to_string();
    let d = wait_job(&srv, &id);
    assert_eq!(d["job"]["state"], "done", "{}", d["job"]);
    let p = json(srv.port, "GET", "/api/progress", &srv.token, None);
    let practice = p["practice"].as_array().unwrap();
    let linked: Vec<&str> = practice.iter().filter_map(|x| x["metric"].as_str()).collect();
    assert!(!linked.is_empty(), "示範的練習至少有一項對得到數字：{p}");
    let keys: Vec<&str> = p["series"].as_array().unwrap().iter().map(|s| s["key"].as_str().unwrap()).collect();
    for (i, k) in linked.iter().enumerate() {
        assert!(keys.iter().position(|x| x == k).is_some_and(|pos| pos <= i), "練習的數字 {k} 要排在前面：{keys:?}");
    }
}
