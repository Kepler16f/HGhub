//! 播放列表下载：把剧集下载到本地，按「剧名」建文件夹保存。
//!
//! 下载队列（worker 池）：
//! - 同时下载**任务**数可调（1~5，默认 3）：每个 worker 同一时间只处理一个任务，
//!   任务内的集数按顺序下载；调大立即补 worker，调小不打断已在进行中的任务；
//! - 同一部剧重复发起只会合并集数，不会产生两个写同一目录的任务（避免漏集、状态互相覆盖）；
//! - 每集失败自动重试，重试仍失败会记录在对应集上（不再静默跳过），可在「我的 → 下载管理」重试；
//! - 任务与每集状态落盘（应用数据目录/downloads.json），重启后仍能查看进度与失败信息。
//!
//! 每集下载 m3u8 → 解析分片 → 逐片下载（按需 AES-128-CBC 解密）→ 合并为单个 .mp4。
//! 桌面端用 tauri-plugin-dialog（前端调用）选目录；安卓端直接写外置存储公共目录。
//!
//! # 为什么播放正常、下载却一直超时
//!
//! 1. 播放器一次只取 1~2 个分片，20 秒超时够用；下载并发拉取会把带宽摊薄，
//!    单个分片经常超过 20 秒 ⇒ 直接被判「请求超时」。这里给分片单独放宽超时，
//!    并用「自适应并发」代替固定 8 路：失败就降并发，稳定后再慢慢加回来。
//! 2. 上游的播放地址带时效签名（auth_key），并发重试一多、耗时一长就会 403/超时。
//!    单集内允许按**当前线路**重新走一遍取地址流程拿到新的元数据，再接着下载。
//! 3. 站点可能返回主播放列表（多码率），旧实现把子列表当分片下载，成品是坏文件。
//!    这里会先挑最高码率的子列表，再按分片清单下载。
//! 4. 用户切了观看线路后，旧线路的地址/节点已经不可用。下载任务记录线路代数，
//!    一旦发现线路变了就立刻放弃当前链路，按新线路重新解析（不计入失败次数）。

use crate::api::Api;
use crate::net::{base, base_generation, fetch_media};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager as TauriManager};

const CANCELED: &str = "已取消";
/// 内部信号：下载途中线路被切换，需要按新线路重新解析（不计入失败次数）。
const LINE_CHANGED: &str = "__line_changed__";
/// 单集最多尝试次数（每次失败都会重新拉播放地址与全部分片）。
const MAX_ATTEMPTS: u32 = 3;
/// 单个分片的内部重试次数（失败后由外层降低并发再试）。
const SEG_ATTEMPTS: usize = 2;
/// 单个分片超时：播放器只等 20 秒，下载必须放宽（并发会摊薄带宽）。
const SEG_TIMEOUT: Duration = Duration::from_secs(45);
/// 播放列表 / AES Key / init 段超时。
const PL_TIMEOUT: Duration = Duration::from_secs(25);
/// 自适应并发窗口：起始 / 上限（慢线路、代理限连接数时 8 路必然超时）。
const CONCURRENCY_START: usize = 3;
const CONCURRENCY_MAX: usize = 4;
/// 允许「下载到一半等重试」时分片缓存的最大领先量，避免内存无限增长。
const LOOKAHEAD_MAX: usize = 6;
/// 单集内允许重新获取下载元数据的次数（auth_key 过期 / CDN 换节点）。
const REFRESH_LIMIT: usize = 2;
/// 播放器地址提示的有效期（秒）：过期就重新走接口解析。
const HINT_TTL_SECS: u64 = 900;

fn now_ts() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 毫秒时间戳：用于下载速度采样（秒级精度不够区分短间隔）。
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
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
    /// 该集已写入的字节数（下载中实时更新；完成后即文件大小）
    #[serde(default)]
    pub bytes: u64,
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
    /// 最近一次解析下载地址所用的线路（origin），切换线路后会被刷新。
    #[serde(default)]
    pub line: String,
    /// 封面地址（来自视频详情，用于下载管理页展示缩略图）
    #[serde(default)]
    pub cover: String,
    /// 当前下载速度（字节/秒，仅下载中有意义）
    #[serde(default)]
    pub speed: u64,
    /// 速度采样：上次采样时的任务总字节与时间戳（毫秒），不落盘
    #[serde(skip)]
    pub sample_bytes: u64,
    #[serde(skip)]
    pub sample_at: u64,
    /// 播放器正在使用的地址：同一链路已验证可用，优先拿它下载。
    /// 带时效签名，只在本进程内有效，不落盘也不发给前端。
    #[serde(skip)]
    pub source_url: String,
    /// `source_url` 对应的集数（只对这一集有效）。
    #[serde(skip)]
    pub source_ep: u32,
    /// `source_url` 的记录时间，超过 [`HINT_TTL_SECS`] 视为过期。
    #[serde(skip)]
    pub source_at: u64,
}

/// 已下载剧集的播放元数据：与任务记录分开保存。
/// 即使任务记录被移除，本地文件仍能凭这里记录的 video_id / 标题 / 封面
/// 继续播放、打开播放页与检查新剧集。
#[derive(Clone, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub video_id: i64,
    pub title: String,
    #[serde(default)]
    pub cover: String,
    /// 剧集文件夹绝对路径（按目录去重）
    pub folder: String,
    #[serde(default)]
    pub updated_at: u64,
}

struct DownloadQueue {
    tasks: Vec<DownloadTask>,
    /// 下载库：所有下载过的剧集的播放元数据（移除任务记录不会删这里）
    library: Vec<LibraryEntry>,
    next_id: u64,
    /// 正在执行的任务 id（多任务并发，最多 `concurrency` 个）
    running: Vec<u64>,
    /// 已请求暂停的任务 id（每个任务独立，暂停一个不影响其它任务）
    cancel: Vec<u64>,
    /// 已启动的 worker 数量（每个 worker 同一时间只处理一个任务）
    workers: usize,
    /// 同时下载的任务数上限（1~5，默认 3）
    concurrency: usize,
}

static MANAGER: Lazy<Mutex<DownloadQueue>> = Lazy::new(|| {
    Mutex::new(DownloadQueue {
        tasks: Vec::new(),
        library: Vec::new(),
        next_id: 1,
        running: Vec::new(),
        cancel: Vec::new(),
        workers: 0,
        concurrency: TASK_CONCURRENCY_DEFAULT,
    })
});

/// 任务状态落盘位置（应用数据目录/downloads.json），由 [`bind`] 在启动时绑定。
static STATE_FILE: Lazy<RwLock<Option<PathBuf>>> = Lazy::new(|| RwLock::new(None));
/// 下载偏好（应用数据目录/download_settings.json）：同时下载任务数等。
static SETTINGS_FILE: Lazy<RwLock<Option<PathBuf>>> = Lazy::new(|| RwLock::new(None));

fn lock() -> std::sync::MutexGuard<'static, DownloadQueue> {
    MANAGER.lock().unwrap_or_else(|e| e.into_inner())
}

fn emit_tasks(app: &AppHandle) {
    let tasks = lock().tasks.clone();
    let _ = app.emit("download://tasks", json!({ "tasks": tasks }));
}

/// 落盘串行化：多 worker 并发收尾时会同时写 downloads.json，避免交错写入。
static PERSIST_GUARD: Mutex<()> = Mutex::new(());

