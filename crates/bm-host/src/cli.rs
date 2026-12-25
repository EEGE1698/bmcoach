//! 指令列。

use crate::home::Home;
use crate::install;
use crate::projectops;
use crate::registry::{self, Registry};
use crate::run::{self, RunOptions};
use crate::server;
use crate::tactics;
use bm_core::court::Handedness;
use bm_core::finding::FindingLog;
use bm_core::plugin::{read_json, PluginKind, PluginStatus, PROTOCOL};
use bm_core::project::{Discipline, SourceRef, FINDINGS_FILE, RUNS_FILE};
use bm_core::report::{render_zh, RunSummary};
use bm_core::signal::kinds;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const HELP: &str = "\
羽球 AI 教練 bmcoach

用法：
  bmcoach                               開啟介面（瀏覽器）
  bmcoach ui [--port N] [--no-open]     同上，可指定連接埠、不自動開瀏覽器
  bmcoach install [外掛…] [--repo 位置]  從外掛庫安裝（核心一定會裝）；不指定外掛時裝建議的全部
  bmcoach catalog [--repo 位置]          列出外掛庫裡可安裝的功能
  bmcoach demo [資料夾] [--full]        產生合成資料並跑完整流程（--full：雙機位 3D 全部分析）
  bmcoach new <專案資料夾> [來源…]       建立專案（只記路徑，不複製、不改你的檔案）
                                        來源直接列路徑會自動判斷種類；同一場的多支影片＝多機位
      --perception <檔案>   感知資料（bmcoach.perception JSONL）
      --gb <資料夾>         Good-Badminton 的輸出資料夾（metadata.json＋detections.jsonl）
      --audio <檔案>        影片或 WAV（取聲音用）
      --video <檔案>        影片檔
      --me <編號>           骨架資料裡哪個人是你
      --left-handed         左手持拍
      --name <名稱>         顯示名稱
      --type <項目>         打哪一種：男單、女單、男雙、女雙、混雙（或 ms ws md wd xd）
  bmcoach run <專案資料夾> [--skip a,b] [--quiet] [--fresh]
                                        依能力圖執行所有條件滿足的外掛（--fresh：不沿用上次結果）
  bmcoach report <專案資料夾> [--json]   顯示最近一次的報告
  bmcoach template list                 列出範本（內建基準＋你存的）
  bmcoach template save <名稱> <專案…>   用專案的分析結果建範本（例：教練、想學的選手的影片）
  bmcoach template use <專案> <範本|baseline>
                                        專案改跟某個範本比（下次分析生效）
  bmcoach tactics [項目] [專案]           列出戰術；加上專案時依那次量到的數字排（現在就能練穩／差一點／超過目前能力）
  bmcoach type <專案> <項目|off>         設定打哪一種（比較基準跟著換成那個項目的職業基準）
  bmcoach court <專案> x,y x,y x,y x,y   手動點球場四個角（近左、近右、遠右、遠左，畫面像素）
  bmcoach court <專案> off              先不用手動角點（檔案保留）
  bmcoach select <專案> <外掛編號,…|all> 之後的分析只跑勾的（需要的前置步驟會自動帶入）；all＝全部
  bmcoach progress [專案…]              跨專案的進步曲線（數字）與這週的練習
  bmcoach plugins                       列出已安裝與規劃中的外掛
  bmcoach version
";

struct Args {
    pos: Vec<String>,
    flags: BTreeMap<String, String>,
}

fn parse(raw: &[String], with_value: &[&str]) -> Result<Args, String> {
    let mut pos = Vec::new();
    let mut flags = BTreeMap::new();
    let mut i = 0;
    while i < raw.len() {
        let a = &raw[i];
        if let Some(name) = a.strip_prefix("--") {
            if with_value.contains(&name) {
                let v = raw.get(i + 1).ok_or(format!("--{name} 需要一個值"))?;
                // 同一個旗標給兩次：以前後面的默默蓋掉前面的。多支影片請直接列在後面（不加旗標）
                if flags.contains_key(name) {
                    return Err(format!("--{name} 給了兩次；多個檔案請直接列在指令後面（例：bmcoach new 專案 a.mp4 b.mp4）"));
                }
                flags.insert(name.to_string(), v.clone());
                i += 2;
                continue;
            }
            flags.insert(name.to_string(), String::new());
        } else {
            pos.push(a.clone());
        }
        i += 1;
    }
    Ok(Args { pos, flags })
}

