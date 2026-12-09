//! 播放列表下载：把剧集下载到本地，按「剧名」建文件夹保存。
//!
//! 下载队列（全局单 worker，串行执行）：
//! - 多次点击 / 多入口同时发起下载只会入队，不会并发写同一目录（避免漏集、状态互相覆盖）；
//! - 每集失败自动重试，重试仍失败会记录在对应集上（不再静默跳过），可在「我的 → 下载管理」重试；
//! - 任务与每集状态落盘（应用数据目录/downloads.json），重启后仍能查看进度与失败信息。
//!
//! 每集下载 m3u8 → 解析分片 → 逐片下载（按需 AES-128-CBC 解密）→ 合并为单个 .mp4。
//! 桌面端用 tauri-plugin-dialog（前端调用）选目录；安卓端直接写外置存储公共目录。

use crate::api::Api;
use crate::net::fetch_bytes;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager as TauriManager};

const CANCELED: &str = "已取消";
/// 单集每次下载（自动或手动重试）最多尝试的次数（每次失败会重新拉播放列表和全部分片）。
const MAX_ATTEMPTS: u32 = 5;

fn now_ts() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/* ───────────────────────── 任务模型 ───────────────────────── */

#[derive(Clone, Serialize, Deserialize)]
pub struct EpisodeState {
    pub ep: u32,
    /// pending | downloading | done | failed
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub segments: u32,
    #[serde(default)]
    pub segments_total: u32,
    /// 累计失败重试次数（自动 + 手动），用于下载管理页展示
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub error: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct DownloadTask {
    pub id: u64,
    pub video_id: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub folder: String,
    /// queued | downloading | paused | done | error
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub episodes: Vec<EpisodeState>,
    #[serde(default)]
    pub current_ep: u32,
    #[serde(default)]
    pub segment: u32,
    #[serde(default)]
    pub segment_total: u32,
    #[serde(default)]
    pub error: String,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
}

struct DownloadQueue {
    tasks: Vec<DownloadTask>,
    next_id: u64,
    /// 正在执行的任务 id
    running: Option<u64>,
    /// 请求暂停当前任务
    cancel: bool,
    /// worker 是否已启动（保证同一时间只有一个队列消费者）
    worker: bool,
}

static MANAGER: Lazy<Mutex<DownloadQueue>> = Lazy::new(|| {
    Mutex::new(DownloadQueue {
        tasks: Vec::new(),
        next_id: 1,
        running: None,
        cancel: false,
        worker: false,
    })
});

/// 任务状态落盘位置（应用数据目录/downloads.json），由 [`bind`] 在启动时绑定。
static STATE_FILE: Lazy<RwLock<Option<PathBuf>>> = Lazy::new(|| RwLock::new(None));

fn lock() -> std::sync::MutexGuard<'static, DownloadQueue> {
    MANAGER.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit_tasks(app: &AppHandle) {
    let tasks = lock().tasks.clone();
    let _ = app.emit("download://tasks", json!({ "tasks": tasks }));
}

fn persist() {
    let path = STATE_FILE.read().ok().and_then(|p| p.clone());
    let Some(path) = path else { return };
    let tasks = lock().tasks.clone();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(&json!({ "tasks": tasks })) {
        let _ = std::fs::write(&path, text);
    }
}

/// 启动时读回任务列表：上次未跑完的任务统一转为「已暂停」，由用户在下载管理页手动继续。
pub fn bind(app: &AppHandle) {
    let path = app.path().app_data_dir().ok().map(|d| d.join("downloads.json"));
    if let Some(p) = &path {
        if let Ok(text) = std::fs::read_to_string(p) {
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                let tasks: Vec<DownloadTask> = serde_json::from_value(
                    v.get("tasks").cloned().unwrap_or_else(|| json!([])),
                )
                .unwrap_or_default();
                let now = now_ts();
                let mut restored = Vec::with_capacity(tasks.len());
                for mut t in tasks {
                    if t.status == "downloading" || t.status == "queued" {
                        t.status = "paused".into();
                    }
                    for e in &mut t.episodes {
                        if e.status == "downloading" {
                            e.status = "pending".into();
                            e.segments = 0;
                        }
                    }
                    // 始终按集数升序保存，队列按顺序逐集下载
                    t.episodes.sort_by_key(|e| e.ep);
                    t.current_ep = 0;
                    t.segment = 0;
                    t.segment_total = 0;
                    t.updated_at = now;
                    restored.push(t);
                }
                let max_id = restored.iter().map(|t| t.id).max().unwrap_or(0);
                let mut m = lock();
                m.next_id = max_id + 1;
                m.tasks = restored;
            }
        }
    }
    if let Ok(mut cur) = STATE_FILE.write() {
        *cur = path;
    }
    persist();
}