fn persist() {
    let _guard = PERSIST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let path = STATE_FILE.read().ok().and_then(|p| p.clone());
    let Some(path) = path else { return };
    let (tasks, library) = {
        let m = lock();
        (m.tasks.clone(), m.library.clone())
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string(&json!({ "tasks": tasks, "library": library })) {
        let _ = std::fs::write(&path, text);
    }
}

/// 目录路径比较：统一分隔符、去掉末尾斜杠；Windows 下大小写不敏感。
fn same_folder(a: &str, b: &str) -> bool {
    let na = a.replace('\\', "/");
    let nb = b.replace('\\', "/");
    let na = na.trim_end_matches('/');
    let nb = nb.trim_end_matches('/');
    #[cfg(target_os = "windows")]
    {
        na.eq_ignore_ascii_case(nb)
    }
    #[cfg(not(target_os = "windows"))]
    {
        na == nb
    }
}

/// 写入 / 更新下载库里的播放元数据（按目录去重，空字段不覆盖旧值）。
fn upsert_library(m: &mut DownloadQueue, video_id: i64, title: &str, cover: &str, folder: &str) {
    if video_id <= 0 || folder.trim().is_empty() {
        return;
    }
    let now = now_ts();
    let title = title.trim();
    let cover = cover.trim();
    if let Some(e) = m.library.iter_mut().find(|e| same_folder(&e.folder, folder)) {
        e.video_id = video_id;
        if !title.is_empty() {
            e.title = title.to_string();
        }
        if !cover.is_empty() {
            e.cover = cover.to_string();
        }
        e.folder = folder.to_string();
        e.updated_at = now;
    } else {
        m.library.push(LibraryEntry {
            video_id,
            title: title.to_string(),
            cover: cover.to_string(),
            folder: folder.to_string(),
            updated_at: now,
        });
    }
}

/// 清理下载库里目录已经不存在的记录，返回是否有变更。
fn prune_library(m: &mut DownloadQueue) -> bool {
    let before = m.library.len();
    m.library.retain(|e| Path::new(&e.folder).is_dir());
    m.library.len() != before
}

/// 同时下载任务数的合法区间与默认值。
const TASK_CONCURRENCY_MIN: usize = 1;
const TASK_CONCURRENCY_MAX: usize = 5;
const TASK_CONCURRENCY_DEFAULT: usize = 3;

fn clamp_concurrency(value: usize) -> usize {
    value.clamp(TASK_CONCURRENCY_MIN, TASK_CONCURRENCY_MAX)
}

fn persist_settings() {
    let path = SETTINGS_FILE.read().ok().and_then(|p| p.clone());
    let Some(path) = path else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let concurrency = lock().concurrency;
    let _ = std::fs::write(
        &path,
        json!({ "concurrency": concurrency }).to_string(),
    );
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
                // 下载库：旧版本没有该字段时为空，下面会从任务记录自动补齐
                let library: Vec<LibraryEntry> = serde_json::from_value(
                    v.get("library").cloned().unwrap_or_else(|| json!([])),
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
                    t.speed = 0;
                    t.sample_at = 0;
                    t.sample_bytes = 0;
                    // 已完成集数以磁盘文件大小为准（旧版本记录没有 bytes 字段）
                    let folder = PathBuf::from(&t.folder);
                    let safe = sanitize(&t.title);
                    for e in &mut t.episodes {
                        if e.status == "done" {
                            if let Some(file) = find_episode_file(&folder, &safe, e.ep) {
                                if let Ok(meta) = std::fs::metadata(&file) {
                                    e.bytes = meta.len();
                                }
                            }
                        }
                    }
                    t.updated_at = now;
                    restored.push(t);
                }
                let max_id = restored.iter().map(|t| t.id).max().unwrap_or(0);
                let restored_for_lib = restored.clone();
                let mut m = lock();
                m.next_id = max_id + 1;
                m.tasks = restored;
                m.library = library;
                // 已有任务记录都写入下载库（升级后即使移除记录也能继续播放）
                for t in &restored_for_lib {
                    upsert_library(&mut m, t.video_id, &t.title, &t.cover, &t.folder);
                }
            }
        }
    }
    if let Ok(mut cur) = STATE_FILE.write() {
        *cur = path;
    }

    // 同时下载任务数：读回落盘值并夹到 1~5，配置损坏时用默认 3
    let settings = app
        .path()
        .app_data_dir()
        .ok()
        .map(|d| d.join("download_settings.json"));
    let concurrency = settings
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|v| v.get("concurrency").and_then(|c| c.as_u64()))
        .map(|n| clamp_concurrency(n as usize))
        .unwrap_or(TASK_CONCURRENCY_DEFAULT);
    {
        let mut m = lock();
        m.concurrency = concurrency;
        m.running.clear();
        m.cancel.clear();
        m.workers = 0;
    }
    if let Ok(mut cur) = SETTINGS_FILE.write() {
        *cur = settings;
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

/// 一个分片：URL、媒体序号（决定默认 IV）、以及它自己的 AES Key（支持密钥轮换）。
#[derive(Debug)]
struct SegmentInfo {
    url: String,
    seq: u64,
    key_url: Option<String>,
    iv: Option<[u8; 16]>,
}

#[derive(Debug)]
struct MediaPlaylist {
    segments: Vec<SegmentInfo>,
    key_urls: Vec<String>,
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

/// 解析 `KEY=VALUE,KEY="V,V"` 形式的属性表：引号内的逗号不是分隔符。
fn hls_attrs(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut quoted = false;
    for ch in raw.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                buf.push(ch);
            }
            ',' if !quoted => {
                push_attr(&mut out, &buf);
                buf.clear();
            }
            _ => buf.push(ch),
        }
    }
    push_attr(&mut out, &buf);
    out
}

fn push_attr(out: &mut Vec<(String, String)>, raw: &str) {
    if let Some((key, value)) = raw.split_once('=') {
        let key = key.trim().to_ascii_uppercase();
        if key.is_empty() {
            return;
        }
        out.push((key, value.trim().trim_matches('"').to_string()));
    }
}

fn attr(attrs: &[(String, String)], key: &str) -> Option<String> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
}

/// 主播放列表里的子列表：`#EXT-X-STREAM-INF` 后面那一行 URI。
fn parse_master_variants(base: &str, text: &str) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut pending: Option<u64> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let attrs = hls_attrs(rest);
            let bandwidth = attr(&attrs, "BANDWIDTH")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            pending = Some(bandwidth);
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if let Some(bandwidth) = pending.take() {
            out.push((absolutize(base, line), bandwidth));
        }
    }
    out
}

/// 解析媒体播放列表（分片清单）。`#EXT-X-KEY` 可能多次出现，逐片记录对应的密钥。
fn parse_media_playlist(base: &str, text: &str) -> Result<MediaPlaylist, String> {
    let body = text.trim_start_matches('\u{feff}');
    if !body.trim_start().starts_with("#EXTM3U") {
        return Err("播放列表响应不是 HLS（可能是防盗链或错误页）".into());
    }

    let mut segments: Vec<SegmentInfo> = Vec::new();
    let mut key_urls: Vec<String> = Vec::new();
    let mut init_url: Option<String> = None;
    let mut seq_base: u64 = 0;
    let mut current_key: Option<String> = None;
    let mut current_iv: Option<[u8; 16]> = None;

    for raw in body.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            seq_base = rest.trim().parse().unwrap_or(0);
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-KEY:") {
            let attrs = hls_attrs(rest);
            let method = attr(&attrs, "METHOD").unwrap_or_default().to_ascii_uppercase();
            let iv = attr(&attrs, "IV").and_then(|v| parse_hex_iv(&v));
            match method.as_str() {
                "" | "NONE" => {
                    current_key = None;
                    current_iv = None;
                }
                "AES-128" => {
                    let uri = attr(&attrs, "URI").ok_or("AES-128 缺少 KEY 地址")?;
                    current_key = Some(absolutize(base, &uri));
                    current_iv = iv;
                }
                other => {
                    return Err(format!("暂不支持 {other} 加密的播放列表"));
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            let attrs = hls_attrs(rest);
            if let Some(uri) = attr(&attrs, "URI") {
                init_url = Some(absolutize(base, &uri));
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        let key_url = current_key.clone();
        if let Some(k) = &key_url {
            if !key_urls.iter().any(|u| u == k) {
                key_urls.push(k.clone());
            }
        }
        segments.push(SegmentInfo {
            url: absolutize(base, line),
            seq: seq_base + segments.len() as u64,
            key_url,
            iv: current_iv,
        });
    }

    Ok(MediaPlaylist {
        segments,
        key_urls,
        init_url,
    })
}

async fn fetch_playlist_text(url: &str) -> Result<String, String> {
    let (_, bytes) = fetch_media(url, PL_TIMEOUT).await?;
    String::from_utf8(bytes).map_err(|_| "播放列表不是 UTF-8 文本".to_string())
}

/// 取分片清单：主列表先挑最高码率的子列表，再解析成分片。
async fn load_media_playlist(url: &str) -> Result<MediaPlaylist, String> {
    let mut current = url.to_string();
    let mut text = fetch_playlist_text(&current).await?;
    for _ in 0..2 {
        let variants = parse_master_variants(&current, &text);
        if variants.is_empty() {
            break;
        }
        let Some((next, _)) = variants.into_iter().max_by_key(|(_, bandwidth)| *bandwidth) else {
            break;
        };
        current = next;
        text = fetch_playlist_text(&current).await?;
    }
    parse_media_playlist(&current, &text)
}

/// 按 URL 去重拉取 AES Key（密钥轮换时一个清单可能有多个 Key）。
async fn load_keys(urls: &[String]) -> Result<HashMap<String, Vec<u8>>, String> {
    let mut out = HashMap::new();
    for url in urls {
        if out.contains_key(url) {
            continue;
        }
        let (_, bytes) = fetch_media(url, PL_TIMEOUT).await?;
        if bytes.len() != 16 {
            return Err(format!("AES Key 长度异常（{} 字节）", bytes.len()));
        }
        out.insert(url.clone(), bytes);
    }
    Ok(out)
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
    lock().cancel.contains(&task_id)
}

/// 当前正在执行的任务数（用于按并发数调整每个任务的分片窗口）。
fn active_task_count() -> usize {
    lock().running.len()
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
            if status == "done" || status == "pending" {
                // 完成时保留文件字节数；回到等待 / 失败时清零，避免进度与速度统计串账
                if status == "pending" {
                    e.bytes = 0;
                }
            }
        }
        if status == "done" {
            t.error.clear();
        }
        t.updated_at = now_ts();
    }
}