pub fn main() -> i32 {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = raw.first() else {
        return match server::serve(None, true) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("錯誤：{e}");
                1
            }
        };
    };
    let rest = &raw[1..];
    let r = match cmd.as_str() {
        "version" | "--version" | "-V" => {
            println!("bmcoach {}（外掛協定 v{PROTOCOL}）", bm_core::VERSION);
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(())
        }
        "plugins" => cmd_plugins(),
        "ui" => cmd_ui(rest),
        "install" => cmd_install(rest),
        "catalog" => cmd_catalog(rest),
        "new" => cmd_new(rest),
        "run" => cmd_run(rest),
        "report" => cmd_report(rest),
        "demo" => cmd_demo(rest),
        "template" => cmd_template(rest),
        "tactics" => cmd_tactics(rest),
        "type" => cmd_type(rest),
        "court" => cmd_court(rest),
        "select" => cmd_select(rest),
        "progress" => cmd_progress(rest),
        other => Err(format!("不認得的指令「{other}」\n\n{HELP}")),
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("錯誤：{e}");
            1
        }
    }
}

fn cmd_plugins() -> Result<(), String> {
    let reg = registry::discover();
    println!("搜尋路徑：");
    for d in &reg.searched {
        println!("  {}", d.display());
    }
    println!("\n已安裝：");
    for p in reg.plugins.iter().filter(|p| p.manifest.status == PluginStatus::Ready) {
        let m = &p.manifest;
        let kind = if m.kind == PluginKind::Tool { "工具" } else { m.stage.label_zh() };
        let ok = if p.entry.is_some() { String::new() } else { format!("（缺執行檔，位置 {}）", p.dir.display()) };
        println!("  {:<10} {:<6} {}{}", m.id, kind, m.title_zh, ok);
    }
    println!("\n規劃中（尚未實作）：");
    for p in reg.plugins.iter().filter(|p| p.manifest.status == PluginStatus::Planned) {
        println!("  {:<16} {}", p.manifest.id, p.manifest.title_zh);
    }
    for w in &reg.warnings {
        eprintln!("注意：{w}");
    }
    Ok(())
}

fn cmd_new(rest: &[String]) -> Result<(), String> {
    let a = parse(rest, &["perception", "gb", "audio", "video", "me", "name", "type"])?;
    let dir = a.pos.first().ok_or("需要專案資料夾路徑")?;
    let mut sources = Vec::new();
    let mut add = |flag: &str, kind: &str| {
        if let Some(v) = a.flags.get(flag) {
            sources.push(SourceRef { kind: kind.into(), path: v.clone(), note_zh: None });
        }
    };
    add("perception", kinds::PERCEPTION_CONTRACT);
    add("gb", kinds::GB_OUTPUT);
    add("audio", kinds::AUDIO_SOURCE);
    add("video", kinds::VIDEO);
    // 資料夾之後的其他路徑：自動判斷種類（例：bmcoach new 專案 cam1.mp4 cam2.mp4＝兩支機位）
    for extra in a.pos.iter().skip(1) {
        let (kind, label) = crate::inspect::kind_of(Path::new(extra));
        let kind = kind.ok_or(format!("認不出「{extra}」（{label}）；可以用 --perception／--gb／--audio／--video 指定"))?;
        sources.push(SourceRef { kind: kind.into(), path: extra.clone(), note_zh: None });
    }
    let has_audio = sources.iter().any(|s| s.kind == kinds::AUDIO_SOURCE);
    if !has_audio {
        if let Some(v) = sources.iter().find(|s| s.kind == kinds::VIDEO).map(|s| s.path.clone()) {
            // 影片本身就有聲音（多支影片時用第一支，其他機位的聲音由多機位外掛處理）
            sources.push(SourceRef { kind: kinds::AUDIO_SOURCE.into(), path: v, note_zh: Some("取自影片的聲音".into()) });
        }
    }
    let me = a.flags.get("me").map(|v| v.parse::<u32>().map_err(|_| format!("--me 要是數字：{v}"))).transpose()?;
    let hand = if a.flags.contains_key("left-handed") { Handedness::Left } else { Handedness::Right };
    let kind = a.flags.get("type").map(|s| discipline_arg(s)).transpose()?;
    projectops::create(Path::new(dir), sources, me, hand, a.flags.get("name").cloned())?;
    if kind.is_some() {
        tactics::set_discipline(Path::new(dir), kind)?;
    }
    println!("已建立專案：{dir}\n下一步：bmcoach run {dir}");
    Ok(())
}

