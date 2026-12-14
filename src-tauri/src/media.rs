//! 媒体层：封面解密 + HLS 代理。
//!
//! 站点封面是 AES-128-CBC 密文，m3u8 内部分片/key 又可能被 WebView 的 CORS 拦住，
//! 所以图片与视频统一走本地自定义协议（Windows/Android 为 `http://hg.localhost`，
//! macOS 为 `hg://localhost`，见 [`LOCAL_ORIGIN`]）。

use crate::net::fetch_bytes;
use aes::cipher::{BlockDecrypt, KeyInit};
use aes::Aes128;
use once_cell::sync::Lazy;
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use tauri::http::{Response, StatusCode};

/// 本平台自定义协议的完整基址。
///
/// Tauri 的自定义协议地址随平台不同：Windows / Android 是 `http://<scheme>.localhost`，
/// macOS / iOS / Linux 是 `<scheme>://localhost`。m3u8 里的分片与 key 地址按它改写。
/// 前端 `src/api.ts` 的 `LOCAL` 必须与此一致，否则封面与视频全部加载失败。
#[cfg(any(target_os = "windows", target_os = "android"))]
pub const LOCAL_ORIGIN: &str = "http://hg.localhost";
#[cfg(not(any(target_os = "windows", target_os = "android")))]
pub const LOCAL_ORIGIN: &str = "hg://localhost";

const IMG_KEY: &[u8] = b"f5d965df75336270";
const IMG_IV: &[u8] = b"97b60394abc2fbe1";

static IMG_CACHE: Lazy<Mutex<HashMap<String, Arc<Vec<u8>>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static PL_CACHE: Lazy<Mutex<HashMap<String, Arc<String>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static KEY_CACHE: Lazy<Mutex<HashMap<String, (String, Arc<Vec<u8>>)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));
static SEG_CACHE: Lazy<Mutex<HashMap<String, (String, Arc<Vec<u8>>)>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

const IMG_CACHE_MAX: usize = 240;
const PL_CACHE_MAX: usize = 60;
const KEY_CACHE_MAX: usize = 120;
const SEG_CACHE_MAX: usize = 36;
const SEG_CACHE_MAX_BYTES: usize = 4 * 1024 * 1024;

fn cache_put<V: Clone>(map: &Mutex<HashMap<String, V>>, key: String, val: V, max: usize) {
    let mut m = map.lock().unwrap();
    if m.len() >= max {
        if let Some(k) = m.keys().next().cloned() {
            m.remove(&k);
        }
    }
    m.insert(key, val);
}

/* ───────────────────────── AES ───────────────────────── */

fn aes_cbc_decrypt(data: &[u8]) -> Option<Vec<u8>> {
    if data.is_empty() || data.len() % 16 != 0 {
        return None;
    }
    let cipher = Aes128::new_from_slice(IMG_KEY).ok()?;
    let mut prev = [0u8; 16];
    prev.copy_from_slice(IMG_IV);
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(16) {
        let mut ct = [0u8; 16];
        ct.copy_from_slice(chunk);
        let mut block = ct;
        cipher.decrypt_block((&mut block).into());
        for i in 0..16 {
            out.push(block[i] ^ prev[i]);
        }
        prev = ct;
    }
    Some(out)
}

fn strip_padding(mut buf: Vec<u8>) -> Vec<u8> {
    let pad = *buf.last().unwrap_or(&0) as usize;
    if pad > 0 && pad <= 16 && buf.len() >= pad {
        if buf[buf.len() - pad..].iter().all(|b| *b as usize == pad) {
            buf.truncate(buf.len() - pad);
        }
    }
    buf
}