/// 记录本次下载实际使用的线路（切换线路后 UI 会显示新线路）。
fn set_task_line(app: &AppHandle, task_id: u64, line: &str) {
    let changed = {
        let mut m = lock();
        match m.tasks.iter_mut().find(|t| t.id == task_id) {
            Some(t) if t.line != line => {
                t.line = line.to_string();
                t.updated_at = now_ts();
                true
            }
            _ => false,
        }
    };
    if changed {
        emit_tasks(app);
    }
}

/// 播放器正在使用的地址（同一链路、已验证可用），只对记录时的那一集且未过期时生效。
fn hint_for(task_id: u64, ep: u32) -> Option<String> {
    let m = lock();
    let t = m.tasks.iter().find(|t| t.id == task_id)?;
    if t.source_ep != ep || t.source_url.is_empty() {
        return None;
    }
    if now_ts().saturating_sub(t.source_at) > HINT_TTL_SECS {
        return None;
    }
    Some(t.source_url.clone())
}

fn clear_hint(task_id: u64) {
    let mut m = lock();
    if let Some(t) = m.tasks.iter_mut().find(|t| t.id == task_id) {
        t.source_url.clear();
        t.source_ep = 0;
        t.source_at = 0;
    }
}

/// 任务总已下载字节：已完成集的文件大小 + 当前集已写入字节（当前集已完成时不重复计算）。
fn task_bytes(task: &DownloadTask) -> u64 {
    task.episodes
        .iter()
        .filter(|e| e.status == "done")
        .map(|e| e.bytes)
        .sum::<u64>()
        + task
            .episodes
            .iter()
            .find(|e| e.ep == task.current_ep && e.status != "done")
            .map(|e| e.bytes)
            .unwrap_or(0)
}

/// 用当前总字节与时间戳更新任务速度（字节/秒），间隔过短时沿用上次结果避免抖动。
fn update_speed(task: &mut DownloadTask, bytes: u64, now_ms: u64) {
    let prev_at = task.sample_at;
    let prev_bytes = task.sample_bytes;
    if prev_at == 0 {
        task.sample_at = now_ms;
        task.sample_bytes = bytes;
        return;
    }
    let elapsed = now_ms.saturating_sub(prev_at);
    if elapsed < 500 {
        return;
    }
    let delta = bytes.saturating_sub(prev_bytes);
    // 瞬时速度平滑：新值占 60%，避免分片批写导致跳变
    let instant = delta.saturating_mul(1000) / elapsed.max(1);
    task.speed = if task.speed == 0 {
        instant
    } else {
        (task.speed * 40 + instant * 60) / 100
    };
    task.sample_at = now_ms;
    task.sample_bytes = bytes;
}

/// 重置速度采样（任务开始 / 结束时调用）。
fn reset_speed(task: &mut DownloadTask) {
    task.speed = 0;
    task.sample_at = 0;
    task.sample_bytes = 0;
}

/// 同时更新分片进度、已写入字节数与速度采样（合并上报，避免双倍 emit_tasks）。
fn report_progress(app: &AppHandle, task_id: u64, ep: u32, segment: u32, total: u32, bytes: u64) {
    {
        let mut m = lock();
        if let Some(t) = m.tasks.iter_mut().find(|t| t.id == task_id) {
            t.current_ep = ep;
            t.segment = segment;
            t.segment_total = total;
            if let Some(e) = t.episodes.iter_mut().find(|e| e.ep == ep) {
                e.segments = segment;
                e.segments_total = total;
                e.bytes = bytes;
            }
            t.updated_at = now_ts();
            let total_bytes = task_bytes(t);
            update_speed(t, total_bytes, now_ms());
        }
    }
    emit_tasks(app);
}

fn next_episode(task_id: u64) -> NextEpisode {
    let mut m = lock();
    let canceled = m.cancel.contains(&task_id);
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
    ep.bytes = 0;
    t.current_ep = ep.ep;
    t.segment = 0;
    t.segment_total = 0;
    t.updated_at = now_ts();
    NextEpisode::Episode(ep.ep)
}

/// worker 占位：worker 结束时（含 panic）自动把并发计数还回去，避免「漏名额」导致后续任务没人接。
struct WorkerSlot;

impl Drop for WorkerSlot {
    fn drop(&mut self) {
        let mut m = MANAGER.lock().unwrap_or_else(|e| e.into_inner());
        m.workers = m.workers.saturating_sub(1);
    }
}

/// 按需补齐 worker：每个 worker 同一时间只跑一个任务，最多 `concurrency` 个。
fn ensure_workers(app: &AppHandle) {
    let spawn = {
        let mut m = lock();
        let limit = m.concurrency.max(TASK_CONCURRENCY_MIN);
        let queued = m.tasks.iter().filter(|t| t.status == "queued").count();
        let want = queued.min(limit.saturating_sub(m.workers));
        m.workers += want;
        want
    };
    for _ in 0..spawn {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { run_worker(app).await });
    }
}

/// 队列消费者：一个 worker 同一时间只处理一个任务，任务内的集数按顺序下载。
/// 多个 worker 一起工作 ⇒ 多个任务并发；没有排队任务（或并发上限被调低）时自行退出。
async fn run_worker(app: AppHandle) {
    // 计数随 worker 生命周期自动增减（见 WorkerSlot 的 Drop）
    let _slot = WorkerSlot;
    loop {
        // 领取一个排队任务（领取动作与 worker 计数在同一把锁内完成，避免漏调度）
        let job = {
            let mut m = lock();
            // 并发上限被调低：多余的 worker 在处理下一个任务前退出
            if m.workers > m.concurrency.max(TASK_CONCURRENCY_MIN) {
                return;
            }
            // 同一目录不允许两个任务同时写（同名剧集可能来自不同 video_id）：
            // 先算出正在写的目录，再挑一个不冲突的排队任务
            let busy_folders: Vec<String> = m
                .running
                .iter()
                .filter_map(|id| m.tasks.iter().find(|t| t.id == *id).map(|t| t.folder.clone()))
                .collect();
            let Some(index) = m
                .tasks
                .iter()
                .position(|t| t.status == "queued" && !busy_folders.contains(&t.folder))
            else {
                return;
            };
            let t = &mut m.tasks[index];
            t.status = "downloading".into();
            t.error.clear();
            t.current_ep = 0;
            t.segment = 0;
            t.segment_total = 0;
            reset_speed(t);
            t.updated_at = now_ts();
            let job = Job {
                id: t.id,
                video_id: t.video_id,
                title: t.title.clone(),
                folder: PathBuf::from(&t.folder),
            };
            m.running.push(job.id);
            m.cancel.retain(|id| *id != job.id);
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
                m.running.retain(|id| *id != job.id);
                m.cancel.retain(|id| *id != job.id);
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
            m.running.retain(|id| *id != job.id);
            m.cancel.retain(|id| *id != job.id);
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
                reset_speed(t);
                t.updated_at = now_ts();
            }
        }
        persist();
        emit_tasks(&app);
    }
}

/* ───────────────────────── 下载一集 ───────────────────────── */

/// 一集的下载计划（播放列表 + 已取好的密钥 + init 段）。
struct Plan {
    segments: Vec<SegmentInfo>,
    keys: HashMap<String, Vec<u8>>,
    init: Option<Vec<u8>>,
}

/// 按地址构建下载计划：解析（可能的两级）播放列表、拉取 Key 与 init 段。
async fn build_plan(video_url: &str) -> Result<Plan, String> {
    let playlist = load_media_playlist(video_url).await?;
    if playlist.segments.is_empty() {
        return Err("播放列表没有分片".into());
    }
    let keys = load_keys(&playlist.key_urls).await?;
    let init = match playlist.init_url.as_deref() {
        Some(url) => Some(fetch_media(url, PL_TIMEOUT).await?.1),
        None => None,
    };
    Ok(Plan {
        segments: playlist.segments,
        keys,
        init,
    })
}

/// 取本集的下载元数据。
///
/// 顺序：
/// 1. 播放器正在用的地址（同一条链路，已经证明能播）——避免「接口重新解析拿到另一条
///    不通的 CDN」这种播放正常、下载超时的情况；
/// 2. 走当前线路的播放接口重新解析（切线路后必须走这一步）。
///
/// 每次解析都会把实际线路记到任务上，UI 据此显示「当前下载线路」。
async fn resolve_plan(
    app: &AppHandle,
    state: &Api,
    task_id: u64,
    video_id: i64,
    ep: u32,
) -> Result<Plan, String> {
    let line = base();
    let mut hint_err: Option<String> = None;

    if let Some(url) = hint_for(task_id, ep) {
        match build_plan(&url).await {
            Ok(plan) => {
                // 提示只当一次「引导」：后续刷新必须走接口拿新签名，不能反复用同一个地址
                clear_hint(task_id);
                set_task_line(app, task_id, &line);
                crate::playback_log::record(
                    "download.plan_ready",
                    json!({"task": task_id, "ep": ep, "source": "playback_hint", "segments": plan.segments.len()}),
                );
                return Ok(plan);
            }
            Err(e) => {
                // 播放器地址可能已经过期：丢掉提示，改走接口重新解析
                clear_hint(task_id);
                hint_err = Some(e);
            }
        }
    }

    let play = crate::api::play_info(state, video_id, ep).await?;
    let video_url = play
        .get("video_url")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "暂无播放地址".to_string())?;

    let plan = match build_plan(video_url).await {
        Ok(plan) => plan,
        Err(e) => {
            return Err(match hint_err {
                Some(hint) => format!("{e}（播放器地址也不可用：{hint}）"),
                None => e,
            })
        }
    };
    set_task_line(app, task_id, &line);
    crate::playback_log::record(
        "download.plan_ready",
        json!({"task": task_id, "ep": ep, "source": "api", "segments": plan.segments.len()}),
    );
    Ok(plan)
}