fn cmd_run(rest: &[String]) -> Result<(), String> {
    let a = parse(rest, &["skip"])?;
    let dir = PathBuf::from(a.pos.first().ok_or("需要專案資料夾路徑")?);
    let reg = registry::discover();
    warn(&reg);
    let skip: BTreeSet<String> = a.flags.get("skip").map(|s| s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    let opts = RunOptions { skip, quiet: a.flags.contains_key("quiet"), fresh: a.flags.contains_key("fresh"), ..Default::default() };
    let summary = run::run_project(&dir, &reg, &opts)?;
    print_report(&dir, &summary, false)
}

fn cmd_report(rest: &[String]) -> Result<(), String> {
    let a = parse(rest, &[])?;
    let dir = PathBuf::from(a.pos.first().ok_or("需要專案資料夾路徑")?);
    let runs: Vec<RunSummary> = read_json(&dir.join(RUNS_FILE)).map_err(|e| format!("{e}（還沒執行過？先 `bmcoach run`）"))?;
    let last = runs.last().ok_or("還沒有任何執行紀錄")?;
    print_report(&dir, last, a.flags.contains_key("json"))
}

fn print_report(dir: &Path, summary: &RunSummary, json: bool) -> Result<(), String> {
    let log = FindingLog::load(&dir.join(FINDINGS_FILE));
    let ranked = log.ranked();
    let stale: Vec<(&bm_core::finding::Finding, String)> =
        log.stale().into_iter().map(|f| (f, bm_core::report::stale_reason_zh(f, log.verified_run(&f.id), summary))).collect();
    if json {
        let st: Vec<serde_json::Value> = stale.iter().map(|(f, why)| serde_json::json!({ "finding": f, "reason_zh": why })).collect();
        let v = serde_json::json!({ "findings": ranked, "carried": log.carried_this_run(), "stale": st, "summary": summary });
        println!("{}", serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?);
    } else {
        let revs = log.revisions_this_run();
        print!("{}", render_zh(&ranked, &stale, &revs, summary));
        let carried = log.carried_this_run();
        if !carried.is_empty() {
            println!("\n這次沒選的功能（沿用上次的結果，沒有重新確認；要確認請用 bmcoach select 勾回來）：");
            for f in carried {
                println!("  · {}", f.title_zh);
            }
        }
    }
    Ok(())
}

fn warn(reg: &Registry) {
    for w in &reg.warnings {
        eprintln!("注意：{w}");
    }
}

fn cmd_demo(rest: &[String]) -> Result<(), String> {
    let a = parse(rest, &[])?;
    let root = PathBuf::from(a.pos.first().cloned().unwrap_or_else(|| "bmcoach-demo".into()));
    let reg = registry::discover();
    warn(&reg);
    let synth = reg.find("synth").ok_or("找不到 synth 外掛（示範資料產生器）")?;
    let project = root.join("project");
    if !project.join(bm_core::project::PROJECT_FILE).exists() {
        eprintln!("▶ 產生合成資料（16 次接球：有墊步、沒墊步、腳被擋住各幾次）…");
        std::fs::create_dir_all(&project).map_err(|e| format!("無法建立 {}：{e}", project.display()))?;
        projectops::make_demo_with(&project, synth, None, a.flags.contains_key("full"))?;
    } else {
        eprintln!("▶ 專案已存在，直接重新分析（可看到修正紀錄）");
    }
    let summary = run::run_project(&project, &reg, &RunOptions::default())?;
    eprintln!();
    print_report(&project, &summary, false)?;
    println!("\n專案資料夾：{}\n重跑：bmcoach run {}", project.display(), project.display());
    Ok(())
}

fn cmd_ui(rest: &[String]) -> Result<(), String> {
    let a = parse(rest, &["port"])?;
    let port = a.flags.get("port").map(|p| p.parse::<u16>().map_err(|_| format!("--port 要是數字：{p}"))).transpose()?;
    server::serve(port, !a.flags.contains_key("no-open"))
}

fn repo_of(a: &Args) -> Result<String, String> {
    match a.flags.get("repo") {
        Some(r) if r.ends_with(".json") || r.starts_with("http") => Ok(r.clone()),
        Some(r) => Ok(Path::new(r).join(bm_core::catalog::CATALOG_FILE).to_string_lossy().into_owned()),
        None => install::repo_location(&Home::resolve()).ok_or("沒有外掛庫：用 --repo 指定，或把 repo/ 放在主程式旁".into()),
    }
}

fn cmd_catalog(rest: &[String]) -> Result<(), String> {
    let a = parse(rest, &["repo"])?;
    let loc = repo_of(&a)?;
    let cat = install::load_catalog(&loc)?;
    let reg = registry::discover();
    println!("外掛庫：{loc}（{}）", cat.platform);
    for p in &cat.plugins {
        let mark = if p.status == PluginStatus::Planned {
            "規劃中".to_string()
        } else if let Some(i) = reg.find(&p.id).filter(|i| i.entry.is_some()) {
            format!("已安裝 {}", i.manifest.version)
        } else if p.required {
            "核心".into()
        } else if p.recommended {
            "建議".into()
        } else {
            "選用".into()
        };
        println!("  {:<16} {:<8} {:>7.1} KB  {}", p.id, mark, p.size() as f64 / 1024.0, p.title_zh);
    }
    Ok(())
}

fn cmd_install(rest: &[String]) -> Result<(), String> {
    let a = parse(rest, &["repo"])?;
    let loc = repo_of(&a)?;
    let cat = install::load_catalog(&loc)?;
    let home = Home::resolve();
    home.ensure()?;
    let wanted: Vec<String> = if a.pos.is_empty() { cat.plugins.iter().filter(|p| p.recommended).map(|p| p.id.clone()).collect() } else { a.pos.clone() };
    for w in &wanted {
        if cat.find(w).is_none() {
            return Err(format!("外掛庫裡沒有「{w}」"));
        }
    }
    let mut order: Vec<&bm_core::catalog::CatalogPlugin> = cat.install_order(&wanted);
    order.extend(cat.plugins.iter().filter(|p| p.status == PluginStatus::Planned && !p.files.is_empty()));
    println!("安裝到 {}", home.plugins().display());
    for p in order {
        print!("  {:<16} ", p.id);
        let r = install::install_one(p, &loc, &home.plugins(), None, &mut |_, _| {});
        match r {
            Ok(true) => println!("已安裝 {}", p.version),
            Ok(false) => println!("本來就裝好了"),
            Err(e) => println!("失敗：{e}"),
        }
    }
    Ok(())
}

fn cmd_template(rest: &[String]) -> Result<(), String> {
    let home = crate::home::Home::resolve();
    match rest.first().map(String::as_str) {
        Some("list") | None => {
            for t in crate::templates::list(&home) {
                println!("{}　{}（{} 項指標）{}", t.id, t.name_zh, t.metrics.len(), if t.traits_zh.is_empty() { String::new() } else { format!("　特點：{}", t.traits_zh.join("；")) });
            }
            Ok(())
        }
        Some("save") => {
            let name = rest.get(1).ok_or("需要範本名稱")?;
            let dirs = &rest[2..];
            if dirs.is_empty() {
                return Err("需要至少一個專案資料夾".into());
            }
            let ps: Vec<(String, std::path::PathBuf)> = dirs
                .iter()
                .map(|d| {
                    let p = std::path::PathBuf::from(d);
                    let n = projectops::load(&p).ok().and_then(|f| f.name).unwrap_or_else(|| d.clone());
                    (n, p)
                })
                .collect();
            let t = crate::templates::build(name, &ps, "player")?;
            let id = crate::templates::save(&home, &t)?;
            println!("已存成範本「{}」（編號 {id}，{} 項指標）", t.name_zh, t.metrics.len());
            for x in &t.traits_zh {
                println!("　特點：{x}");
            }
            Ok(())
        }
        Some("use") => {
            let dir = rest.get(1).ok_or("需要專案資料夾")?;
            let tid = rest.get(2).ok_or("需要範本編號（或 baseline）")?;
            let t = if tid == "baseline" { None } else { Some(crate::templates::get(&home, tid).ok_or(format!("找不到範本 {tid}（用 bmcoach template list 看編號）"))?) };
            crate::templates::apply(Path::new(dir), t.as_ref())?;
            println!("下次分析會跟「{}」比；重跑：bmcoach run {dir}", t.map(|t| t.name_zh).unwrap_or_else(|| "內建基準".into()));
            Ok(())
        }
        Some(other) => Err(format!("不認得的範本指令「{other}」（list／save／use）")),
    }
}

fn discipline_arg(s: &str) -> Result<Discipline, String> {
    Discipline::parse(s).ok_or(format!("不認得的項目「{s}」（男單、女單、男雙、女雙、混雙，或 ms ws md wd xd）"))
}

fn cmd_type(rest: &[String]) -> Result<(), String> {
    let dir = rest.first().ok_or("需要專案資料夾")?;
    let what = rest.get(1).ok_or("需要項目（男單、女單、男雙、女雙、混雙）或 off")?;
    let d = if what == "off" { None } else { Some(discipline_arg(what)?) };
    let changed = tactics::set_discipline(Path::new(dir), d)?;
    println!("{}", d.map(|d| format!("這個專案打的是{}", d.name_zh())).unwrap_or("已清掉項目".into()));
    if changed {
        println!("比較基準跟著換了；重跑：bmcoach run {dir}");
    }
    Ok(())
}

fn cmd_tactics(rest: &[String]) -> Result<(), String> {
    // 兩個參數都可以不給：項目認得出來就當項目，其他當專案資料夾
    let (mut d, mut dir) = (None, None);
    for a in rest {
        match Discipline::parse(a) {
            Some(x) if d.is_none() => d = Some(x),
            _ if dir.is_none() && Path::new(a).is_dir() => dir = Some(a),
            _ => return Err(format!("「{a}」不是項目（男單、女單、男雙、女雙、混雙），也不是專案資料夾")),
        }
    }
    let mut metrics = BTreeMap::new();
    if let Some(p) = dir {
        let pf = projectops::load(Path::new(p))?;
        d = d.or(pf.discipline);
        metrics = bm_core::plugin::read_json(&Path::new(p).join(crate::run::RUN_METRICS_FILE)).unwrap_or_default();
    }
    let lib = tactics::library();
    for d in d.map(|d| vec![d]).unwrap_or(Discipline::ALL.to_vec()) {
        let plan = tactics::plan(d, &metrics);
        println!("【{}】{} 個戰術{}", d.name_zh(), plan.items.len(), if plan.measured { "" } else { "（還沒有你的數字，照難度排）" });
        for u in &plan.unlock {
            println!("  先補「{}」（現在 {}）：能往前推 {} 個，例如 {}。{}", u.label_zh, u.value_zh, u.n, u.names_zh.join("、"), u.train_zh);
        }
        for (st, zh) in [(tactics::StageNow::Now, "現在就能練穩"), (tactics::StageNow::Next, "差一點"), (tactics::StageNow::Beyond, "超過目前能力，先知道差在哪")] {
            println!("  ── {zh}");
            for a in plan.items.iter().filter(|a| a.stage == st) {
                let t = lib.tactics.iter().find(|t| t.id == a.id).ok_or("戰術庫缺編號")?;
                let short: Vec<String> = a.checks.iter().filter(|c| c.state == tactics::CheckState::Short).map(|c| format!("{} {}，要 {}", c.label_zh, c.value_zh.as_deref().unwrap_or("—"), c.need_zh)).collect();
                println!("    {}：{}{}", t.name_zh, t.goal_zh, if short.is_empty() { String::new() } else { format!("（還差：{}）", short.join("；")) });
            }
        }
    }
    Ok(())
}

fn cmd_court(rest: &[String]) -> Result<(), String> {
    let dir = rest.first().ok_or("需要專案資料夾")?;
    if rest.get(1).map(String::as_str) == Some("off") {
        projectops::set_manual_court(Path::new(dir), None)?;
        println!("先不用手動角點（檔案保留）；重跑：bmcoach run {dir}");
        return Ok(());
    }
    if rest.len() != 5 {
        return Err("要四個角：近左 近右 遠右 遠左，每個寫成 x,y".into());
    }
    let mut c = [[0.0f64; 2]; 4];
    for (i, s) in rest[1..5].iter().enumerate() {
        let (x, y) = s.split_once(',').ok_or(format!("「{s}」要寫成 x,y"))?;
        c[i] = [x.trim().parse().map_err(|_| format!("「{s}」不是數字"))?, y.trim().parse().map_err(|_| format!("「{s}」不是數字"))?];
    }
    projectops::set_manual_court(Path::new(dir), Some(c))?;
    println!("已存手動角點；重跑：bmcoach run {dir}");
    Ok(())
}

fn cmd_select(rest: &[String]) -> Result<(), String> {
    let dir = rest.first().ok_or("需要專案資料夾")?;
    let list = rest.get(1).ok_or("要列出外掛編號（逗號分隔），或 all")?;
    if list == "all" {
        projectops::set_selection(Path::new(dir), None)?;
        println!("之後的分析跑全部功能；重跑：bmcoach run {dir}");
        return Ok(());
    }
    let ids: Vec<String> = list.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
    projectops::set_selection(Path::new(dir), Some(ids)).map_err(|e| format!("{e}（bmcoach plugins 可以列出已安裝的功能）"))?;
    println!("已存勾選（需要的前置步驟會自動帶入）；重跑：bmcoach run {dir}");
    Ok(())
}

fn cmd_progress(rest: &[String]) -> Result<(), String> {
    let home = crate::home::Home::resolve();
    // 有列專案資料夾就只看那些（例：介面以外建的專案），沒列就看介面裡全部的分析
    let v = if rest.is_empty() { crate::progress::progress(&home) } else { crate::progress::progress_of(&rest.iter().map(std::path::PathBuf::from).collect::<Vec<_>>()) };
    let series = v["series"].as_array().cloned().unwrap_or_default();
    if series.is_empty() {
        println!("還沒有可以追蹤的數字（先分析幾次）");
        return Ok(());
    }
    println!("進步曲線（{} 個專案）", v["n_projects"]);
    for s in &series {
        let scale = s["scale"].as_f64().unwrap_or(1.0);
        let unit = s["unit"].as_str().unwrap_or("");
        let digits = s["digits"].as_u64().unwrap_or(2) as usize;
        let pts: Vec<String> = s["points"].as_array().map(|a| a.iter().map(|p| format!("{:.*}{unit}", digits, p["value"].as_f64().unwrap_or(0.0) * scale)).collect()).unwrap_or_default();
        let trend = match s["trend"].as_str() {
            Some("better") => "　↑ 進步",
            Some("worse") => "　↓ 退步",
            _ => "",
        };
        println!("・{}：{}{trend}", s["label_zh"].as_str().unwrap_or(""), pts.join(" → "));
    }
    let pr = v["practice"].as_array().cloned().unwrap_or_default();
    if !pr.is_empty() {
        println!("\n這週練習（來自「{}」）", pr[0]["project_name"].as_str().unwrap_or(""));
        for p in pr {
            println!("・{}：{}", p["title_zh"].as_str().unwrap_or(""), p["practice_zh"].as_str().unwrap_or(""));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_flag_given_twice_is_an_error_not_a_silent_overwrite() {
        let raw: Vec<String> = ["--video", "a.mp4", "--video", "b.mp4"].iter().map(|s| s.to_string()).collect();
        assert!(super::parse(&raw, &["video"]).is_err_and(|e| e.contains("兩次")));
        let ok: Vec<String> = ["--video", "a.mp4", "x"].iter().map(|s| s.to_string()).collect();
        assert!(super::parse(&ok, &["video"]).is_ok());
    }
}