fn image_kind(buf: &[u8]) -> Option<&'static str> {
    if buf.len() < 12 {
        return None;
    }
    if buf[0] == 0xFF && buf[1] == 0xD8 {
        return Some("image/jpeg");
    }
    if buf.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        return Some("image/png");
    }
    if buf.starts_with(b"GIF8") {
        return Some("image/gif");
    }
    if buf.starts_with(b"RIFF") && &buf[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

/// 取封面：命中缓存直接返回，否则下载并按需解密。
pub async fn load_image(url: &str) -> Result<(String, Arc<Vec<u8>>), String> {
    if let Some(hit) = IMG_CACHE.lock().unwrap().get(url).cloned() {
        let kind = image_kind(&hit).unwrap_or("image/jpeg");
        return Ok((kind.to_string(), hit));
    }
    let (_, bytes) = fetch_bytes(url).await?;
    let plain = if image_kind(&bytes).is_some() {
        bytes
    } else {
        let dec = aes_cbc_decrypt(&bytes).ok_or_else(|| "封面解密失败".to_string())?;
        strip_padding(dec)
    };
    let kind = image_kind(&plain).unwrap_or("image/jpeg").to_string();
    let arc = Arc::new(plain);
    cache_put(&IMG_CACHE, url.to_string(), arc.clone(), IMG_CACHE_MAX);
    Ok((kind, arc))
}

/* ───────────────────────── HLS ───────────────────────── */

fn enc(s: &str) -> String {
    utf8_percent_encode(s, NON_ALPHANUMERIC).to_string()
}

fn dec(s: &str) -> String {
    percent_decode_str(s).decode_utf8_lossy().to_string()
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

/// 属性列表中的引号内可含逗号，不能直接 split(',')。
fn hls_attributes(line: &str) -> Option<(&str, Vec<&str>)> {
    let (tag, rest) = line.split_once(':')?;
    let mut attributes = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    for (i, ch) in rest.char_indices() {
        if ch == '"' {
            quoted = !quoted;
        }
        if ch == ',' && !quoted {
            attributes.push(&rest[start..i]);
            start = i + 1;
        }
    }
    attributes.push(&rest[start..]);
    Some((tag, attributes))
}

fn map_uri_attributes(line: &str, mut rewrite: impl FnMut(&str) -> String) -> String {
    let Some((tag, attributes)) = hls_attributes(line) else {
        return line.to_string();
    };
    let mapped: Vec<String> = attributes
        .into_iter()
        .map(|attribute| {
            if let Some((key, value)) = attribute.split_once('=') {
                if key.trim() == "URI" {
                    if let Some(uri) = value
                        .trim()
                        .strip_prefix('"')
                        .and_then(|v| v.strip_suffix('"'))
                    {
                        return format!("{key}=\"{}\"", rewrite(uri));
                    }
                }
            }
            attribute.to_string()
        })
        .collect();
    format!("{tag}:{}", mapped.join(","))
}

fn rewrite_uri_attr(line: &str, prefix: &str) -> String {
    map_uri_attributes(line, |uri| format!("{prefix}/seg?u={}", enc(uri)))
}

/// 取 m3u8 并把 key / 子列表 / 分片地址改写到本地协议。
pub async fn load_playlist(url: &str, prefix: &str) -> Result<Arc<String>, String> {
    let cache_key = format!("{prefix}|{url}");
    if let Some(hit) = PL_CACHE.lock().unwrap().get(&cache_key).cloned() {
        return Ok(hit);
    }
    let (_, bytes) = fetch_bytes(url).await?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "播放列表不是 UTF-8 文本")?;
    if !text.trim_start_matches('\u{feff}').starts_with("#EXTM3U") {
        return Err("响应不是 HLS 播放列表".into());
    }
    let arc = Arc::new(rewrite_playlist(url, text, prefix));
    cache_put(&PL_CACHE, cache_key, arc.clone(), PL_CACHE_MAX);
    Ok(arc)
}

fn rewrite_playlist(url: &str, text: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(text.len() + 512);
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.trim_end();
        if line.is_empty() {
            out.push('\n');
            continue;
        }
        if line.starts_with('#') {
            // 禁用可派生 URL 的内容引导；DATERANGE 保留时间线/SCTE-35 元数据。
            if line.starts_with("#EXT-X-CONTENT-STEERING:") {
                continue;
            }
            if line.starts_with("#EXT-X-DATERANGE:") {
                if let Some((tag, attributes)) = hls_attributes(line) {
                    let safe: Vec<&str> = attributes
                        .into_iter()
                        .filter(|attribute| {
                            let key = attribute
                                .split('=')
                                .next()
                                .unwrap_or("")
                                .trim()
                                .to_ascii_uppercase();
                            !key.contains("URI") && key != "X-ASSET-LIST"
                        })
                        .collect();
                    out.push_str(&format!("{tag}:{}\n", safe.join(",")));
                }
                continue;
            }
            if line.contains("URI=\"") {
                // KEY/MAP/MEDIA/SESSION-KEY/PART/PRELOAD-HINT 等 URI 都必须经过目标检查。
                let absolute = absolutize_uri_in_attr(url, line);
                out.push_str(&rewrite_uri_attr(&absolute, prefix));
            } else {
                out.push_str(line);
            }
        } else {
            let absolute = absolutize(url, line);
            out.push_str(&format!("{prefix}/seg?u={}", enc(&absolute)));
        }
        out.push('\n');
    }

    out
}

fn absolutize_uri_in_attr(base: &str, line: &str) -> String {
    map_uri_attributes(line, |uri| absolutize(base, uri))
}

/// 加载分片或 AES Key（带内存缓存，避免拖动进度条时重复拉取同一 Key 或分片导致卡顿）。
pub async fn load_segment(url: &str) -> Result<(Option<String>, Arc<Vec<u8>>), String> {
    if let Some((ctype, hit)) = KEY_CACHE.lock().unwrap().get(url).cloned() {
        return Ok((Some(ctype), hit));
    }
    if let Some((ctype, hit)) = SEG_CACHE.lock().unwrap().get(url).cloned() {
        return Ok((Some(ctype), hit));
    }
    let (ctype, bytes) = fetch_bytes(url).await?;
    let mime = ctype.clone().unwrap_or_else(|| {
        let p = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
        if p.ends_with(".ts") {
            "video/mp2t".to_string()
        } else if p.ends_with(".m4s") || p.ends_with(".mp4") {
            "video/mp4".to_string()
        } else {
            "application/octet-stream".to_string()
        }
    });
    let len = bytes.len();
    let arc = Arc::new(bytes);
    if len <= 65536 {
        cache_put(&KEY_CACHE, url.to_string(), (mime.clone(), arc.clone()), KEY_CACHE_MAX);
    } else if len <= SEG_CACHE_MAX_BYTES {
        cache_put(&SEG_CACHE, url.to_string(), (mime.clone(), arc.clone()), SEG_CACHE_MAX);
    }
    Ok((Some(mime), arc))
}

/// 清空封面 / 播放列表 / 分片内存缓存
pub fn clear_caches() {
    if let Ok(mut g) = IMG_CACHE.lock() { g.clear(); }
    if let Ok(mut g) = PL_CACHE.lock() { g.clear(); }
    if let Ok(mut g) = KEY_CACHE.lock() { g.clear(); }
    if let Ok(mut g) = SEG_CACHE.lock() { g.clear(); }
}

/* ───────────────────────── 本地已下载视频 ───────────────────────── */

/// 单次本地协议响应允许的最大字节数。
///
/// Tauri 安卓端会把整个响应体复制成 Java `byte[]`（RustWebViewClient.shouldInterceptRequest），
/// 实测单集缓存文件可达 500MB+，一次性返回会直接 java.lang.OutOfMemoryError 闪退。
/// 因此统一按 4MB 分块；播放器会依据 Content-Range 继续请求后续区间。
const LOCAL_CHUNK: u64 = 4 * 1024 * 1024;
/// TS 定长包长度（HLS 分片拼接产物）。
const TS_PACKET_LEN: u64 = 188;
/// TS 分段边界搜索窗口：在目标偏移附近寻找 PES 起始包（保证每段可独立解复用）。
const TS_BOUNDARY_WINDOW: u64 = 256 * 1024;
/// TS 分片目标长度：比单次响应上限小一个搜索窗口，
/// 保证即使边界在窗口末尾命中，分片长度也不会超过 [`LOCAL_CHUNK`] 而被截断。
const TS_SEGMENT_TARGET: u64 = LOCAL_CHUNK - TS_BOUNDARY_WINDOW;