async fn download_episode_with_retry(
    app: &AppHandle,
    task_id: u64,
    video_id: i64,
    ep: u32,
    title: &str,
    folder: &Path,
) -> Result<(), String> {
    let mut last = String::from("下载失败");
    let mut attempt = 0u32;
    let mut line_restarts = 0u32;

    while attempt < MAX_ATTEMPTS {
        if cancel_requested(task_id) {
            return Err(CANCELED.into());
        }
        // 记录本次使用的线路代数：跑的过程中线路被切换就立刻重来
        let generation = base_generation();
        match download_episode(app, task_id, video_id, ep, title, folder, generation).await {
            Ok(()) => return Ok(()),
            Err(e) if e == CANCELED => return Err(e),
            Err(e) if e == LINE_CHANGED => {
                line_restarts += 1;
                if line_restarts > 8 {
                    last = "线路反复切换，已停止该集下载".into();
                    break;
                }
                // 线路变了不是「下载失败」，不累计失败次数，直接按新线路重新解析
                set_task_error(
                    task_id,
                    format!("线路已切换，正在按新线路重新获取第 {ep} 集下载地址…"),
                );
                emit_tasks(app);
                crate::playback_log::record(
                    "download.line_changed",
                    json!({"task": task_id, "ep": ep, "restart": line_restarts, "line_host": url::Url::parse(&base()).ok().and_then(|u| u.host_str().map(str::to_owned))}),
                );
                continue;
            }
            Err(e) => {
                attempt += 1;
                let attempts = record_failure(task_id, ep, e.clone());
                last = e;
                if attempt < MAX_ATTEMPTS {
                    set_task_error(
                        task_id,
                        format!("第 {ep} 集下载失败（累计重试 {attempts} 次），正在自动重试（{attempt}/{MAX_ATTEMPTS}）"),
                    );
                    emit_tasks(app);
                    tokio::time::sleep(Duration::from_millis(700 * attempt as u64)).await;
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
    generation: u64,
) -> Result<(), String> {
    let state = app.state::<Api>();
    let mut plan = resolve_plan(app, state.inner(), task_id, video_id, ep).await?;
    // 解析过程中用户可能已经切了线路：这份元数据属于旧线路，直接放弃
    if base_generation() != generation {
        return Err(LINE_CHANGED.into());
    }

    let total = plan.segments.len();
    // 文件名与目录都使用清洗后的剧名，避免标题里的 / : 等字符导致写盘失败
    let safe_title = sanitize(title);
    let file_name = format!("{safe_title}_第{ep}集.mp4");
    let file_path = folder.join(&file_name);
    let tmp_path = folder.join(format!(".{file_name}.tmp"));

    let mut written: u64 = plan.init.as_ref().map(|b| b.len() as u64).unwrap_or(0);
    let mut file = std::fs::File::create(&tmp_path).map_err(|e| e.to_string())?;
    if let Some(bytes) = plan.init.as_ref() {
        if let Err(e) = file.write_all(bytes) {
            drop(file);
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e.to_string());
        }
    }
    report_progress(app, task_id, ep, 0, total as u32, written);

    // 自适应并发：慢线路/代理会限制同时连接数，固定 8 路会把每一路都拖过超时线。
    // 多任务并发时每个任务只开 2 路（3 个任务≈6 路），避免任务之间互相抢带宽。
    let mut window = if active_task_count() > 1 {
        CONCURRENCY_START.saturating_sub(1).max(1)
    } else {
        CONCURRENCY_START
    };
    let mut ok_streak = 0usize;
    let mut fail_streak = 0usize;
    let mut pending: HashMap<usize, Vec<u8>> = HashMap::new();
    let mut inflight: tokio::task::JoinSet<(usize, Result<Vec<u8>, String>)> =
        tokio::task::JoinSet::new();
    let mut next_spawn = 0usize;
    let mut next_write = 0usize;
    let mut retry_queue: VecDeque<usize> = VecDeque::new();
    let mut tries: HashMap<usize, u8> = HashMap::new();
    let mut refreshes = 0usize;
    let mut last_err = String::from("分片下载失败");

    let outcome: Result<(), String> = 'dl: loop {
        if next_write >= total {
            break Ok(());
        }
        if cancel_requested(task_id) {
            inflight.abort_all();
            break Err(CANCELED.into());
        }
        if base_generation() != generation {
            inflight.abort_all();
            break Err(LINE_CHANGED.into());
        }

        while inflight.len() < window {
            // 失败的分片优先重排，其次才是顺序补新分片；领先量受限，避免卡住时内存暴涨
            let index = if let Some(index) = retry_queue.pop_front() {
                index
            } else if next_spawn < total && next_spawn < next_write + LOOKAHEAD_MAX.max(window * 2) {
                let index = next_spawn;
                next_spawn += 1;
                index
            } else {
                break;
            };

            let segment = &plan.segments[index];
            let url = segment.url.clone();
            let key = segment
                .key_url
                .as_ref()
                .and_then(|k| plan.keys.get(k))
                .cloned();
            let iv = segment.iv.unwrap_or_else(|| seq_iv(segment.seq));
            inflight.spawn(async move {
                let mut last = String::from("分片下载失败");
                for attempt in 1..=SEG_ATTEMPTS {
                    match fetch_media(&url, SEG_TIMEOUT).await {
                        Ok((_, bytes)) => {
                            // AES-128-CBC 按分片独立解密，可安全并发
                            let data = match key.as_deref() {
                                Some(k) => aes128_cbc_decrypt(k, &iv, &bytes),
                                None => bytes,
                            };
                            return (index, Ok(data));
                        }
                        Err(e) => {
                            last = e;
                            if attempt < SEG_ATTEMPTS {
                                tokio::time::sleep(Duration::from_millis(300 * attempt as u64)).await;
                            }
                        }
                    }
                }
                (index, Err(last))
            });
        }

        let Some(joined) = inflight.join_next().await else {
            break Err(last_err);
        };

        match joined {
            Ok((index, Ok(data))) => {
                pending.insert(index, data);
                ok_streak += 1;
                fail_streak = 0;
                // 连续成功后慢慢加回并发（上限 4），在慢线路上也不会把带宽吃干
                if ok_streak >= 6 && window < CONCURRENCY_MAX {
                    window += 1;
                    ok_streak = 0;
                }
            }
            Ok((index, Err(e))) => {
                window = (window / 2).max(1);
                ok_streak = 0;
                fail_streak += 1;
                last_err = format!("第 {}/{} 个分片下载失败：{}", index + 1, total, e);
                crate::playback_log::record(
                    "download.segment_failed",
                    json!({
                        "task": task_id,
                        "ep": ep,
                        "index": index,
                        "total": total,
                        "window": window,
                        "error_kind": crate::playback_log::error_kind(&e),
                    }),
                );
                let count = {
                    let count = tries.entry(index).or_insert(0);
                    *count += 1;
                    *count
                };
                if count <= 1 {
                    // 先降低并发，再用同一地址试一次
                    retry_queue.push_back(index);
                } else if refreshes < REFRESH_LIMIT {
                    // 签名过期 / CDN 节点异常：按当前线路重新走一遍取地址流程拿新元数据
                    refreshes += 1;
                    match resolve_plan(app, state.inner(), task_id, video_id, ep).await {
                        Ok(fresh) if fresh.segments.len() == total && fresh.init == plan.init => {
                            plan = fresh;
                            tries.remove(&index);
                            fail_streak = 0;
                            retry_queue.push_back(index);
                            set_task_error(
                                task_id,
                                format!("第 {ep} 集下载地址已刷新（{refreshes}/{REFRESH_LIMIT}），继续下载…"),
                            );
                            emit_tasks(app);
                        }
                        Ok(_) => {
                            break 'dl Err(format!("{last_err}（播放列表已变化，需要重新下载该集）"));
                        }
                        Err(err) => {
                            break 'dl Err(format!("{last_err}（刷新下载地址失败：{err}）"));
                        }
                    }
                } else {
                    break 'dl Err(last_err);
                }
                // 一开始就连续失败说明这条链路根本不通，别在这里耗到集级重试
                if fail_streak >= 3 && next_write == 0 {
                    break 'dl Err(format!("{last_err}（连续失败，已停止该集）"));
                }
            }
            Err(e) => {
                window = (window / 2).max(1);
                last_err = format!("分片任务异常：{e}");
            }
        }

        // 等待任意分片完成；只有轮到顺序号时才写盘，保证输出文件顺序正确
        while let Some(data) = pending.remove(&next_write) {
            if let Err(e) = file.write_all(&data) {
                break 'dl Err(e.to_string());
            }
            written += data.len() as u64;
            next_write += 1;
            // 进度事件按批上报，避免每个分片都推整份任务列表
            if next_write == total || next_write % 8 == 0 {
                report_progress(app, task_id, ep, next_write as u32, total as u32, written);
            }
        }
    };

    drop(file);
    if let Err(e) = outcome {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    report_progress(app, task_id, ep, total as u32, total as u32, written);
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

/// 本地视频协议（`/file`）允许读取的根目录：下载目录。
/// 协议路由用它做路径校验，防止播放地址参数被诱导读取下载目录以外的文件。
pub fn media_root(app: &AppHandle) -> PathBuf {
    get_dir(app)
}

/// 查询某一集是否已下载完成，返回本地文件信息（未下载返回 None）。
///
/// 播放地址解析遵循「有缓存直接用缓存」：命中后播放器不再请求在线地址，
/// 既节省流量，也让无网络时依旧能播放已下载剧集。匹配顺序：
/// 1. 任务记录：同一 video_id 且该集状态为 done（播放页拿到详情前也能命中）；
/// 2. 按剧名扫描磁盘：「移除记录（本地文件保留）」之后仍能继续播放缓存。
///
/// 返回 `{ path, container }`：container 为 `mp4`（fMP4 合并产物，原生播放）
/// 或 `ts`（TS 分片拼接，前端需经本地 HLS 包装播放）。
#[tauri::command]
pub async fn download_local_path(
    app: AppHandle,
    video_id: i64,
    ep: u32,
    title: Option<String>,
) -> Result<Option<Value>, String> {
    // 1. 任务记录命中（video_id <= 0 属于无在线 ID 的纯本地播放，跳过 ID 匹配以免误撞）
    if video_id > 0 {
        let from_task = {
            let m = lock();
            m.tasks
                .iter()
                .find(|t| t.video_id == video_id && t.episodes.iter().any(|e| e.ep == ep && e.status == "done"))
                .map(|t| (PathBuf::from(&t.folder), t.title.clone()))
        };
        if let Some((folder, task_title)) = from_task {
            if let Some(path) = find_episode_file(&folder, &sanitize(&task_title), ep) {
                return Ok(Some(local_play_entry(&path)));
            }
        }
        // 2. 下载库命中：任务记录已移除但播放数据仍在，按原目录定位文件
        let from_library = {
            let m = lock();
            m.library
                .iter()
                .find(|e| e.video_id == video_id)
                .map(|e| (PathBuf::from(&e.folder), e.title.clone()))
        };
        if let Some((folder, lib_title)) = from_library {
            if let Some(path) = find_episode_file(&folder, &sanitize(&lib_title), ep) {
                return Ok(Some(local_play_entry(&path)));
            }
        }
    }
    // 3. 按标题扫描磁盘（下载记录被移除但文件仍在的情况）
    if let Some(title) = title.filter(|t| !t.trim().is_empty()) {
        let safe = sanitize(&title);
        let folder = get_dir(&app).join(&safe);
        if let Some(path) = find_episode_file(&folder, &safe, ep) {
            return Ok(Some(local_play_entry(&path)));
        }
    }
    Ok(None)
}

/// 本地播放条目：文件绝对路径 + 容器类型（见 [`download_local_path`]）。
fn local_play_entry(path: &Path) -> Value {
    json!({
        "path": path.to_string_lossy(),
        "container": crate::media::container_of(path),
    })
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
    let concurrency = lock().concurrency;
    Ok(json!({ "tasks": lock().tasks.clone(), "concurrency": concurrency }))
}

/// 读取同时下载任务数（默认 3，可调 1~5）。
#[tauri::command]
pub async fn download_concurrency_get() -> Result<Value, String> {
    Ok(json!({
        "value": lock().concurrency,
        "min": TASK_CONCURRENCY_MIN,
        "max": TASK_CONCURRENCY_MAX,
        "default": TASK_CONCURRENCY_DEFAULT,
    }))
}

/// 设置同时下载任务数：夹到 1~5 并落盘。
///
/// 调大后立即补 worker 去接排队任务；调小时不打断已在进行中的任务，
/// 多出来的 worker 会在各自任务结束后退出（不会为了立刻生效而中断下载）。
#[tauri::command]
pub async fn download_concurrency_set(app: AppHandle, concurrency: usize) -> Result<Value, String> {
    let value = clamp_concurrency(concurrency);
    {
        let mut m = lock();
        m.concurrency = value;
    }
    persist_settings();
    ensure_workers(&app);
    Ok(json!({ "value": value }))
}

/// 发起下载：入队而不是直接阻塞执行。同一部剧重复发起会合并集数，不会产生两个重复任务
/// （不同剧集的任务可以并行，数量由「同时下载任务数」控制）。
///
/// `source_url` / `source_ep` 是播放器当前正在使用的地址与集数：下载会优先沿用它，
/// 保证「能播放的链路」和「下载用的链路」是同一条；拿不到或已过期时再走接口解析。
#[tauri::command]
pub async fn download_series(
    app: AppHandle,
    video_id: i64,
    title: String,
    episodes: Vec<u32>,
    source_url: Option<String>,
    source_ep: Option<u32>,
    cover: Option<String>,
) -> Result<Value, String> {
    let mut wanted: Vec<u32> = episodes.into_iter().filter(|ep| *ep > 0).collect();
    wanted.sort_unstable();
    wanted.dedup();
    if wanted.is_empty() {
        return Err("请选择要下载的集数".into());
    }

    // 播放地址来自前端：只接受普通 HTTP(S)，并且只对指定集数生效
    let hint_url = source_url
        .map(|u| u.trim().to_string())
        .filter(|u| {
            (u.starts_with("https://") || u.starts_with("http://"))
                && u.len() <= 4096
                && !u.chars().any(char::is_control)
        });
    let hint_ep = source_ep.filter(|ep| wanted.contains(ep));
    // 封面地址只接受普通 HTTP(S)，防止把本地路径 / 非法协议写进任务记录
    let cover_url = cover
        .map(|u| u.trim().to_string())
        .filter(|u| {
            (u.starts_with("https://") || u.starts_with("http://"))
                && u.len() <= 4096
                && !u.chars().any(char::is_control)
        })
        .unwrap_or_default();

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
                if !cover_url.is_empty() {
                    t.cover = cover_url;
                }
                if let (Some(url), Some(ep)) = (hint_url, hint_ep) {
                    t.source_url = url;
                    t.source_ep = ep;
                    t.source_at = now_ts();
                }
                for ep in pending {
                    match t.episodes.iter_mut().find(|e| e.ep == ep) {
                        // 正在下载的集数不打断；已完成的不重复加
                        Some(e) if e.status != "downloading" && e.status != "done" => {
                            e.status = "pending".into();
                            e.error.clear();
                            e.segments = 0;
                            e.segments_total = 0;
                            e.bytes = 0;
                        }
                        Some(_) => {}
                        None => t.episodes.push(EpisodeState {
                            ep,
                            status: "pending".into(),
                            segments: 0,
                            segments_total: 0,
                            attempts: 0,
                            error: String::new(),
                            bytes: 0,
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
                            bytes: 0,
                        })
                        .collect(),
                    current_ep: 0,
                    segment: 0,
                    segment_total: 0,
                    error: String::new(),
                    created_at: now,
                    updated_at: now,
                    line: String::new(),
                    cover: cover_url,
                    speed: 0,
                    sample_bytes: 0,
                    sample_at: 0,
                    source_url: hint_url.unwrap_or_default(),
                    source_ep: hint_ep.unwrap_or(0),
                    source_at: now,
                });
                id
            }
        }
    };

    // 下载库记录播放元数据：即使之后移除任务记录，本地文件仍可播放 / 打开页面
    {
        let mut m = lock();
        if let Some(t) = m.tasks.iter().find(|t| t.id == id) {
            let (v_id, t_title, t_cover, t_folder) =
                (t.video_id, t.title.clone(), t.cover.clone(), t.folder.clone());
            upsert_library(&mut m, v_id, &t_title, &t_cover, &t_folder);
        }
    }

    persist();
    emit_tasks(&app);
    ensure_workers(&app);
    Ok(json!({ "id": id }))
}

/// 校验下载库目录：必须真实存在、是目录且严格位于下载根目录内（拒绝 `..` 未规范化路径）。
fn checked_library_folder(root_canon: &Path, raw: &str) -> Result<PathBuf, String> {
    let folder_canon = std::fs::canonicalize(raw).map_err(|_| "目录不存在".to_string())?;
    if !folder_canon.is_dir() || folder_canon == root_canon || !folder_canon.starts_with(root_canon) {
        return Err("只能记录下载目录内的文件夹".into());
    }
    Ok(folder_canon)
}

/// 将 canonicalize 后的路径转为可持久化的字符串（Windows 下剥离 `\\?\` 前缀以兼容 `same_folder` 与界面展示）。
fn display_canon_path(path: &Path) -> String {
    let s = path.to_string_lossy().to_string();
    #[cfg(target_os = "windows")]
    {
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return rest.to_string();
        }
    }
    s
}