/* ───────────────────────── 目录配置 ───────────────────────── */

static DOWNLOAD_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// 默认下载目录：桌面端用「文档/HGhub」，安卓端用外置存储公共目录。
#[allow(unused_variables)]
fn default_dir(app: &AppHandle) -> PathBuf {
    #[cfg(target_os = "android")]
    {
        let home = std::env::var("EXTERNAL_STORAGE").unwrap_or_else(|_| "/storage/emulated/0".into());
        PathBuf::from(home).join("HGhub")
    }
    #[cfg(not(target_os = "android"))]
    {
        app.path()
            .document_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("HGhub")
    }
}

fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    // 注意返回的是配置文件路径，不能直接用 app_data_dir（那是目录，写入会失败）
    app.path()
        .app_data_dir()
        .map(|dir| dir.join("download_dir.json"))
        .map_err(|e| e.to_string())
}

/// 读下载目录配置（不存在则用默认值并落盘）。
fn get_dir(app: &AppHandle) -> PathBuf {
    if let Some(d) = DOWNLOAD_DIR.lock().unwrap().clone() {
        return d;
    }
    // 优先恢复上次保存的目录；配置损坏或不可读时回退默认目录
    let saved = config_path(app)
        .ok()
        .and_then(|cfg| std::fs::read_to_string(cfg).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| v.get("dir").and_then(|d| d.as_str()).map(PathBuf::from));
    let d = saved.unwrap_or_else(|| default_dir(app));
    let _ = save_dir(app, &d);
    d
}

fn save_dir(app: &AppHandle, path: &Path) -> Result<(), String> {
    // 立即创建目标目录，提前暴露路径不可写的问题（安卓公共目录需「所有文件访问」权限）
    create_folder(path)?;
    // 配置落盘失败不影响本次设置（下次启动回退默认目录），避免因配置目录异常导致设置失败
    if let Ok(cfg) = config_path(app) {
        if let Some(parent) = cfg.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&cfg, serde_json::to_string(&json!({ "dir": path.to_string_lossy() })).unwrap_or_default());
    }
    *DOWNLOAD_DIR.lock().unwrap() = Some(path.to_path_buf());
    Ok(())
}

fn create_folder(folder: &Path) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| {
        #[cfg(target_os = "android")]
        {
            format!("创建下载目录失败：{e}。请到系统设置 → 应用 → HGhub → 授予「所有文件访问」权限后重试")
        }
        #[cfg(not(target_os = "android"))]
        {
            format!("创建下载目录失败：{e}")
        }
    })
}

/// 清理剧名中不适合做文件夹名/文件名的字符。
fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect::<String>()
        .trim()
        .to_string()
}

/// 扫描目录下已经下载完成的集数（用于跳过重复下载）。
fn scan_done(folder: &Path, title: &str) -> Vec<u32> {
    let prefix = format!("{}_第", sanitize(title));
    let mut done = Vec::new();
    let Ok(entries) = std::fs::read_dir(folder) else {
        return done;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if let Some(rest) = name.strip_prefix(&prefix) {
            if let Some(ep) = rest.strip_suffix("集.mp4").and_then(|n| n.parse::<u32>().ok()) {
                done.push(ep);
            }
        }
    }
    done.sort_unstable();
    done.dedup();
    done
}