/// 校验并规范化本地文件路径：必须位于下载目录内且是普通文件。
/// 返回（规范路径，文件大小）；错误码用于直接回应协议请求（404 不存在 / 403 越权）。
fn checked_local_file(path: &str, root: &Path) -> Result<(std::path::PathBuf, u64), u16> {
    let Ok(target) = std::fs::canonicalize(path) else {
        return Err(404);
    };
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if !target.starts_with(&root) || !target.is_file() {
        return Err(403);
    }
    let total = std::fs::metadata(&target).map(|m| m.len()).map_err(|_| 404u16)?;
    Ok((target, total))
}

/// 判断本地下载文件的容器：TS（HLS TS 分片拼接）无法被 <video> 原生解码，需要经本地 HLS 播放；
/// 其余（fMP4 合并产物）可以直接交给 <video>。
pub fn container_of(path: &Path) -> &'static str {
    use std::io::Read;
    let Ok(mut file) = std::fs::File::open(path) else {
        return "mp4";
    };
    let mut head = [0u8; 376];
    let Ok(n) = file.read(&mut head) else {
        return "mp4";
    };
    // TS 是 188 字节定长包，包首同步字节 0x47：连续校验前两个包
    if n >= 376 && head[0] == 0x47 && head[188] == 0x47 {
        return "ts";
    }
    "mp4"
}

/// 从单个 TS 包解析 PES 头里的 PTS（90kHz）。只处理带 PES 起始标志的包。
fn ts_packet_pts(packet: &[u8]) -> Option<u64> {
    if packet.len() < 188 || packet[0] != 0x47 || packet[1] & 0x40 == 0 {
        return None;
    }
    let mut offset = 4;
    // 有自适应字段时，负载从自适应字段之后开始
    let adaptation = (packet[3] >> 4) & 0x03;
    if adaptation & 0x02 != 0 {
        offset += 1 + packet[4] as usize;
    }
    let payload = packet.get(offset..)?;
    if payload.len() < 14 || payload[0] != 0 || payload[1] != 0 || payload[2] != 1 {
        return None;
    }
    if payload[7] & 0x80 == 0 {
        return None; // 该 PES 没有 PTS
    }
    // PTS 为 33 位，按 90kHz 计数
    let pts = ((payload[9] as u64 & 0x0E) << 29)
        | (payload[10] as u64) << 22
        | ((payload[11] as u64 & 0xFE) << 14)
        | (payload[12] as u64) << 7
        | (payload[13] as u64 >> 1);
    Some(pts)
}

/// 扫描 TS 文件首尾 PES 的 PTS，返回（首个 PTS，最后一个 PTS），单位 90kHz。
fn ts_pts_span(path: &Path) -> Option<(u64, u64)> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let total = file.metadata().ok()?.len();
    if total < TS_PACKET_LEN {
        return None;
    }
    // 首尾各读 1MB：足够覆盖多个 188 字节包，又不会把整集读进内存
    let window = 1024 * 1024u64;
    let mut head = vec![0u8; window.min(total) as usize];
    file.read_exact(&mut head).ok()?;
    let first = head.chunks_exact(TS_PACKET_LEN as usize).find_map(ts_packet_pts)?;

    let tail_len = window.min(total) as usize;
    let mut tail = vec![0u8; tail_len];
    file.seek(SeekFrom::End(-(tail_len as i64))).ok()?;
    file.read_exact(&mut tail).ok()?;
    // 尾部窗口可能不是从包边界开始，先对齐到 188 字节
    let last = tail[tail.len() % TS_PACKET_LEN as usize..]
        .chunks_exact(TS_PACKET_LEN as usize)
        .filter_map(ts_packet_pts)
        .last()?;
    if last <= first {
        return None;
    }
    Some((first, last))
}

/// 扫描 TS 文件首尾 PES 的 PTS，得到时长（秒）。仅测试与分段估算使用。
#[cfg(test)]
fn ts_duration(path: &Path) -> Option<f64> {
    let (first, last) = ts_pts_span(path)?;
    Some((last - first) as f64 / 90_000.0)
}

/// 一集本地 TS 视频的 HLS 分片：字节区间 + 估算时长（秒）。
struct TsSegment {
    offset: u64,
    length: u64,
    duration: f64,
}

/// 从 `from` 起在窗口内寻找下一个可独立解复用的分段起点（带 PTS 的 PES 起始包）。
/// 返回（绝对偏移，相对首个 PTS 的 PTS）；找不到返回 None（调用方按字节比例兜底）。
fn find_ts_boundary(file: &mut std::fs::File, from: u64, total: u64, first_pts: u64) -> Option<(u64, u64)> {
    use std::io::{Read, Seek, SeekFrom};
    if from >= total {
        return None;
    }
    // 对齐到 188 字节包边界，避免从半个包开始
    let aligned = from - from % TS_PACKET_LEN;
    file.seek(SeekFrom::Start(aligned)).ok()?;
    let want = TS_BOUNDARY_WINDOW.min(total - aligned) as usize;
    let mut buf = vec![0u8; want];
    file.read_exact(&mut buf).ok()?;
    for (i, packet) in buf.chunks_exact(TS_PACKET_LEN as usize).enumerate() {
        if let Some(pts) = ts_packet_pts(packet) {
            return Some((aligned + i as u64 * TS_PACKET_LEN, pts.saturating_sub(first_pts)));
        }
    }
    None
}