/// 保存 / 更新某个已下载目录的播放元数据。
/// 用于「没有任务记录的残留文件夹」通过搜索补全信息后写回下载库，之后即可播放与检查更新。
#[tauri::command]
pub async fn download_library_upsert(
    app: AppHandle,
    video_id: i64,
    title: String,
    cover: Option<String>,
    folder: String,
) -> Result<(), String> {
    if video_id <= 0 {
        return Err("无效的视频 ID".into());
    }
    if title.trim().is_empty() {
        return Err("剧集标题不能为空".into());
    }
    let root = get_dir(&app);
    let _ = create_folder(&root);
    let root_canon = std::fs::canonicalize(&root).map_err(|_| "下载目录不可用".to_string())?;
    let folder_canon = checked_library_folder(&root_canon, &folder)?;
    let normalized_folder = display_canon_path(&folder_canon);
    // 封面只接受普通 HTTP(S) 地址
    let cover = cover
        .map(|c| c.trim().to_string())
        .filter(|c| {
            (c.starts_with("https://") || c.starts_with("http://"))
                && c.len() <= 4096
                && !c.chars().any(char::is_control)
        })
        .unwrap_or_default();
    {
        let mut m = lock();
        upsert_library(&mut m, video_id, &title, &cover, &normalized_folder);
    }
    persist();
    Ok(())
}