/* ───────────────────────── m3u8 解析 ───────────────────────── */

struct SegmentInfo {
    url: String,
    seq: u64,
}

struct PlaylistData {
    segments: Vec<SegmentInfo>,
    key: Option<Vec<u8>>,
    iv: Option<[u8; 16]>,
    init_url: Option<String>,
}

fn absolutize(base: &str, target: &str) -> String {
    if target.starts_with("http://") || target.starts_with("https://") {
        return target.to_string();
    }
    if let Ok(b) = url::Url::parse(base) {
        if let Ok(j) = b.join(target) {
            return j.to_string();
        }
    }
    target.to_string()
}

fn parse_hex_iv(s: &str) -> Option<[u8; 16]> {
    let s = s.trim_start_matches("0x").trim_start_matches("0X");
    if s.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

async fn fetch_playlist(url: &str) -> Result<PlaylistData, String> {
    let (_, bytes) = fetch_bytes(url).await?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "播放列表不是 UTF-8")?;

    let mut segments = Vec::new();
    let mut key_url: Option<String> = None;
    let mut iv_hex: Option<String> = None;
    let mut init_url: Option<String> = None;
    let mut seq: u64 = 0;

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("#EXT-X-KEY:") {
            let attrs = &line["#EXT-X-KEY:".len()..];
            for attr in attrs.split(',') {
                let attr = attr.trim();
                if let Some(v) = attr.strip_prefix("URI=") {
                    let v = v.trim().trim_matches('"');
                    key_url = Some(absolutize(url, v));
                } else if let Some(v) = attr.strip_prefix("IV=") {
                    iv_hex = Some(v.trim().to_string());
                }
            }
        } else if line.starts_with("#EXT-X-MAP:") {
            let attrs = &line["#EXT-X-MAP:".len()..];
            for attr in attrs.split(',') {
                let attr = attr.trim();
                if let Some(v) = attr.strip_prefix("URI=") {
                    let v = v.trim().trim_matches('"');
                    init_url = Some(absolutize(url, v));
                }
            }
        } else if !line.starts_with('#') {
            segments.push(SegmentInfo {
                url: absolutize(url, line),
                seq,
            });
            seq += 1;
        }
    }

    let key = if let Some(kurl) = key_url {
        let (_, kbytes) = fetch_bytes(&kurl).await?;
        Some(kbytes)
    } else {
        None
    };

    let iv = if let Some(h) = &iv_hex {
        parse_hex_iv(h)
    } else {
        None
    };

    Ok(PlaylistData {
        segments,
        key,
        iv,
        init_url,
    })
}

/* ───────────────────────── AES-128-CBC 解密分片 ───────────────────────── */

fn aes128_cbc_decrypt(key: &[u8], iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    use aes::cipher::{BlockDecrypt, KeyInit};
    let cipher = aes::Aes128::new_from_slice(key).expect("AES key");
    let mut prev = [0u8; 16];
    prev.copy_from_slice(iv);
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(16) {
        if chunk.len() < 16 {
            break;
        }
        let mut block = [0u8; 16];
        block.copy_from_slice(chunk);
        cipher.decrypt_block((&mut block).into());
        for i in 0..16 {
            out.push(block[i] ^ prev[i]);
        }
        prev.copy_from_slice(chunk);
    }
    if out.last().is_some_and(|&b| b > 0 && b <= 16) {
        let pad = *out.last().unwrap() as usize;
        if out.len() >= pad && out[out.len() - pad..].iter().all(|&b| b as usize == pad) {
            out.truncate(out.len() - pad);
        }
    }
    out
}

fn seq_iv(seq: u64) -> [u8; 16] {
    let mut iv = [0u8; 16];
    iv[8..].copy_from_slice(&seq.to_be_bytes());
    iv
}

/* ───────────────────────── 队列与进度 ───────────────────────── */

