//! 播放列表下载：把一部剧的全部集数下载到本地，按「剧名」建文件夹保存。
//!
//! 每集下载 m3u8 → 解析分片 → 逐片下载（按需 AES-128-CBC 解密）→ 合并为单个 .mp4。
//! 桌面端用 tauri-plugin-dialog（前端调用）选目录；安卓端直接写外置存储公共目录。

use crate::api::Api;
use crate::net::{base, edge, fetch_bytes};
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
    app.path()
        .app_data_dir()
        .map_err(|e| e.to_string())
}

/// 读下载目录配置（不存在则用默认值并落盘）。
fn get_dir(app: &AppHandle) -> PathBuf {
    if let Some(d) = DOWNLOAD_DIR.lock().unwrap().clone() {
        return d;
    }
    let d = default_dir(app);
    let _ = save_dir(app, &d);
    d
}

fn save_dir(app: &AppHandle, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let cfg = config_path(app)?;
    if let Some(parent) = cfg.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&cfg, serde_json::to_string(&json!({ "dir": path.to_string_lossy() })).unwrap_or_default());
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
    video_id: i64,
    ep: u32,
    title: &str,
    folder: &Path,
    token: Option<&str>,
) -> Result<(), String> {
    let origin = base();
    let play = match edge(
        &origin,
        "POST",
        &format!("/api/videos/{video_id}/episodes/{ep}/playback"),
        Some(json!({})),
        token,
    )
    .await
    {
        Ok(v) => v,
        Err(_) => edge(
            &origin,
            "GET",
            &format!("/api/videos/{video_id}/play?ep={ep}&page_texts=0"),
            None,
            token,
        )
        .await?,
    };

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
    for (i, seg) in pl.segments.iter().enumerate() {
        if *CANCEL.lock().unwrap() {
            let _ = std::fs::remove_file(&tmp_path);
            return Err("已取消".into());
        }

        let (_, bytes) = fetch_bytes(&seg.url).await?;

        let data: Vec<u8> = if let Some(ref key) = pl.key {
            let iv = pl.iv.unwrap_or_else(|| seq_iv(seg.seq));
            aes128_cbc_decrypt(key, &iv, &bytes)
        } else {
            bytes
        };

        std::io::Write::write_all(&mut file, &data).map_err(|e| e.to_string())?;

        let msg = json!({
            "ep": ep,
            "segment": i + 1,
            "segment_total": total,
            "status": "downloading",
        });
        let _ = app.emit("download://progress", &msg);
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

#[tauri::command]
pub async fn download_series(
    app: AppHandle,
    video_id: i64,
    title: String,
    episodes: Vec<u32>,
) -> Result<(), String> {
    *CANCEL.lock().unwrap() = false;

    let state = app.state::<Api>();
    let origin = base();
    let token = state.session.token(&origin);

    let dir = get_dir(&app);
    let folder = dir.join(sanitize(&title));
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;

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

        if let Err(e) = download_episode(&app, video_id, ep, &title, &folder, token.as_deref()).await {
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