/// 兼容旧入口：暂停**所有**正在下载的任务（多任务并发后不再有「当前任务」）。
#[tauri::command]
pub async fn download_cancel() -> Result<(), String> {
    {
        let mut m = lock();
        let running = m.running.clone();
        for id in running {
            if !m.cancel.contains(&id) {
                m.cancel.push(id);
            }
        }
    }
    Ok(())
}

/// 暂停任务：运行中的会在当前分片写完后停下，排队中的直接变暂停。
#[tauri::command]
pub async fn download_task_pause(app: AppHandle, task_id: u64) -> Result<(), String> {
    {
        let mut m = lock();
        if m.running.contains(&task_id) {
            if !m.cancel.contains(&task_id) {
                m.cancel.push(task_id);
            }
        } else if let Some(t) = m.tasks.iter_mut().find(|t| t.id == task_id) {
            if t.status == "queued" {
                t.status = "paused".into();
                reset_speed(t);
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
                    e.bytes = 0;
                }
            }
            if !t.episodes.iter().any(|e| e.status == "pending") {
                return Err("该任务没有待下载的集数".into());
            }
            t.status = "queued".into();
            t.error.clear();
            reset_speed(t);
            t.updated_at = now_ts();
        }
    }
    persist();
    emit_tasks(&app);
    ensure_workers(&app);
    Ok(())
}

/// 删除任务记录（不动已下载的文件）；运行中的会先停止。
#[tauri::command]
pub async fn download_task_remove(app: AppHandle, task_id: u64) -> Result<(), String> {
    {
        let mut m = lock();
        if m.running.contains(&task_id) && !m.cancel.contains(&task_id) {
            m.cancel.push(task_id);
        }
        m.tasks.retain(|t| t.id != task_id);
    }
    persist();
    emit_tasks(&app);
    ensure_workers(&app);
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
        e.bytes = 0;
        if t.status != "downloading" {
            t.status = "queued".into();
        }
        t.error.clear();
        t.updated_at = now_ts();
    }
    persist();
    emit_tasks(&app);
    ensure_workers(&app);
    Ok(())
}

/* ───────────────────────── 批量控制与本地文件管理 ───────────────────────── */

/// 暂停全部任务：运行中的在当前分片写完后停下，排队中的立即转为已暂停。
#[tauri::command]
pub async fn download_pause_all(app: AppHandle) -> Result<Value, String> {
    let paused;
    {
        let mut m = lock();
        let running = m.running.clone();
        let mut count = 0u32;
        for id in &running {
            if !m.cancel.contains(id) {
                m.cancel.push(*id);
                count += 1;
            }
        }
        for t in m.tasks.iter_mut() {
            if t.status == "queued" {
                t.status = "paused".into();
                reset_speed(t);
                t.updated_at = now_ts();
                count += 1;
            }
        }
        paused = count;
    }
    persist();
    emit_tasks(&app);
    Ok(json!({ "paused": paused }))
}

/// 继续全部任务：已暂停 / 有失败的任务把未完成集数重新排队。
#[tauri::command]
pub async fn download_resume_all(app: AppHandle) -> Result<Value, String> {
    let resumed;
    {
        let mut m = lock();
        let mut count = 0u32;
        for t in m.tasks.iter_mut() {
            if t.status != "paused" && t.status != "error" {
                continue;
            }
            for e in &mut t.episodes {
                if e.status == "failed" || e.status == "downloading" {
                    e.status = "pending".into();
                    e.error.clear();
                    e.segments = 0;
                    e.bytes = 0;
                }
            }
            if t.episodes.iter().any(|e| e.status == "pending") {
                t.status = "queued".into();
                t.error.clear();
                reset_speed(t);
                t.updated_at = now_ts();
                count += 1;
            }
        }
        resumed = count;
    }
    persist();
    emit_tasks(&app);
    ensure_workers(&app);
    Ok(json!({ "resumed": resumed }))
}

/// 清理任务记录（不删除磁盘文件）。
/// 不传 `ids` 时清理所有已结束（已完成 / 有失败）的记录；传 `ids` 时按 id 清理。
#[tauri::command]
pub async fn download_clear_records(
    app: AppHandle,
    ids: Option<Vec<u64>>,
) -> Result<Value, String> {
    let removed;
    {
        let mut m = lock();
        let targets: Vec<u64> = match ids {
            Some(list) => list,
            None => m
                .tasks
                .iter()
                .filter(|t| t.status == "done" || t.status == "error")
                .map(|t| t.id)
                .collect(),
        };
        for id in &targets {
            if m.running.contains(id) && !m.cancel.contains(id) {
                m.cancel.push(*id);
            }
        }
        let before = m.tasks.len();
        m.tasks.retain(|t| !targets.contains(&t.id));
        removed = (before - m.tasks.len()) as u32;
    }
    persist();
    emit_tasks(&app);
    ensure_workers(&app);
    Ok(json!({ "removed": removed }))
}

/// 定位单集本地视频文件（与 `parse_episode_from_name` 口径一致：优先 `.mp4`，其次 `.ts`）。
fn find_episode_file(folder: &Path, safe_title: &str, ep: u32) -> Option<PathBuf> {
    for ext in ["mp4", "ts"] {
        let path = folder.join(format!("{safe_title}_第{ep}集.{ext}"));
        if path.is_file() {
            return Some(path);
        }
    }
    None
}

/// 从文件名解析集数：`{剧名}_第{集}集.mp4`。
fn parse_episode_from_name(name: &str) -> Option<u32> {
    let stem = name
        .strip_suffix(".mp4")
        .or_else(|| name.strip_suffix(".ts"))?;
    let idx = stem.rfind("_第")?;
    let rest = stem.get(idx + "_第".len()..)?;
    rest.strip_suffix('集')?.parse::<u32>().ok()
}

#[derive(Serialize)]
struct DiskEpisode {
    ep: u32,
    file: String,
    path: String,
    size: u64,
    modified: u64,
}

#[derive(Serialize)]
struct DiskSeries {
    title: String,
    folder: String,
    path: String,
    episodes: Vec<DiskEpisode>,
    size: u64,
    modified: u64,
    /// 是否仍有对应的下载任务记录（false 即「记录已移除但文件仍在」的孤儿目录）
    tracked: bool,
    video_id: i64,
    /// 封面地址（来自任务记录或下载库，无记录时为空）
    cover: String,
    active: bool,
    task_id: u64,
}

/// 扫描单个剧集目录下的已下载文件。
fn scan_series_folder(folder: &Path, title: &str) -> Option<DiskSeries> {
    let entries = std::fs::read_dir(folder).ok()?;
    let mut episodes = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        // 跳过隐藏文件与未完成的 .tmp 临时文件
        if name.starts_with('.') {
            continue;
        }
        let Some(ep) = parse_episode_from_name(&name) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        episodes.push(DiskEpisode {
            ep,
            file: name,
            path: path.to_string_lossy().to_string(),
            size: meta.len(),
            modified,
        });
    }
    if episodes.is_empty() {
        return None;
    }
    episodes.sort_by_key(|e| e.ep);
    let size = episodes.iter().map(|e| e.size).sum();
    let modified = episodes.iter().map(|e| e.modified).max().unwrap_or(0);
    Some(DiskSeries {
        title: title.to_string(),
        folder: folder.to_string_lossy().to_string(),
        path: folder.to_string_lossy().to_string(),
        episodes,
        size,
        modified,
        tracked: false,
        video_id: 0,
        cover: String::new(),
        active: false,
        task_id: 0,
    })
}