struct Job {
    id: u64,
    video_id: i64,
    title: String,
    folder: PathBuf,
}

enum NextEpisode {
    Episode(u32),
    Done,
    Canceled,
    Removed,
}

fn cancel_requested(task_id: u64) -> bool {
    let m = lock();
    m.running == Some(task_id) && m.cancel
}

fn set_task_error(task_id: u64, msg: String) {
    let mut m = lock();
    if let Some(t) = m.tasks.iter_mut().find(|t| t.id == task_id) {
        t.error = msg;
        t.updated_at = now_ts();
    }
}

/// 记录一次失败：累计该集的重试次数，并把最近错误写到任务和该集上。返回累计次数。
fn record_failure(task_id: u64, ep: u32, msg: String) -> u32 {
    let mut m = lock();
    let mut attempts = 0;
    if let Some(t) = m.tasks.iter_mut().find(|t| t.id == task_id) {
        if let Some(e) = t.episodes.iter_mut().find(|e| e.ep == ep) {
            e.attempts = e.attempts.saturating_add(1);
            attempts = e.attempts;
            e.error = msg.clone();
        }
        t.error = msg;
        t.updated_at = now_ts();
    }
    attempts
}

fn mark_episode(task_id: u64, ep: u32, status: &str, error: &str) {
    let mut m = lock();
    if let Some(t) = m.tasks.iter_mut().find(|t| t.id == task_id) {
        if let Some(e) = t.episodes.iter_mut().find(|e| e.ep == ep) {
            e.status = status.into();
            e.error = error.into();
            if status == "done" {
                e.segments = e.segments_total;
            }
        }
        if status == "done" {
            t.error.clear();
        }
        t.updated_at = now_ts();
    }
}

fn report_progress(app: &AppHandle, task_id: u64, ep: u32, segment: u32, total: u32) {
    {
        let mut m = lock();
        if let Some(t) = m.tasks.iter_mut().find(|t| t.id == task_id) {
            t.current_ep = ep;
            t.segment = segment;
            t.segment_total = total;
            if let Some(e) = t.episodes.iter_mut().find(|e| e.ep == ep) {
                e.segments = segment;
                e.segments_total = total;
            }
            t.updated_at = now_ts();
        }
    }
    emit_tasks(app);
}

fn next_episode(task_id: u64) -> NextEpisode {
    let mut m = lock();
    let canceled = m.cancel;
    let Some(t) = m.tasks.iter_mut().find(|t| t.id == task_id) else {
        return NextEpisode::Removed;
    };
    if canceled {
        return NextEpisode::Canceled;
    }
    let Some(ep) = t.episodes.iter_mut().find(|e| e.status == "pending") else {
        return NextEpisode::Done;
    };
    ep.status = "downloading".into();
    ep.error.clear();
    ep.segments = 0;
    ep.segments_total = 0;
    t.current_ep = ep.ep;
    t.segment = 0;
    t.segment_total = 0;
    t.updated_at = now_ts();
    NextEpisode::Episode(ep.ep)
}

fn ensure_worker(app: &AppHandle) {
    let start = {
        let mut m = lock();
        if m.worker {
            false
        } else {
            m.worker = true;
            true
        }
    };
    if start {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { run_worker(app).await });
    }
}

