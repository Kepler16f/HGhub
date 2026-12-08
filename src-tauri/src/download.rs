//! 播放列表下载：把一部剧的全部集数下载到本地，按「剧名」建文件夹保存。
//!
//! 每集下载 m3u8 → 解析分片 → 逐片下载（按需 AES-128-CBC 解密）→ 合并为单个 .mp4。
//! 桌面端用 tauri-plugin-dialog（前端调用）选目录；安卓端直接写外置存储公共目录。

use crate::api::Api;
use crate::net::fetch_bytes;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

/* ───────────────────────── 目录配置 ───────────────────────── */

static DOWNLOAD_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
static CANCEL: Mutex<bool> = Mutex::new(false);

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
    std::fs::create_dir_all(path).map_err(|e| format!("无法创建下载目录：{e}"))?;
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

/// 清理剧名中不适合做文件夹名的字符。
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

/* ───────────────────────── 下载一集 ───────────────────────── */

async fn download_episode(
    app: &AppHandle,
    state: &Api,
    video_id: i64,
    ep: u32,
    title: &str,
    folder: &Path,
) -> Result<(), String> {
    // 与播放共用同一套取地址逻辑（新接口的 streams 字段会回填到 video_url）
    let play = crate::api::play_info(state, video_id, ep).await?;

    let video_url = play
        .get("video_url")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "暂无播放地址".to_string())?;

    let pl = fetch_playlist(video_url).await?;
    if pl.segments.is_empty() {
        return Err("播放列表没有分片".into());
    }

    let file_name = format!("{title}_第{ep}集.mp4");
    let file_path = folder.join(&file_name);
    let tmp_path = folder.join(format!(".{file_name}.tmp"));

    let mut file = std::fs::File::create(&tmp_path).map_err(|e| e.to_string())?;

    // fMP4：先写 init segment
    if let Some(ref init_url) = pl.init_url {
        let (_, bytes) = fetch_bytes(init_url).await?;
        std::io::Write::write_all(&mut file, &bytes).map_err(|e| e.to_string())?;
    }

    let total = pl.segments.len();
    // 分片并发下载：串行逐片是整集下载慢的主因，这里开 8 路并发、按播放顺序落盘
    const MAX_CONCURRENCY: usize = 8;
    let mut pending: std::collections::HashMap<usize, Vec<u8>> = std::collections::HashMap::new();
    let mut tasks = tokio::task::JoinSet::new();
    let mut next_spawn = 0usize;
    let mut next_write = 0usize;

    while next_write < total {
        if *CANCEL.lock().unwrap() {
            tasks.abort_all();
            let _ = std::fs::remove_file(&tmp_path);
            return Err("已取消".into());
        }

        // 补满并发窗口
        while next_spawn < total && tasks.len() < MAX_CONCURRENCY {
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

            let msg = json!({
                "ep": ep,
                "segment": next_write,
                "segment_total": total,
                "status": "downloading",
            });
            let _ = app.emit("download://progress", &msg);
        }
    }

    drop(file);
    std::fs::rename(&tmp_path, &file_path).map_err(|e| e.to_string())?;

    let msg = json!({
        "ep": ep,
        "status": "done",
        "path": file_path.to_string_lossy(),
    });
    let _ = app.emit("download://progress", &msg);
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
    let mut done = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Ok(done);
    };
    let prefix = format!("{title}_第");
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
    Ok(done)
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

#[tauri::command]
pub async fn download_series(
    app: AppHandle,
    video_id: i64,
    title: String,
    episodes: Vec<u32>,
) -> Result<(), String> {
    *CANCEL.lock().unwrap() = false;

    let state = app.state::<Api>();

    let dir = get_dir(&app);
    let folder = dir.join(sanitize(&title));
    // 安卓端写公共存储依赖「所有文件访问」权限，失败时给出可操作的提示
    std::fs::create_dir_all(&folder).map_err(|e| {
        #[cfg(target_os = "android")]
        {
            format!("创建下载目录失败：{e}。请到系统设置 → 应用 → HGhub → 授予「所有文件访问」权限后重试")
        }
        #[cfg(not(target_os = "android"))]
        {
            format!("创建下载目录失败：{e}")
        }
    })?;

    let total = episodes.len();
    for (i, &ep) in episodes.iter().enumerate() {
        if *CANCEL.lock().unwrap() {
            return Err("已取消".into());
        }

        let msg = json!({
            "ep": ep,
            "ep_total": total,
            "ep_index": i,
            "status": "start",
        });
        let _ = app.emit("download://progress", &msg);

        if let Err(e) = download_episode(&app, state.inner(), video_id, ep, &title, &folder).await {
            let msg = json!({ "ep": ep, "status": "error", "error": e });
            let _ = app.emit("download://progress", &msg);
            return Err(e);
        }

        let done = json!({
            "ep": ep,
            "ep_total": total,
            "ep_index": i + 1,
            "status": "episode_done",
        });
        let _ = app.emit("download://progress", &done);
    }

    let msg = json!({ "status": "all_done", "folder": folder.to_string_lossy() });
    let _ = app.emit("download://progress", &msg);
    Ok(())
}

#[tauri::command]
pub async fn download_cancel() -> Result<(), String> {
    *CANCEL.lock().unwrap() = true;
    Ok(())
}