/// 扫描下载目录：返回每个剧集文件夹、集数、单集大小，并标记是否仍有任务记录。
#[tauri::command]
pub async fn download_disk_scan(app: AppHandle) -> Result<Value, String> {
    let root = get_dir(&app);
    create_folder(&root)?;
    let mut series: Vec<DiskSeries> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let title = entry.file_name().to_string_lossy().to_string();
            if title.starts_with('.') {
                continue;
            }
            if let Some(mut item) = scan_series_folder(&path, &title) {
                let folder_str = path.to_string_lossy().to_string();
                {
                    let m = lock();
                    // 先匹配任务记录；没有任务记录时回退到下载库（移除记录后仍保留播放数据）
                    if let Some(t) = m.tasks.iter().find(|t| same_folder(&t.folder, &folder_str)) {
                        item.tracked = true;
                        item.video_id = t.video_id;
                        item.task_id = t.id;
                        item.active = t.status == "downloading" || t.status == "queued";
                        if !t.title.trim().is_empty() {
                            item.title = t.title.clone();
                        }
                        item.cover = t.cover.clone();
                    }
                    if let Some(lib) = m.library.iter().find(|e| same_folder(&e.folder, &folder_str)) {
                        if item.video_id <= 0 {
                            item.video_id = lib.video_id;
                        }
                        // 没有任务记录时用下载库的标题；有任务记录时以任务标题为准
                        if !lib.title.trim().is_empty() && !item.tracked {
                            item.title = lib.title.clone();
                        }
                        if item.cover.is_empty() {
                            item.cover = lib.cover.clone();
                        }
                    }
                }
                series.push(item);
            }
        }
    }
    // 下载库里目录已被删掉的记录顺手清理
    let pruned = {
        let mut m = lock();
        prune_library(&mut m)
    };
    if pruned {
        persist();
    }
    series.sort_by(|a, b| b.modified.cmp(&a.modified));
    let total_size: u64 = series.iter().map(|s| s.size).sum();
    let total_episodes: usize = series.iter().map(|s| s.episodes.len()).sum();
    Ok(json!({
        "root": root.to_string_lossy(),
        "total_size": total_size,
        "total_episodes": total_episodes,
        "series": series,
    }))
}

/// 校验待删除路径：必须位于下载根目录内，且不能是根目录本身。
fn checked_delete_target(root_canon: &Path, raw: &str) -> Result<PathBuf, String> {
    let target = std::fs::canonicalize(raw).map_err(|_| format!("文件不存在：{raw}"))?;
    if target == root_canon || !target.starts_with(root_canon) {
        return Err("拒绝删除下载目录以外的路径".into());
    }
    Ok(target)
}