/// 队列消费者：同一时间只处理一个任务；任务内的集数按顺序下载。
async fn run_worker(app: AppHandle) {
    loop {
        // 取队首任务
        let job = {
            let mut m = lock();
            let Some(t) = m.tasks.iter_mut().find(|t| t.status == "queued") else {
                m.worker = false;
                break;
            };
            t.status = "downloading".into();
            t.error.clear();
            t.current_ep = 0;
            t.segment = 0;
            t.segment_total = 0;
            t.updated_at = now_ts();
            let job = Job {
                id: t.id,
                video_id: t.video_id,
                title: t.title.clone(),
                folder: PathBuf::from(&t.folder),
            };
            m.running = Some(job.id);
            m.cancel = false;
            job
        };
        persist();
        emit_tasks(&app);

        if let Err(err) = create_folder(&job.folder) {
            {
                let mut m = lock();
                if let Some(t) = m.tasks.iter_mut().find(|t| t.id == job.id) {
                    for ep in t.episodes.iter_mut().filter(|e| e.status == "pending") {
                        ep.status = "failed".into();
                        ep.error = err.clone();
                    }
                    t.status = "error".into();
                    t.error = err.clone();
                    t.updated_at = now_ts();
                }
                m.running = None;
                m.cancel = false;
            }
            persist();
            emit_tasks(&app);
            continue;
        }

        let mut canceled = false;
        loop {
            match next_episode(job.id) {
                NextEpisode::Episode(ep) => {
                    persist();
                    emit_tasks(&app);
                    let result = download_episode_with_retry(&app, job.id, job.video_id, ep, &job.title, &job.folder).await;
                    match result {
                        Ok(()) => {
                            mark_episode(job.id, ep, "done", "");
                            persist();
                            emit_tasks(&app);
                        }
                        Err(e) if e == CANCELED => {
                            mark_episode(job.id, ep, "pending", "");
                            canceled = true;
                            break;
                        }
                        Err(e) => {
                            mark_episode(job.id, ep, "failed", &e);
                            persist();
                            emit_tasks(&app);
                        }
                    }
                }
                NextEpisode::Done => break,
                NextEpisode::Canceled | NextEpisode::Removed => {
                    canceled = true;
                    break;
                }
            }
        }

        {
            let mut m = lock();
            m.running = None;
            m.cancel = false;
            if let Some(t) = m.tasks.iter_mut().find(|t| t.id == job.id) {
                if canceled {
                    if t.status == "downloading" {
                        t.status = "paused".into();
                    }
                } else {
                    let failed = t.episodes.iter().filter(|e| e.status == "failed").count();
                    // 收尾瞬间可能有新集数被合并进任务，仍有 pending 就继续排队执行，不能标成完成
                    let pending = t.episodes.iter().any(|e| e.status == "pending");
                    if failed > 0 {
                        t.status = "error".into();
                        t.error = format!("{failed} 集下载失败，可点「重试」继续");
                    } else if pending {
                        t.status = "queued".into();
                    } else {
                        t.status = "done".into();
                        t.error.clear();
                    }
                }
                t.current_ep = 0;
                t.segment = 0;
                t.segment_total = 0;
                t.updated_at = now_ts();
            }
        }
        persist();
        emit_tasks(&app);
    }
}

/* ───────────────────────── 下载一集 ───────────────────────── */

async fn download_episode_with_retry(
    app: &AppHandle,
    task_id: u64,
    video_id: i64,
    ep: u32,
    title: &str,
    folder: &Path,
) -> Result<(), String> {
    let mut last = String::from("下载失败");
    for attempt in 1..=MAX_ATTEMPTS {
        if cancel_requested(task_id) {
            return Err(CANCELED.into());
        }
        match download_episode(app, task_id, video_id, ep, title, folder).await {
            Ok(()) => return Ok(()),
            Err(e) if e == CANCELED => return Err(e),
            Err(e) => {
                let attempts = record_failure(task_id, ep, e.clone());
                last = e;
                if attempt < MAX_ATTEMPTS {
                    set_task_error(
                        task_id,
                        format!("第 {ep} 集下载失败（累计重试 {attempts} 次），正在自动重试（{attempt}/{MAX_ATTEMPTS}）"),
                    );
                    emit_tasks(app);
                    tokio::time::sleep(std::time::Duration::from_millis(700 * attempt as u64)).await;
                }
            }
        }
    }
    Err(last)
}