/// 把 TS 拼接文件切成约 [`LOCAL_CHUNK`] 大小的 HLS 分片。
///
/// 段首尽量对齐到带 PTS 的 PES 起始包，保证 hls.js 能逐段独立解复用；
/// 每段时长用相邻段首 PTS 差估算，缺少 PTS 时按字节占比兜底。
/// 全程只读首尾与分段边界附近的小窗口，不会把整集（可能数百 MB）读进内存。
fn ts_segments(path: &Path) -> Option<Vec<TsSegment>> {
    let total = std::fs::metadata(path).ok()?.len();
    if total < TS_PACKET_LEN {
        return None;
    }
    let (first_pts, last_pts) = ts_pts_span(path)?;
    let total_duration = (last_pts - first_pts) as f64 / 90_000.0;
    let mut file = std::fs::File::open(path).ok()?;

    let mut bounds: Vec<(u64, Option<u64>)> = vec![(0, Some(0))];
    let mut target = TS_SEGMENT_TARGET;
    while target < total {
        match find_ts_boundary(&mut file, target, total, first_pts) {
            Some((offset, pts)) if offset > bounds.last().map(|b| b.0).unwrap_or(0) => {
                bounds.push((offset, Some(pts)));
                target = offset + TS_SEGMENT_TARGET;
            }
            _ => {
                // 窗口内没有 PES 起始包：按 188 字节包边界切分，时长改用字节比例估算
                let aligned = target - target % TS_PACKET_LEN;
                let prev = bounds.last().map(|b| b.0).unwrap_or(0);
                if aligned <= prev {
                    break;
                }
                bounds.push((aligned, None));
                target = aligned + TS_SEGMENT_TARGET;
            }
        }
    }

    let mut segments = Vec::with_capacity(bounds.len());
    for (i, &(offset, pts)) in bounds.iter().enumerate() {
        let end = bounds.get(i + 1).map(|b| b.0).unwrap_or(total);
        let duration = match (pts, bounds.get(i + 1).and_then(|b| b.1)) {
            (Some(start), Some(next)) if next > start => (next - start) as f64 / 90_000.0,
            (Some(start), _) => {
                // 最后一段或下一段缺 PTS：按剩余时长与字节占比估算
                let remain = (total_duration - start as f64 / 90_000.0).max(0.0);
                remain * (end - offset) as f64 / (total - offset).max(1) as f64
            }
            _ => 0.0,
        };
        segments.push(TsSegment { offset, length: end - offset, duration });
    }
    // PTS 缺失导致时长为 0 的段：按整集时长与字节占比兜底，避免 0 秒分片
    for seg in &mut segments {
        if seg.duration <= 0.0 {
            seg.duration = (total_duration * seg.length as f64 / total.max(1) as f64).max(0.04);
        }
    }
    Some(segments)
}

/// 本地已下载 TS 视频的 HLS 包装：按字节区间切成分片，交给 hls.js 播放。
/// 原生 `<video>` 无法解码 TS；整文件单分片又会因体积过大在安卓端 OOM，
/// 所以必须用 `#EXT-X-BYTERANGE` 让播放器按 Range 逐段拉取。
pub fn local_playlist(path: &str, root: &Path, origin: &str) -> Response<Vec<u8>> {
    let target = match checked_local_file(path, root) {
        Ok((target, _)) => target,
        Err(status) => {
            return respond(status, "text/plain", b"local file unavailable".to_vec(), "no-store")
        }
    };
    let Some(segments) = ts_segments(&target) else {
        return respond(500, "text/plain", b"local file duration unavailable".to_vec(), "no-store");
    };
    if segments.is_empty() {
        return respond(500, "text/plain", b"local file has no segment".to_vec(), "no-store");
    }
    let uri = format!("{origin}/file?p={}", enc(&target.to_string_lossy()));
    let max_duration = segments.iter().map(|s| s.duration).fold(0.0f64, f64::max);
    let mut body = String::with_capacity(256 + segments.len() * 96);
    body.push_str("#EXTM3U\n#EXT-X-VERSION:4\n#EXT-X-PLAYLIST-TYPE:VOD\n");
    body.push_str(&format!(
        "#EXT-X-TARGETDURATION:{}\n#EXT-X-MEDIA-SEQUENCE:0\n",
        max_duration.ceil().max(1.0) as u64
    ));
    for seg in &segments {
        body.push_str(&format!(
            "#EXTINF:{:.3},\n#EXT-X-BYTERANGE:{}@{}\n{}\n",
            seg.duration, seg.length, seg.offset, uri
        ));
    }
    body.push_str("#EXT-X-ENDLIST\n");
    respond(200, "application/vnd.apple.mpegurl", body.into_bytes(), "no-store")
}

/// 解析单区间 `Range: bytes=start-end`（`bytes=-N` 表示最后 N 字节）。
/// 多区间/非法范围返回 None，调用方按不可满足区间处理。
fn parse_range(header: &str, total: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') {
        return None;
    }
    let (start_raw, end_raw) = spec.split_once('-')?;
    let (start, end) = if start_raw.trim().is_empty() {
        // bytes=-N：最后 N 字节
        let n: u64 = end_raw.trim().parse().ok()?;
        (total.saturating_sub(n), total.saturating_sub(1))
    } else {
        let start: u64 = start_raw.trim().parse().ok()?;
        let end = match end_raw.trim() {
            "" => total.saturating_sub(1),
            v => v.parse::<u64>().ok()?.min(total.saturating_sub(1)),
        };
        (start, end)
    };
    if total == 0 || start > end || start >= total {
        return None;
    }
    Some((start, end))
}