/// 删除已下载的单集文件或整部剧文件夹，并同步任务记录（被删的已完成集改回待下载）。
#[tauri::command]
pub async fn download_delete_files(app: AppHandle, paths: Vec<String>) -> Result<Value, String> {
    let root = get_dir(&app);
    // 确保根目录存在，canonicalize 才能得到稳定前缀做越界校验
    let _ = create_folder(&root);
    let root_canon = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let mut removed = 0u32;
    let mut failed: Vec<String> = Vec::new();

    for raw in paths {
        let target = match checked_delete_target(&root_canon, &raw) {
            Ok(t) => t,
            Err(e) => {
                failed.push(e);
                continue;
            }
        };
        // 删除目标涉及正在写入的任务：先请求暂停并等待 worker 真正退出，避免边写边删
        let affected: Vec<u64> = {
            let m = lock();
            m.tasks
                .iter()
                .filter(|t| {
                    let folder = match std::fs::canonicalize(&t.folder) {
                        Ok(p) => p,
                        Err(_) => return same_folder(&t.folder, &raw),
                    };
                    target == folder || target.starts_with(&folder) || folder.starts_with(&target)
                })
                .filter(|t| t.status == "downloading" || t.status == "queued" || m.running.contains(&t.id))
                .map(|t| t.id)
                .collect()
        };
        if !affected.is_empty() {
            let running_affected: Vec<u64> = {
                let mut m = lock();
                let mut running_ids = Vec::new();
                for id in &affected {
                    if m.running.contains(id) {
                        running_ids.push(*id);
                        if !m.cancel.contains(id) {
                            m.cancel.push(*id);
                        }
                    }
                }
                for t in m.tasks.iter_mut().filter(|t| affected.contains(&t.id)) {
                    t.status = "paused".into();
                    reset_speed(t);
                    t.updated_at = now_ts();
                }
                running_ids
            };
            // 最多等待 5s 让受影响 worker 收尾退出；超时则拒绝删除，防止并发写盘冲突或状态回写
            if !running_affected.is_empty() {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                loop {
                    let still_running = {
                        let m = lock();
                        running_affected.iter().any(|id| m.running.contains(id))
                    };
                    if !still_running {
                        break;
                    }
                    if std::time::Instant::now() >= deadline {
                        failed.push(format!("{raw}：该剧仍在停止下载中，请稍后重试"));
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                let still_running = {
                    let m = lock();
                    running_affected.iter().any(|id| m.running.contains(id))
                };
                if still_running {
                    continue;
                }
            }
        }
        let result = if target.is_dir() {
            std::fs::remove_dir_all(&target).map_err(|e| e.to_string())
        } else {
            std::fs::remove_file(&target).map_err(|e| e.to_string())
        };
        match result {
            Ok(()) => removed += 1,
            Err(e) => failed.push(format!("{}：{}", raw, e)),
        }
    }

    // 同步任务记录：磁盘上已不存在的已完成集改回待下载，避免记录与文件不一致
    {
        let mut m = lock();
        for t in m.tasks.iter_mut() {
            let safe = sanitize(&t.title);
            let folder = PathBuf::from(&t.folder);
            let mut changed = false;
            for e in t.episodes.iter_mut() {
                if e.status != "done" {
                    continue;
                }
                if find_episode_file(&folder, &safe, e.ep).is_none() {
                    e.status = "pending".into();
                    e.bytes = 0;
                    e.segments = 0;
                    e.segments_total = 0;
                    changed = true;
                }
            }
            if changed {
                t.error.clear();
                reset_speed(t);
                if t.status == "done" || t.status == "error" {
                    t.status = "paused".into();
                }
                t.updated_at = now_ts();
            }
        }
        // 文件夹被删掉的下载库记录一并清理（单集删除时目录仍在，播放数据保留）
        prune_library(&mut m);
    }
    persist();
    emit_tasks(&app);
    Ok(json!({ "removed": removed, "failed": failed }))
}

/// 用系统文件管理器打开下载目录（或其中的子目录 / 定位某个文件所在目录）。
/// 只允许打开下载根目录内的路径，防止前端传入任意路径。
#[tauri::command]
pub async fn download_open_dir(app: AppHandle, path: Option<String>) -> Result<(), String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (app, path);
        return Err("当前平台暂不支持打开下载目录".into());
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_opener::OpenerExt;
        let root = get_dir(&app);
        create_folder(&root)?;
        let target = match path.filter(|p| !p.trim().is_empty()) {
            Some(raw) => {
                let t = std::fs::canonicalize(&raw).map_err(|_| "目录不存在".to_string())?;
                let r = std::fs::canonicalize(&root).map_err(|_| "下载目录不可用".to_string())?;
                if t != r && !t.starts_with(&r) {
                    return Err("只能打开下载目录内的路径".into());
                }
                t
            }
            None => root,
        };
        let dir = if target.is_file() {
            target
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| target.clone())
        } else {
            target
        };
        app.opener()
            .open_path(dir.to_string_lossy().to_string(), None::<&str>)
            .map_err(|e| format!("打开下载目录失败：{e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_concurrency_is_clamped_to_supported_range() {
        assert_eq!(TASK_CONCURRENCY_DEFAULT, 3);
        assert_eq!(clamp_concurrency(0), TASK_CONCURRENCY_MIN);
        assert_eq!(clamp_concurrency(1), 1);
        assert_eq!(clamp_concurrency(3), 3);
        assert_eq!(clamp_concurrency(5), TASK_CONCURRENCY_MAX);
        assert_eq!(clamp_concurrency(99), TASK_CONCURRENCY_MAX);
    }

    #[test]
    fn master_playlist_picks_highest_bandwidth_variant() {
        let text = "#EXTM3U\n\
            #EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4d401e,mp4a.40.2\"\n\
            low/index.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2400000,RESOLUTION=1280x720,CODECS=\"avc1.4d401f,mp4a.40.2\"\n\
            https://cdn.example/high/index.m3u8?auth_key=1\n";
        let variants = parse_master_variants("https://cdn.example/v/master.m3u8", text);
        assert_eq!(variants.len(), 2);
        assert_eq!(variants[0].0, "https://cdn.example/v/low/index.m3u8");
        assert_eq!(variants[1].0, "https://cdn.example/high/index.m3u8?auth_key=1");
        assert_eq!(
            variants.into_iter().max_by_key(|(_, bw)| *bw).unwrap().0,
            "https://cdn.example/high/index.m3u8?auth_key=1"
        );
    }

    #[test]
    fn media_playlist_tracks_rotating_keys_and_media_sequence() {
        let text = "#EXTM3U\n\
            #EXT-X-MEDIA-SEQUENCE:42\n\
            #EXT-X-KEY:METHOD=AES-128,URI=\"k1.bin?auth_key=a,b\",IV=0x000102030405060708090a0b0c0d0e0f\n\
            #EXTINF:4,\n\
            seg-1.ts\n\
            #EXTINF:4,\n\
            seg-2.ts\n\
            #EXT-X-KEY:METHOD=AES-128,URI=\"https://cdn.example/k2.bin\"\n\
            #EXTINF:4,\n\
            https://cdn.example/seg-3.ts\n\
            #EXT-X-KEY:METHOD=NONE\n\
            #EXTINF:4,\n\
            seg-4.ts\n";
        let playlist = parse_media_playlist("https://cdn.example/v/a.m3u8", text).unwrap();
        assert_eq!(playlist.segments.len(), 4);
        assert_eq!(playlist.key_urls.len(), 2);
        // 第一段的相对 Key 地址要绝对化，且引号内的逗号不能被切断
        assert_eq!(
            playlist.segments[0].key_url.as_deref(),
            Some("https://cdn.example/v/k1.bin?auth_key=a,b")
        );
        assert_eq!(
            playlist.segments[0].iv,
            parse_hex_iv("000102030405060708090a0b0c0d0e0f")
        );
        // 媒体序号从 #EXT-X-MEDIA-SEQUENCE 起算（默认 IV 依赖它）
        assert_eq!(playlist.segments[0].seq, 42);
        assert_eq!(playlist.segments[1].seq, 43);
        // IV 属性作用于该 Key 之后的所有分片（RFC 8216），第二段沿用同一个 IV
        assert_eq!(playlist.segments[1].iv, playlist.segments[0].iv);
        // 换 Key 且没写 IV ⇒ 用该分片的序号派生 IV
        assert_eq!(playlist.segments[2].iv, None);
        assert_eq!(playlist.segments[2].key_url.as_deref(), Some("https://cdn.example/k2.bin"));
        // METHOD=NONE 之后的分片不再加密
        assert_eq!(playlist.segments[3].key_url, None);
        assert_eq!(
            playlist.segments[2].url,
            "https://cdn.example/seg-3.ts"
        );
    }

    #[test]
    fn non_hls_response_is_rejected_instead_of_treated_as_segments() {
        let err = parse_media_playlist("https://cdn.example/a.m3u8", "<html>403 forbidden</html>")
            .unwrap_err();
        assert!(err.contains("不是 HLS"));
    }

    #[test]
    fn encrypted_variants_other_than_aes128_are_reported() {
        let text = "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"k.bin\"\nseg.ts\n";
        let err = parse_media_playlist("https://cdn.example/a.m3u8", text).unwrap_err();
        assert!(err.contains("SAMPLE-AES"));
    }

    #[test]
    fn aes_cbc_roundtrip_matches_hls_semantics() {
        use aes::cipher::{BlockEncrypt, KeyInit};

        let key = [7u8; 16];
        let iv = seq_iv(3);
        let plain = b"segment-payload-0123456789".to_vec();
        let mut buf = plain.clone();
        let pad = 16 - plain.len() % 16;
        buf.extend(std::iter::repeat_n(pad as u8, pad));

        let cipher = aes::Aes128::new_from_slice(&key).unwrap();
        let mut prev = iv;
        let mut encrypted = Vec::new();
        for chunk in buf.chunks(16) {
            let mut block = [0u8; 16];
            block.copy_from_slice(chunk);
            for i in 0..16 {
                block[i] ^= prev[i];
            }
            cipher.encrypt_block((&mut block).into());
            encrypted.extend_from_slice(&block);
            prev = block;
        }

        assert_eq!(aes128_cbc_decrypt(&key, &iv, &encrypted), plain);
        // 序号 IV 是大端放在最后 8 字节
        assert_eq!(seq_iv(1)[15], 1);
        assert_eq!(seq_iv(1)[7], 0);
    }

    #[test]
    fn library_entries_are_upserted_by_folder() {
        let mut q = DownloadQueue {
            tasks: Vec::new(),
            library: Vec::new(),
            next_id: 1,
            running: Vec::new(),
            cancel: Vec::new(),
            workers: 0,
            concurrency: TASK_CONCURRENCY_DEFAULT,
        };
        upsert_library(&mut q, 11, "剧A", "https://cdn.example/a.jpg", "/tmp/hg/a");
        // 同一目录再次写入：更新字段但不产生重复条目，空字段不覆盖旧值
        upsert_library(&mut q, 11, "剧A", "", "/tmp/hg/a");
        assert_eq!(q.library.len(), 1);
        assert_eq!(q.library[0].cover, "https://cdn.example/a.jpg");
        assert_eq!(q.library[0].video_id, 11);
        // 非法条目被忽略
        upsert_library(&mut q, 0, "无效", "", "/tmp/hg/x");
        upsert_library(&mut q, 12, "无目录", "", "");
        assert_eq!(q.library.len(), 1);
        // 不同目录各自记录
        upsert_library(&mut q, 22, "剧B", "", "/tmp/hg/b");
        assert_eq!(q.library.len(), 2);
        assert!(q.library.iter().any(|e| e.video_id == 22 && e.title == "剧B"));
        // 目录不存在时会被清理
        assert!(prune_library(&mut q));
        assert!(q.library.is_empty());
    }

    #[test]
    fn episode_file_name_parsing() {
        assert_eq!(parse_episode_from_name("全球性考_第3集.mp4"), Some(3));
        assert_eq!(parse_episode_from_name("顺着网线操世界_第14集.mp4"), Some(14));
        assert_eq!(parse_episode_from_name("剧名_第1集.ts"), Some(1));
        // 非约定命名、临时文件与非法集数都解析失败
        assert_eq!(parse_episode_from_name("随手拍.mp4"), None);
        assert_eq!(parse_episode_from_name(".剧名_第1集.mp4.tmp"), None);
        assert_eq!(parse_episode_from_name("剧名_第x集.mp4"), None);
    }

    #[test]
    fn delete_target_must_stay_inside_download_root() {
        let root = std::env::temp_dir().join(format!("hghub-del-test-{}", std::process::id()));
        let sub = root.join("剧名");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&sub).unwrap();
        let file = sub.join("剧名_第1集.mp4");
        std::fs::write(&file, b"x").unwrap();
        let root_canon = std::fs::canonicalize(&root).unwrap();

        // 下载目录内的文件与子目录允许删除
        assert!(checked_delete_target(&root_canon, &file.to_string_lossy()).is_ok());
        assert!(checked_delete_target(&root_canon, &sub.to_string_lossy()).is_ok());
        // 根目录本身与目录外路径必须拒绝
        assert!(checked_delete_target(&root_canon, &root.to_string_lossy()).is_err());
        let outside = std::env::temp_dir().join(format!("hghub-outside-{}.txt", std::process::id()));
        std::fs::write(&outside, b"x").unwrap();
        assert!(checked_delete_target(&root_canon, &outside.to_string_lossy()).is_err());
        let _ = std::fs::remove_file(&outside);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn library_folder_must_stay_inside_download_root_and_exist() {
        let root = std::env::temp_dir().join(format!("hghub-lib-test-{}", std::process::id()));
        let sub = root.join("剧名");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&sub).unwrap();
        let file = sub.join("剧名_第1集.mp4");
        std::fs::write(&file, b"x").unwrap();
        let root_canon = std::fs::canonicalize(&root).unwrap();

        // 目录内真实子目录允许记录
        let ok = checked_library_folder(&root_canon, &sub.to_string_lossy()).unwrap();
        assert!(!display_canon_path(&ok).starts_with(r"\\?\"));
        // 根目录本身、文件、不存在的路径及带 `..` 的越界路径必须拒绝
        assert!(checked_library_folder(&root_canon, &root.to_string_lossy()).is_err());
        assert!(checked_library_folder(&root_canon, &file.to_string_lossy()).is_err());
        let traversal = format!("{}/../nonexistent-outside-{}", root.to_string_lossy(), std::process::id());
        assert!(checked_library_folder(&root_canon, &traversal).is_err());
        // 同名 .ts 兜底定位与 .mp4 优先口径一致
        let ts_file = sub.join("剧名_第2集.ts");
        std::fs::write(&ts_file, b"x").unwrap();
        assert_eq!(find_episode_file(&sub, "剧名", 1), Some(file));
        assert_eq!(find_episode_file(&sub, "剧名", 2), Some(ts_file));
        assert_eq!(find_episode_file(&sub, "剧名", 3), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