async fn download_episode(
    app: &AppHandle,
    task_id: u64,
    video_id: i64,
    ep: u32,
    title: &str,
    folder: &Path,
) -> Result<(), String> {
    // 与播放共用同一套取地址逻辑（新接口的 streams 字段会回填到 video_url）
    let state = app.state::<Api>();
    let play = crate::api::play_info(state.inner(), video_id, ep).await?;

    let video_url = play
        .get("video_url")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "暂无播放地址".to_string())?;

    let pl = fetch_playlist(video_url).await?;
    if pl.segments.is_empty() {
        return Err("播放列表没有分片".into());
    }

    // 文件名与目录都使用清洗后的剧名，避免标题里的 / : 等字符导致写盘失败
    let safe_title = sanitize(title);
    let file_name = format!("{safe_title}_第{ep}集.mp4");
    let file_path = folder.join(&file_name);
    let tmp_path = folder.join(format!(".{file_name}.tmp"));

    // fMP4 的 init segment 先取完再建临时文件，避免失败时留下垃圾文件
    let init_bytes = match pl.init_url.as_deref() {
        Some(url) => Some(fetch_bytes(url).await?.1),
        None => None,
    };

    let total = pl.segments.len() as u32;
    report_progress(app, task_id, ep, 0, total);

    let mut file = std::fs::File::create(&tmp_path).map_err(|e| e.to_string())?;
    if let Some(bytes) = init_bytes {
        if let Err(e) = std::io::Write::write_all(&mut file, &bytes) {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e.to_string());
        }
    }

    let outcome: Result<(), String> = async {
        // 分片并发下载：串行逐片是整集下载慢的主因，这里开 8 路并发、按播放顺序落盘
        const MAX_CONCURRENCY: usize = 8;
        let mut pending: std::collections::HashMap<usize, Vec<u8>> = std::collections::HashMap::new();
        let mut tasks = tokio::task::JoinSet::new();
        let mut next_spawn = 0usize;
        let mut next_write = 0usize;
        let seg_total = pl.segments.len();

        while next_write < seg_total {
            if cancel_requested(task_id) {
                tasks.abort_all();
                return Err(CANCELED.into());
            }

            // 补满并发窗口
            while next_spawn < seg_total && tasks.len() < MAX_CONCURRENCY {
                let seg = &pl.segments[next_spawn];
                let url = seg.url.clone();
                let seq = seg.seq;
                let key = pl.key.clone();
                let iv = pl.iv;
                let index = next_spawn;
                tasks.spawn(async move {
                    let (_, bytes) = fetch_bytes(&url).await?;
                    // AES-128-CBC 按分片独立解密，可安全并发
                    let data = if let Some(key) = key {
                        let iv = iv.unwrap_or_else(|| seq_iv(seq));
                        aes128_cbc_decrypt(&key, &iv, &bytes)
                    } else {
                        bytes
                    };
                    Ok::<(usize, Vec<u8>), String>((index, data))
                });
                next_spawn += 1;
            }

            // 等待任意分片完成；只有轮到顺序号时才写盘，保证输出文件顺序正确
            let Some(joined) = tasks.join_next().await else { break };
            let (index, data) = joined.map_err(|e| format!("分片下载失败：{e}"))??;
            pending.insert(index, data);
            while let Some(data) = pending.remove(&next_write) {
                std::io::Write::write_all(&mut file, &data).map_err(|e| e.to_string())?;
                next_write += 1;

                // 进度事件按批上报，避免每个分片都推整份任务列表
                if next_write == seg_total || next_write % 8 == 0 {
                    report_progress(app, task_id, ep, next_write as u32, total);
                }
            }
        }
        report_progress(app, task_id, ep, total, total);
        Ok(())
    }
    .await;

    drop(file);
    if let Err(e) = outcome {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    std::fs::rename(&tmp_path, &file_path).map_err(|e| e.to_string())?;
    Ok(())
}

/* ───────────────────────── Tauri 命令 ───────────────────────── */

#[tauri::command]
pub async fn download_dir_get(app: AppHandle) -> Result<Value, String> {
    let dir = get_dir(&app);
    Ok(json!({
        "dir": dir.to_string_lossy(),
        "default": default_dir(&app).to_string_lossy(),
    }))
}