/// 播放本地已下载视频（`/file?p=<绝对路径>`）。
///
/// 支持 `Range`，且**单次响应最多 [`LOCAL_CHUNK`]**：安卓端响应体会整体复制成 Java 数组，
/// 大文件一次返回会直接 OOM 闪退；客户端会依据 206 + Content-Range 继续请求后续区间。
/// `root` 是下载目录：只允许读取它内部的文件，防止协议参数诱导读取任意路径。
pub fn local_file(path: &str, range: Option<&str>, root: &Path) -> Response<Vec<u8>> {
    let (target, total) = match checked_local_file(path, root) {
        Ok(entry) => entry,
        Err(status) => {
            return respond(status, "text/plain", b"local file unavailable".to_vec(), "no-store")
        }
    };
    if total == 0 {
        return respond(200, "video/mp4", Vec::new(), "no-store");
    }
    let (start, requested_end) = match range {
        Some(header) => match parse_range(header, total) {
            Some((start, end)) => (start, end),
            // 区间越界 / 多区间：按规范回 416，避免播放器误判文件长度
            None => {
                let mut resp = respond(416, "text/plain", Vec::new(), "no-store");
                if let Ok(value) = format!("bytes */{total}").parse() {
                    resp.headers_mut().insert("Content-Range", value);
                }
                return resp;
            }
        },
        None => (0, total - 1),
    };
    let end = requested_end.min(start.saturating_add(LOCAL_CHUNK - 1)).min(total - 1);
    let partial = start > 0 || end < total - 1;
    let len = end - start + 1;
    let mut body = Vec::with_capacity(len as usize);
    {
        use std::io::{Read, Seek, SeekFrom};
        let Ok(mut file) = std::fs::File::open(&target) else {
            return respond(404, "text/plain", b"local file not found".to_vec(), "no-store");
        };
        if file.seek(SeekFrom::Start(start)).is_err() || file.take(len).read_to_end(&mut body).is_err() {
            return respond(500, "text/plain", b"local file read failed".to_vec(), "no-store");
        }
    }
    // TS 交给 hls.js 作为分片读取；其余（fMP4）按 mp4 播放
    let ctype = if container_of(&target) == "ts" { "video/mp2t" } else { "video/mp4" };
    let status = if partial { 206 } else { 200 };
    let mut resp = Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
        .header("Content-Type", ctype)
        .header("Content-Length", len.to_string())
        .header("Accept-Ranges", "bytes")
        .header("X-Content-Type-Options", "nosniff")
        .header("Access-Control-Expose-Headers", "Content-Length, Content-Type, Accept-Ranges, Content-Range")
        .header("Cache-Control", "no-store")
        .body(body)
        .unwrap_or_else(|_| Response::new(Vec::new()));
    if partial {
        if let Ok(value) = format!("bytes {start}-{end}/{total}").parse() {
            resp.headers_mut().insert("Content-Range", value);
        }
    }
    resp
}

/* ───────────────────────── 协议响应 ───────────────────────── */

