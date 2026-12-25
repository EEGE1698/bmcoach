//! `bmcoach`：羽球 AI 教練主程式。
//!
//! 主程式很小：只讀外掛說明檔、依能力圖排程、彙整報告，內建一個本機網頁介面與安裝器。
//! 所有分析都在外掛（獨立執行檔）裡，用到才啟動；開啟時不載入任何外掛程式碼。
//!
//! 直接執行（不帶參數）＝開啟介面。

mod cli;
mod fingerprint;
mod home;
mod http;
mod inspect;
mod install;
mod jobs;
mod progress;
mod projectops;
mod registry;
mod run;
mod sandbox;
mod server;
mod tactics;
mod templates;

fn main() {
    std::process::exit(cli::main());
}