#[tauri::command]
pub async fn download_dir_set(app: AppHandle, dir: String) -> Result<String, String> {
    let path = PathBuf::from(&dir);
    save_dir(&app, &path)?;
    Ok(path.to_string_lossy().to_string())
}

/// 查询某部剧已经下载完成的集数（扫描「剧名」目录下的 mp4 文件）。
/// 下载面板据此把已下载的集数置灰，避免重复下载。
#[tauri::command]
pub async fn download_done_episodes(app: AppHandle, title: String) -> Result<Vec<u32>, String> {
    let dir = get_dir(&app).join(sanitize(&title));
    Ok(scan_done(&dir, &title))
}

/// 检查安卓端是否有写入下载目录的权限（桌面端恒为 true）。
#[tauri::command]
pub async fn download_permission_check(app: AppHandle) -> Result<bool, String> {
    use tauri_plugin_android_storage::StoragePermissionExt;
    app.storage_permission().check()
}

/// 触发安卓端授权流程：首次下载前调用（Android 11+ 跳系统设置页）。
#[tauri::command]
pub async fn download_permission_request(app: AppHandle) -> Result<(), String> {
    use tauri_plugin_android_storage::StoragePermissionExt;
    app.storage_permission().request()
}

/// 下载任务列表（下载管理页 / 全局进度都用它）。
#[tauri::command]
pub async fn download_list() -> Result<Value, String> {
    Ok(json!({ "tasks": lock().tasks.clone() }))
}

/// 发起下载：入队而不是直接阻塞执行。同一部剧重复发起会合并集数，不会产生并发任务。
#[tauri::command]
pub async fn download_series(
    app: AppHandle,
    video_id: i64,
    title: String,
    episodes: Vec<u32>,
) -> Result<Value, String> {
    let mut wanted: Vec<u32> = episodes.into_iter().filter(|ep| *ep > 0).collect();
    wanted.sort_unstable();
    wanted.dedup();
    if wanted.is_empty() {
        return Err("请选择要下载的集数".into());
    }

    let dir = get_dir(&app);
    let folder = dir.join(sanitize(&title));
    // 安卓端写公共存储依赖「所有文件访问」权限，失败时给出可操作的提示
    create_folder(&folder)?;

    // 磁盘上已经完整的集数直接跳过，避免重复下载
    let done_on_disk: std::collections::HashSet<u32> = scan_done(&folder, &title).into_iter().collect();
    let pending: Vec<u32> = wanted.into_iter().filter(|ep| !done_on_disk.contains(ep)).collect();
    if pending.is_empty() {
        return Ok(json!({ "id": Value::Null, "already": true }));
    }

    let id = {
        let mut m = lock();
        let existing = m
            .tasks
            .iter_mut()
            .find(|t| t.video_id == video_id && t.title == title);
        match existing {
            Some(t) => {
                t.folder = folder.to_string_lossy().to_string();
                for ep in pending {
                    match t.episodes.iter_mut().find(|e| e.ep == ep) {
                        // 正在下载的集数不打断；已完成的不重复加
                        Some(e) if e.status != "downloading" && e.status != "done" => {
                            e.status = "pending".into();
                            e.error.clear();
                            e.segments = 0;
                            e.segments_total = 0;
                        }
                        Some(_) => {}
                        None => t.episodes.push(EpisodeState {
                            ep,
                            status: "pending".into(),
                            segments: 0,
                            segments_total: 0,
                            attempts: 0,
                            error: String::new(),
                        }),
                    }
                }
                t.episodes.sort_by_key(|e| e.ep);
                if t.status != "downloading" {
                    t.status = "queued".into();
                }
                t.error.clear();
                t.updated_at = now_ts();
                t.id
            }
            None => {
                let id = m.next_id;
                m.next_id += 1;
                let now = now_ts();
                m.tasks.push(DownloadTask {
                    id,
                    video_id,
                    title: title.clone(),
                    folder: folder.to_string_lossy().to_string(),
                    status: "queued".into(),
                    episodes: pending
                        .into_iter()
                        .map(|ep| EpisodeState {
                            ep,
                            status: "pending".into(),
                            segments: 0,
                            segments_total: 0,
                            attempts: 0,
                            error: String::new(),
                        })
                        .collect(),
                    current_ep: 0,
                    segment: 0,
                    segment_total: 0,
                    error: String::new(),
                    created_at: now,
                    updated_at: now,
                });
                id
            }
        }
    };

    persist();
    emit_tasks(&app);
    ensure_worker(&app);
    Ok(json!({ "id": id }))
}