fn respond(status: u16, ctype: &str, body: Vec<u8>, cache: &str) -> Response<Vec<u8>> {
    let len = body.len().to_string();
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
        .header("Content-Type", ctype)
        .header("Content-Length", len)
        .header("Accept-Ranges", "bytes")
        .header("X-Content-Type-Options", "nosniff")
        .header("Access-Control-Expose-Headers", "Content-Length, Content-Type, Accept-Ranges")
        .header("Cache-Control", cache)
        .body(body)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

/// 主清单的子清单也经 /seg 返回：必须继续改写，不能把内层 URL 原样交给播放器。
fn segment_response(
    target: &str,
    ctype: Option<&str>,
    bytes: Vec<u8>,
    origin: &str,
) -> Response<Vec<u8>> {
    let playlist = ctype.is_some_and(|t| t.to_ascii_lowercase().contains("mpegurl"))
        || bytes.starts_with(b"#EXTM3U")
        || bytes.starts_with(b"\xef\xbb\xbf#EXTM3U");
    if playlist {
        return match std::str::from_utf8(&bytes) {
            Ok(text) => respond(
                200,
                "application/vnd.apple.mpegurl",
                rewrite_playlist(target, text, origin).into_bytes(),
                // Rewriting nested URIs does not require disabling the upstream cache policy.
                "public, max-age=3600",
            ),
            Err(_) => respond(
                502,
                "text/plain",
                b"invalid playlist encoding".to_vec(),
                "no-store",
            ),
        };
    }
    respond(
        200,
        ctype.unwrap_or("application/octet-stream"),
        bytes,
        "public, max-age=3600",
    )
}

/// 统一入口：`<LOCAL_ORIGIN>/img?u=` / `hls?u=` / `seg?u=`
///
/// `origin` 是本平台自定义协议的完整基址，见 [`LOCAL_ORIGIN`]；用于改写 m3u8 里的
/// 分片与 key 地址。正常情况下调用方直接传 [`LOCAL_ORIGIN`]。
pub async fn handle(path: &str, query: &str, origin: &str) -> Response<Vec<u8>> {
    let target = query
        .split('&')
        .find_map(|kv| kv.strip_prefix("u="))
        .map(dec)
        .unwrap_or_default();

    if target.is_empty() {
        return respond(400, "text/plain", b"missing u".to_vec(), "no-store");
    }

    let started = std::time::Instant::now();
    let route = match path {
        "/img" => "image",
        "/hls" => "playlist",
        "/seg" => "segment_or_key",
        _ => "unknown",
    };
    crate::playback_log::record(
        "proxy.begin",
        serde_json::json!({"route": route, "resource": crate::playback_log::resource_id(&target)}),
    );
    let response = match path {
        "/img" => match load_image(&target).await {
            Ok((kind, bytes)) => {
                respond(200, &kind, bytes.as_ref().clone(), "public, max-age=86400")
            }
            Err(e) => respond(502, "text/plain", e.into_bytes(), "no-store"),
        },
        "/hls" => match load_playlist(&target, origin).await {
            Ok(text) => respond(
                200,
                "application/vnd.apple.mpegurl",
                text.as_bytes().to_vec(),
                "no-store",
            ),
            Err(e) => respond(502, "text/plain", e.into_bytes(), "no-store"),
        },
        "/seg" => match load_segment(&target).await {
            Ok((ctype, bytes)) => {
                segment_response(&target, ctype.as_deref(), bytes.as_ref().clone(), origin)
            }
            Err(e) => respond(502, "text/plain", e.into_bytes(), "no-store"),
        },
        _ => respond(404, "text/plain", b"not found".to_vec(), "no-store"),
    };
    crate::playback_log::record(
        "proxy.end",
        serde_json::json!({"route": route, "resource": crate::playback_log::resource_id(&target), "status": response.status().as_u16(), "bytes": response.body().len(), "elapsed_ms": started.elapsed().as_millis() as u64}),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dateranges_keep_timing_and_scte_metadata_but_drop_external_resources() {
        let line = "#EXTM3U\n#EXT-X-DATERANGE:ID=\"event\",START-DATE=\"2026-11-07T00:00:00Z\",DURATION=4,SCTE35-OUT=0xFC,X-TEXT=\"a,b\",X-ASSET-URI=\"https://evil.example/ad\",X-ASSET-LIST=\"https://evil.example/list.json\"\n";
        let out = rewrite_playlist("https://cdn.example/master.m3u8", line, LOCAL_ORIGIN);
        assert!(out.contains("DURATION=4,SCTE35-OUT=0xFC,X-TEXT=\"a,b\""));
        assert!(out.contains("START-DATE="));
        assert!(!out.contains("evil.example") && !out.contains("X-ASSET"));
    }

    #[test]
    fn every_uri_attribute_is_rewritten_without_splitting_quoted_commas() {
        let line = "#EXT-X-MEDIA:NAME=\"audio,main\",URI=\"first.m3u8\",URI=\"second.m3u8\"";
        let absolute = absolutize_uri_in_attr("https://cdn.example/master.m3u8", line);
        let rewritten = rewrite_uri_attr(&absolute, LOCAL_ORIGIN);
        assert_eq!(
            rewritten.matches(&format!("{LOCAL_ORIGIN}/seg?u=")).count(),
            2
        );
        assert!(rewritten.contains("NAME=\"audio,main\""));
        assert!(!rewritten.contains("URI=\"https://"));
    }

    #[test]
    fn nested_playlists_and_alternate_uris_stay_behind_proxy() {
        let text = "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,URI=\"audio/list.m3u8\"\n#EXT-X-SESSION-KEY:METHOD=AES-128,URI=\"http://127.0.0.1/key\"\n#EXT-X-PART:DURATION=1,URI=\"part.ts\"\nvariant/list.m3u8\n";
        let response = segment_response(
            "https://cdn.example/master.m3u8",
            Some("application/octet-stream"),
            text.as_bytes().to_vec(),
            LOCAL_ORIGIN,
        );
        let body = std::str::from_utf8(response.body()).unwrap();
        assert_eq!(body.matches(&format!("{LOCAL_ORIGIN}/seg?u=")).count(), 4);
        assert!(!body.contains("URI=\"http://127.0.0.1"));
        assert!(body.contains("https%3A%2F%2Fcdn%2Eexample%2Faudio%2Flist%2Em3u8"));
        assert_eq!(
            response.headers()["Content-Type"],
            "application/vnd.apple.mpegurl"
        );
        assert_eq!(response.headers()["X-Content-Type-Options"], "nosniff");
        assert!(!response
            .headers()
            .contains_key("Access-Control-Allow-Origin"));
        let optional = rewrite_playlist("https://cdn.example/list.m3u8",
            "#EXTM3U\n#EXT-X-CONTENT-STEERING:SERVER-URI=\"https://other.example/list.json\"\n#EXT-X-DATERANGE:ID=\"ad\",X-ASSET-LIST=\"http://127.0.0.1/assets\"\nsegment.ts\n", LOCAL_ORIGIN);
        assert!(!optional.contains("CONTENT-STEERING") && !optional.contains("X-ASSET-LIST"));
        assert!(optional.contains("#EXT-X-DATERANGE:ID=\"ad\""));
        let bom = segment_response(
            "https://cdn.example/list.m3u8",
            None,
            b"\xef\xbb\xbf#EXTM3U\nsegment.ts\n".to_vec(),
            LOCAL_ORIGIN,
        );
        assert!(bom.body().starts_with(b"#EXTM3U\n"));
    }

    #[test]
    fn range_header_parsing_covers_common_forms() {
        assert_eq!(parse_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(parse_range("bytes=100-", 1000), Some((100, 999)));
        assert_eq!(parse_range("bytes=-100", 1000), Some((900, 999)));
        // 结束位置超出文件长度时按文件末尾截断
        assert_eq!(parse_range("bytes=0-9999", 1000), Some((0, 999)));
        // 起点越界 / 倒序 / 多区间 / 非 bytes 单位：按整文件响应
        assert_eq!(parse_range("bytes=1000-", 1000), None);
        assert_eq!(parse_range("bytes=5-2", 1000), None);
        assert_eq!(parse_range("bytes=0-10,20-30", 1000), None);
        assert_eq!(parse_range("items=0-10", 1000), None);
        assert_eq!(parse_range("bytes=0-10", 0), None);
    }

    #[test]
    fn local_file_serves_ranges_and_rejects_outside_paths() {
        let root = std::env::temp_dir().join(format!("hghub-media-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("demo_第1集.mp4");
        std::fs::write(&file, b"0123456789").unwrap();
        let path = file.to_string_lossy().to_string();

        // 整文件
        let full = local_file(&path, None, &root);
        assert_eq!(full.status(), 200);
        assert_eq!(full.body().as_slice(), b"0123456789");
        // 区间：206 + Content-Range，只返回请求的那一段
        let part = local_file(&path, Some("bytes=2-4"), &root);
        assert_eq!(part.status(), 206);
        assert_eq!(part.body().as_slice(), b"234");
        assert_eq!(part.headers()["Content-Range"], "bytes 2-4/10");
        // 文件不存在
        let missing = local_file(&root.join("missing.mp4").to_string_lossy(), None, &root);
        assert_eq!(missing.status(), 404);
        // 下载目录之外的文件不允许通过协议读取
        let outside = std::env::temp_dir().join(format!("hghub-media-outside-{}.mp4", std::process::id()));
        std::fs::write(&outside, b"secret").unwrap();
        let denied = local_file(&outside.to_string_lossy(), None, &root);
        assert_eq!(denied.status(), 403);

        let _ = std::fs::remove_file(&file);
        let _ = std::fs::remove_file(&outside);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 构造一个只含 PES 头与 PTS 的最小 TS 包（188 字节），用于验证容器识别与时长扫描。
    fn make_ts_packet(pts: u64) -> Vec<u8> {
        let mut pkt = vec![0xFFu8; 188];
        pkt[0] = 0x47;
        pkt[1] = 0x41; // PUSI=1，PID=0x100
        pkt[2] = 0x00;
        pkt[3] = 0x10; // 仅负载，无自适应字段
        pkt[4..7].copy_from_slice(&[0, 0, 1]); // PES 起始码
        pkt[7] = 0xE0; // 视频流
        pkt[10] = 0x80;
        pkt[11] = 0x80; // 带 PTS
        pkt[12] = 5; // PES 头数据长度
        pkt[13] = 0x21 | (((pts >> 30) as u8 & 0x07) << 1);
        pkt[14] = ((pts >> 22) & 0xFF) as u8;
        pkt[15] = (((pts >> 15) & 0x7F) as u8) << 1 | 1;
        pkt[16] = ((pts >> 7) & 0xFF) as u8;
        pkt[17] = ((pts & 0x7F) as u8) << 1 | 1;
        pkt
    }

    #[test]
    fn ts_container_is_detected_and_wrapped_into_local_playlist() {
        let root = std::env::temp_dir().join(format!("hghub-ts-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("demo_第1集.mp4");
        let mut bytes = make_ts_packet(90_000);
        bytes.extend(make_ts_packet(900_000)); // 首尾 PTS 相差 9 秒
        std::fs::write(&file, &bytes).unwrap();

        assert_eq!(container_of(&file), "ts");
        assert!((ts_duration(&file).unwrap() - 9.0).abs() < 0.001);

        // TS 会被包装成带字节区间的 VOD 播放列表（避免整集大文件一次返回 OOM）
        let playlist = local_playlist(&file.to_string_lossy(), &root, LOCAL_ORIGIN);
        assert_eq!(playlist.status(), 200);
        let body = std::str::from_utf8(playlist.body()).unwrap();
        assert!(body.starts_with("#EXTM3U"));
        assert!(body.contains("#EXTINF:9.000,"));
        assert!(body.contains("#EXT-X-BYTERANGE:376@0"));
        assert!(body.contains("#EXT-X-ENDLIST"));
        assert!(body.contains(&format!("{LOCAL_ORIGIN}/file?p=")));

        // fMP4（ftyp）识别为 mp4：直接原生播放，不需要 HLS 包装
        let mp4 = root.join("demo_第2集.mp4");
        std::fs::write(&mp4, b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2avc1mp41").unwrap();
        assert_eq!(container_of(&mp4), "mp4");
        assert_eq!(local_playlist(&mp4.to_string_lossy(), &root, LOCAL_ORIGIN).status(), 500);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn local_file_caps_each_response_to_chunk_size() {
        let root = std::env::temp_dir().join(format!("hghub-chunk-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("big_第1集.mp4");
        let total = LOCAL_CHUNK + 1024;
        std::fs::write(&file, vec![0u8; total as usize]).unwrap();
        let path = file.to_string_lossy().to_string();

        // 无 Range 也只返回一块（安卓端整文件响应会 OOM 闪退），用 206 告知还有后续
        let first = local_file(&path, None, &root);
        assert_eq!(first.status(), 206);
        assert_eq!(first.body().len() as u64, LOCAL_CHUNK);
        let expected_range = format!("bytes 0-{}/{total}", LOCAL_CHUNK - 1);
        assert_eq!(first.headers()["Content-Range"], expected_range.as_str());
        // 开放区间同样截断到一块
        let open = local_file(&path, Some("bytes=100-"), &root);
        assert_eq!(open.status(), 206);
        assert_eq!(open.body().len() as u64, LOCAL_CHUNK);
        // 明确的小区间按请求返回
        let small = local_file(&path, Some("bytes=0-1023"), &root);
        assert_eq!(small.status(), 206);
        assert_eq!(small.body().len(), 1024);
        // 越界区间回 416
        let overflow = local_file(&path, Some("bytes=999999999-"), &root);
        assert_eq!(overflow.status(), 416);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn large_ts_is_split_into_bounded_byte_range_segments() {
        let root = std::env::temp_dir().join(format!("hghub-ts-split-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("big_第1集.mp4");
        // 生成略大于一个分块上限的 TS（每包都带 PUSI+PTS，PTS 按 30fps 递增）
        let packets = (LOCAL_CHUNK as usize / 188) + 200;
        let mut bytes = Vec::with_capacity(packets * 188);
        for i in 0..packets {
            bytes.extend(make_ts_packet(90_000 + i as u64 * 3_000));
        }
        std::fs::write(&file, &bytes).unwrap();

        let segments = ts_segments(&file).unwrap();
        assert!(segments.len() >= 2, "大文件必须切分成多段");
        assert_eq!(segments[0].offset, 0);
        // 区间必须首尾相接且完整覆盖文件
        let mut expected = 0u64;
        for seg in &segments {
            assert_eq!(seg.offset, expected);
            assert!(seg.duration > 0.0);
            assert!(seg.length <= LOCAL_CHUNK);
            expected += seg.length;
        }
        assert_eq!(expected, bytes.len() as u64);

        let playlist = local_playlist(&file.to_string_lossy(), &root, LOCAL_ORIGIN);
        let body = std::str::from_utf8(playlist.body()).unwrap();
        assert!(body.contains("#EXT-X-BYTERANGE:"));
        assert!(body.matches("#EXT-X-BYTERANGE:").count() >= 2);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 联网测试：默认跳过，手动跑 `cargo test --lib -- --ignored`。
    /// 依赖上游 `/api/videos/117/play` 返回的实时播放地址。
    #[tokio::test]
    #[ignore = "联网测试：依赖上游实时播放地址，手动用 --ignored 运行"]
    async fn live_play_chain() {
        use crate::net::edge;
        let play = edge(
            &crate::net::base(),
            "GET",
            "/api/videos/117/play?ep=3&page_texts=0",
            None,
            None,
        )
        .await
        .expect("play api");
        let url = play["video_url"].as_str().expect("video_url").to_string();
        println!("play url: {}", &url[..url.len().min(90)]);
        let (_, bytes) = fetch_bytes(&url).await.expect("fetch playlist");
        let text = String::from_utf8_lossy(&bytes);
        println!(
            "raw playlist len={} head={}",
            text.len(),
            &text[..text.len().min(160)]
        );
        let q = format!("u={}", enc(&url));
        let resp = handle("/hls", &q, LOCAL_ORIGIN).await;
        let body = String::from_utf8_lossy(resp.body()).to_string();
        println!("proxied status={} len={}", resp.status(), body.len());
        assert!(body.contains("#EXTM3U"));
        // 取一个分片验证
        let seg_line = body
            .lines()
            .find(|l| !l.starts_with('#') && l.contains("/seg?u="))
            .expect("seg line")
            .to_string();
        println!("seg line: {}", &seg_line[..seg_line.len().min(120)]);
        let seg_q = seg_line.split("?u=").nth(1).unwrap();
        let seg = handle("/seg", &format!("u={seg_q}"), LOCAL_ORIGIN).await;
        println!("segment status={} len={}", seg.status(), seg.body().len());
        assert_eq!(seg.status(), 200);
        assert!(seg.body().len() > 1000);
    }

    /// 离线回归：不再依赖带 auth_key 时效的真实上游地址（旧地址已过期，会 403）。
    /// 与真实播放列表同构：带签名的分片地址 + 加密 KEY + 相对路径分片。
    #[test]
    fn playlist_rewrite_works() {
        let base = "https://cdn.example/videos5/abc/abc.m3u8?auth_key=9999999999-0-0-deadbeef&v=3&via=hgdj";
        let text = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin?auth_key=9999999999-0-0-deadbeef\"\n#EXTINF:4,\nseg-1.ts?auth_key=9999999999-0-0-deadbeef\n";
        let body = rewrite_playlist(base, text, LOCAL_ORIGIN);

        assert!(body.contains("#EXTM3U"), "not a playlist: {body}");
        assert!(
            body.contains(&format!("{LOCAL_ORIGIN}/seg?u=")),
            "segments not rewritten: {body}"
        );
        // 分片必须绝对化到源站，并保留签名查询串。
        assert!(
            body.contains("https%3A%2F%2Fcdn%2Eexample%2Fvideos5%2Fabc%2Fseg%2D1%2Ets%3Fauth%5Fkey%3D"),
            "segment not absolutized with query: {body}"
        );
        // 加密 KEY 也要走本地代理，否则 hls.js 会直接打源站被 CORS 拦住。
        assert!(
            body.contains("URI=\"") && body.contains("%2Fkey%2Ebin%3Fauth%5Fkey%3D"),
            "key uri not rewritten: {body}"
        );
        assert!(!body.contains("URI=\"key.bin"), "key uri left relative");
    }

    /// 离线回归：用已知明文 + 项目内置 key/IV 构造密文，验证解密、去填充与类型识别。
    /// 真实封面抓取那条仍保留为 `#[ignore]` 联网测试。
    #[test]
    fn cover_decrypt_roundtrip() {
        use aes::cipher::BlockEncrypt;

        let plain = b"\xFF\xD8\xFF\xE0cover-payload-for-test".to_vec();
        let mut buf = plain.clone();
        let pad = 16 - plain.len() % 16;
        buf.extend(std::iter::repeat_n(pad as u8, pad));

        let cipher = Aes128::new_from_slice(IMG_KEY).expect("key");
        let mut prev = [0u8; 16];
        prev.copy_from_slice(IMG_IV);
        let mut encrypted = Vec::with_capacity(buf.len());
        for chunk in buf.chunks(16) {
            let mut block = [0u8; 16];
            block.copy_from_slice(chunk);
            for i in 0..16 {
                block[i] ^= prev[i];
            }
            let mut out_block = block;
            cipher.encrypt_block((&mut out_block).into());
            encrypted.extend_from_slice(&out_block);
            prev = out_block;
        }

        let decrypted = aes_cbc_decrypt(&encrypted).expect("decrypt");
        let stripped = strip_padding(decrypted);
        assert_eq!(stripped, plain);
        assert_eq!(image_kind(&stripped), Some("image/jpeg"));
    }

    /// 联网测试：默认跳过。封面地址带时效签名，不能硬编码进仓库，
    /// 需要用当次上游返回的地址显式传入：
    /// `HGHUB_TEST_COVER_URL='https://…?auth_key=…' cargo test --lib -- --ignored`
    #[tokio::test]
    #[ignore = "联网测试：需要 HGHUB_TEST_COVER_URL，手动用 --ignored 运行"]
    async fn cover_decrypt_works() {
        let url = std::env::var("HGHUB_TEST_COVER_URL")
            .expect("需要设置 HGHUB_TEST_COVER_URL 为当前有效的封面地址");
        match load_image(&url).await {
            Ok((kind, bytes)) => {
                println!("kind={kind} len={}", bytes.len());
                assert!(kind.starts_with("image/"));
            }
            Err(e) => panic!("image failed: {e}"),
        }
    }
}