/// 兼容旧调用：暂停当前正在下载的任务。
#[tauri::command]
pub async fn download_cancel() -> Result<(), String> {
    let running = lock().running;
    if let Some(id) = running {
        let mut m = lock();
        if m.running == Some(id) {
            m.cancel = true;
        }
    }
    Ok(())
}

/// 暂停任务：运行中的会在当前分片写完后停下，排队中的直接变暂停。
#[tauri::command]
pub async fn download_task_pause(app: AppHandle, task_id: u64) -> Result<(), String> {
    {
        let mut m = lock();
        if m.running == Some(task_id) {
            m.cancel = true;
        } else if let Some(t) = m.tasks.iter_mut().find(|t| t.id == task_id) {
            if t.status == "queued" {
                t.status = "paused".into();
                t.updated_at = now_ts();
            }
        }
    }
    persist();
    emit_tasks(&app);
    Ok(())
}

/// 继续 / 重试任务：未完成（含失败）的集数重新排队。
#[tauri::command]
pub async fn download_task_resume(app: AppHandle, task_id: u64) -> Result<(), String> {
    {
        let mut m = lock();
        let Some(t) = m.tasks.iter_mut().find(|t| t.id == task_id) else {
            return Err("任务不存在".into());
        };
        if t.status != "downloading" {
            for e in &mut t.episodes {
                if e.status == "failed" || e.status == "downloading" {
                    e.status = "pending".into();
                    e.error.clear();
                    e.segments = 0;
                }
            }
            if !t.episodes.iter().any(|e| e.status == "pending") {
                return Err("该任务没有待下载的集数".into());
            }
            t.status = "queued".into();
            t.error.clear();
            t.updated_at = now_ts();
        }
    }
    persist();
    emit_tasks(&app);
    ensure_worker(&app);
    Ok(())
}

/// 删除任务记录（不动已下载的文件）；运行中的会先停止。
#[tauri::command]
pub async fn download_task_remove(app: AppHandle, task_id: u64) -> Result<(), String> {
    {
        let mut m = lock();
        if m.running == Some(task_id) {
            m.cancel = true;
        }
        m.tasks.retain(|t| t.id != task_id);
    }
    persist();
    emit_tasks(&app);
    ensure_worker(&app);
    Ok(())
}

/// 单集重试：把指定集重新放回队列（保留历史重试次数），其余集数状态不变。
#[tauri::command]
pub async fn download_episode_retry(app: AppHandle, task_id: u64, ep: u32) -> Result<(), String> {
    {
        let mut m = lock();
        let Some(t) = m.tasks.iter_mut().find(|t| t.id == task_id) else {
            return Err("任务不存在".into());
        };
        let Some(e) = t.episodes.iter_mut().find(|e| e.ep == ep) else {
            return Err("该集不在任务中".into());
        };
        if e.status == "downloading" {
            return Err("该集正在下载中".into());
        }
        if e.status == "done" {
            return Err("该集已下载完成".into());
        }
        e.status = "pending".into();
        e.error.clear();
        e.segments = 0;
        e.segments_total = 0;
        if t.status != "downloading" {
            t.status = "queued".into();
        }
        t.error.clear();
        t.updated_at = now_ts();
    }
    persist();
    emit_tasks(&app);
    ensure_worker(&app);
    Ok(())
}
