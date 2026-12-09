//! 线路（数据源）：固定线路 + 地址发布页上的镜像线路。
//!
//! 上游只是域名在变，请求链路与数据模型完全一致，所以「切线路」等价于换 `net::base()`。
//! 镜像地址来自 <https://huang-guo.pages.dev/>：那个页面本身是空壳，真正的清单在
//! `publish.js` 里（`var urls` 域名数组 + `var subdomains` 子域数组，页面自己随机拼）。
//!
//! 2026-11-17：旧发布页 `huangguoai.pages.dev` 已下线，官方迁到 `huang-guo.pages.dev`；
//! 镜像根域名也轮换为 `fvlelaqt.cc` / `bmikbxhi.cc`（从新 publish.js 自动读取，无需改代码）。
//! 固定线路的 `huangguoai.com` / `.ai` 仍是官方声明的不变地址，但大陆网络通常需代理。

use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// 固定线路：写死在客户端里，不依赖任何外部页面。
/// 2026-11-27：`huangguoai.ai` 已改为静态导航页，移除出业务线路列表。
pub const FIXED: [(&str, &str); 1] = [("固定线路（官方主站）", "https://huangguoai.com")];

const PUBLISH_PAGE: &str = "https://huang-guo.pages.dev/";
const FALLBACK_NAV_PAGE: &str = "https://huangguoai.ai/";
const SEED_MIRROR_DOMAINS: [&str; 2] = ["qxeylvrkf.cc", "hvgbwwrxd.cc"];
const DEFAULT_SUBDOMAINS: [&str; 19] = [
    "thu", "pku", "fdu", "sjtu", "zju", "nju", "xmu", "sysu", "whu", "jlu", "scu", "ruc", "bnu",
    "nku", "tju", "sdu", "hust", "xjtu", "hit",
];
/// 镜像列表上限（子域 × 域名是笛卡尔积，界面只展示这么多）
const MIRROR_MAX: usize = 60;
/// 单条线路探测超时
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);
/// 同时探测的线路条数（逐条完成后立即补位，避免慢线路拖住整批）
const PROBE_CONCURRENCY: usize = 6;

pub fn fixed() -> Value {
    json!(FIXED
        .iter()
        .map(|(name, url)| json!({ "name": name, "url": url }))
        .collect::<Vec<_>>())
}

fn build_mirror_items(domains: Vec<String>, subs: Vec<String>) -> Vec<Value> {
    let mut items: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    'outer: for domain in domains {
        let domain = domain.trim_end_matches('/').to_string();
        if domain.is_empty() {
            continue;
        }
        let hosts: Vec<String> = if subs.is_empty() {
            vec![domain.clone()]
        } else {
            subs.iter().map(|s| format!("{s}.{domain}")).collect()
        };
        for host in hosts {
            if !seen.insert(host.clone()) {
                continue;
            }
            items.push(json!({ "url": format!("https://{host}"), "host": host }));
            if items.len() >= MIRROR_MAX {
                break 'outer;
            }
        }
    }
    items
}

async fn mirrors_from_publish_page() -> Result<Value, String> {
    let html = get_text(PUBLISH_PAGE).await?;
    let js_rel = script_src(&html).unwrap_or_else(|| "publish.js".to_string());
    let js_url = absolute(PUBLISH_PAGE, &js_rel);
    let js = get_text(&js_url).await?;

    let domains = js_array(&js, "var urls");
    let subs = js_array(&js, "var subdomains");
    if domains.is_empty() {
        return Err("地址发布页格式有变化：没找到镜像域名".to_string());
    }

    let items = build_mirror_items(domains, subs);
    if items.is_empty() {
        return Err("地址发布页里没有可用的镜像地址".to_string());
    }

    Ok(json!({ "source": PUBLISH_PAGE, "script": js_url, "items": items }))
}

fn extract_nav_tails(html: &str) -> Vec<String> {
    let mut tails = Vec::new();
    let mut rest = html;
    let needle = "data-route-prefix-tail=\"";
    while let Some(i) = rest.find(needle) {
        let after = &rest[i + needle.len()..];
        let Some(end) = after.find('"') else {
            break;
        };
        let candidate = after[..end].trim();
        if !candidate.is_empty() && !tails.iter().any(|x| x == candidate) {
            tails.push(candidate.to_string());
        }
        rest = &after[end..];
    }
    tails
}

async fn mirrors_from_nav_page() -> Result<Value, String> {
    let html = get_text(FALLBACK_NAV_PAGE).await?;
    let tails = extract_nav_tails(&html);
    if tails.is_empty() {
        return Err("备用导航页未包含镜像根域名".to_string());
    }
    let subs = DEFAULT_SUBDOMAINS.iter().map(|s| s.to_string()).collect();
    let items = build_mirror_items(tails, subs);
    if items.is_empty() {
        return Err("备用导航页没有可用的镜像地址".to_string());
    }
    Ok(json!({ "source": FALLBACK_NAV_PAGE, "items": items }))
}

fn push_unique_domain(out: &mut Vec<String>, host_or_url: &str) {
    let domain = host_or_url
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .trim();
    if domain.is_empty() {
        return;
    }
    let root = match domain.split_once('.') {
        Some((first, rest)) if DEFAULT_SUBDOMAINS.contains(&first) || first.len() >= 4 && rest.contains('.') => {
            rest
        }
        _ => domain,
    };
    if !root.is_empty() && root.contains('.') && !out.iter().any(|x| x == root) {
        out.push(root.to_string());
    }
}

async fn mirrors_from_seed_entries() -> Result<Value, String> {
    let mut domains: Vec<String> = Vec::new();
    for seed_dom in SEED_MIRROR_DOMAINS {
        let origin = format!("https://thu.{seed_dom}");
        if let Ok(data) = crate::net::edge(&origin, "GET", "/api/site/entries", None, None).await {
            if let Some(arr) = data.get("entries").and_then(|e| e.as_array()) {
                for entry in arr {
                    if entry.get("key").and_then(|k| k.as_str()) == Some("latest") {
                        if let Some(u) = entry.get("url").and_then(|u| u.as_str()) {
                            push_unique_domain(&mut domains, u);
                        }
                    }
                }
            }
            if !domains.is_empty() {
                break;
            }
        }
    }
    for seed_dom in SEED_MIRROR_DOMAINS {
        push_unique_domain(&mut domains, seed_dom);
    }
    let subs = DEFAULT_SUBDOMAINS.iter().map(|s| s.to_string()).collect();
    let items = build_mirror_items(domains, subs);
    Ok(json!({ "source": "seed-entries", "items": items }))
}

/// 拉地址发布页 → 解析 publish.js → 拼出镜像地址；失败时依次回退种子站点接口、导航页与内置根域名。
pub async fn mirrors() -> Result<Value, String> {
    if let Ok(v) = mirrors_from_publish_page().await {
        return Ok(v);
    }
    if let Ok(v) = mirrors_from_seed_entries().await {
        return Ok(v);
    }
    if let Ok(v) = mirrors_from_nav_page().await {
        return Ok(v);
    }
    let items = build_mirror_items(
        SEED_MIRROR_DOMAINS.iter().map(|s| s.to_string()).collect(),
        DEFAULT_SUBDOMAINS.iter().map(|s| s.to_string()).collect(),
    );
    Ok(json!({ "source": "builtin-seed", "items": items }))
}

/// 实测线路 API 握手可用性。
pub async fn probe_api(origin: &str) -> Result<u64, (Option<u16>, String)> {
    crate::edge_crypto::probe_hello(origin, PROBE_TIMEOUT).await
}

/// 可达性探测（并发 6 条一组）。只报结果，不做自动切换。
///
/// 结果**逐条回调**：每测完一条就交给调用方（Tauri 命令据此推事件给前端），
/// 前端可以立刻显示延迟/速度并按结果重排，而不是等整批跑完再一次性刷新。
/// 返回值仍按**入参顺序**排列（事件是完成顺序），保证旧调用方的下标语义不变。
pub async fn probe_with<F: Fn(&Value)>(urls: Vec<String>, on_result: F) -> Value {
    let total = urls.len();
    let mut slots: Vec<Option<Value>> = vec![None; total];
    let mut next = 0usize;
    let mut tasks: tokio::task::JoinSet<(usize, Value)> = tokio::task::JoinSet::new();

    let spawn = |index: usize, tasks: &mut tokio::task::JoinSet<(usize, Value)>| {
        let url = urls[index].clone();
        tasks.spawn(async move { (index, probe_one(url).await) });
    };

    // 先填满并发窗口，之后「完成一条补一条」，保持窗口一直满载
    while next < total && tasks.len() < PROBE_CONCURRENCY {
        spawn(next, &mut tasks);
        next += 1;
    }

    while let Some(joined) = tasks.join_next().await {
        let Ok((index, item)) = joined else { continue };
        on_result(&item);
        slots[index] = Some(item);
        if next < total {
            spawn(next, &mut tasks);
            next += 1;
        }
    }

    json!(slots.into_iter().flatten().collect::<Vec<_>>())
}

async fn probe_one(url: String) -> Value {
    let base = url.trim_end_matches('/');
    let started = Instant::now();
    // 握手（延迟）与真实接口测速（吞吐）互不依赖，并行执行，缩短整批探测耗时
    let (latency, kbps) = tokio::join!(probe_api(base), measure_kbps(base));
    match latency {
        Ok(ms) => json!({ "url": url, "ok": true, "status": 200, "ms": ms, "kbps": kbps }),
        Err((status, e)) => {
            let ms = started.elapsed().as_millis() as u64;
            json!({ "url": url, "ok": false, "status": status, "ms": ms, "error": e })
        }
    }
}

/// 真实加载测速：拉一次真实封面图（数百 KB 的媒体载荷），用「字节 / 毫秒」估算吞吐（KB/s）。
///
/// 为什么不用小 JSON 接口：接口响应只有几百字节，吞吐被握手/RTT 主导，
/// 算出来恒为 1KB/s 量级，既反映不了带宽也没有区分度；封面图下载才是真实的拉流能力。
async fn measure_kbps(base: &str) -> Option<u64> {
    // 1. 取一条真实视频卡片的封面地址（public 快速 JSON 通道）
    let packet = json!({
        "method": "GET",
        "path": "/api/videos?page=1&size=1",
        "body": "",
        "content_type": "",
    });
    let url = format!("{base}/api/public/request");
    let referer = format!("{base}/");
    let resp = crate::net::post_json_raw(&url, Duration::from_secs(6), &packet, &[("X-HG-Public-JSON", "1")], &referer).await.ok()?;
    let data: Value = serde_json::from_str(&resp.text).ok()?;
    let mut cover = data
        .get("data")?
        .get("items")?
        .get(0)?
        .get("cover")?
        .as_str()?
        .to_string();
    if cover.is_empty() {
        return None;
    }
    // 相对地址补全 origin
    if !(cover.starts_with("http://") || cover.starts_with("https://")) {
        cover = format!("{base}{cover}");
    }

    // 2. 直连拉封面：一次请求计时，吞吐 = 字节数 / 毫秒数（1 B/ms = 1 KB/s）
    let started = Instant::now();
    let resp = crate::net::get(&cover, Duration::from_secs(8), None, Some(&referer)).await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    let elapsed = started.elapsed().as_millis().max(1) as u64;
    // 载荷太小（<2KB）时吞吐仍被 RTT 主导，测不出有效带宽，直接放弃该指标
    if bytes.len() < 2048 {
        return None;
    }
    Some(bytes.len() as u64 / elapsed)
}

async fn get_text(url: &str) -> Result<String, String> {
    let resp = crate::net::get_direct_first(url, Duration::from_secs(10)).await?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.text().await.map_err(|e| crate::net::err_text(&e))
}

/// 从 HTML 里挑出脚本地址（发布页只有一个 `publish.js?<版本>`）。
fn script_src(html: &str) -> Option<String> {
    let mut rest = html;
    while let Some(i) = rest.find("src=\"") {
        let after = &rest[i + 5..];
        let end = after.find('"')?;
        let candidate = &after[..end];
        if candidate.contains(".js") {
            return Some(candidate.to_string());
        }
        rest = &after[end..];
    }
    None
}

fn absolute(base: &str, rel: &str) -> String {
    if rel.starts_with("http://") || rel.starts_with("https://") {
        return rel.to_string();
    }
    let origin = url::Url::parse(base)
        .ok()
        .map(|u| format!("{}://{}", u.scheme(), u.host_str().unwrap_or_default()));
    match origin {
        Some(o) if rel.starts_with('/') => format!("{o}{rel}"),
        Some(o) => format!("{o}/{rel}"),
        None => rel.to_string(),
    }
}

/// 取 JS 里 `var <name> = [ ... ]` 的字符串数组（去掉行尾 `//` 注释，但保留字符串里的 `//`）。
fn js_array(src: &str, decl: &str) -> Vec<String> {
    let Some(at) = src.find(decl) else {
        return Vec::new();
    };
    let rest = &src[at..];
    let Some(open) = rest.find('[') else {
        return Vec::new();
    };
    let Some(close) = rest[open..].find(']') else {
        return Vec::new();
    };
    strip_line_comments(&rest[open + 1..open + close])
        .split(',')
        .map(|raw| {
            raw.trim()
                .trim_matches(|c: char| c == '\'' || c == '"')
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

/// 去掉 `//` 行尾注释（引号内的 `//` 是 URL，不能动）。
fn strip_line_comments(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    let mut quote: Option<char> = None;
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                out.push(c);
                if c == q {
                    quote = None;
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                    out.push(c);
                } else if c == '/' && chars.peek() == Some(&'/') {
                    for n in chars.by_ref() {
                        if n == '\n' {
                            out.push('\n');
                            break;
                        }
                    }
                } else {
                    out.push(c);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
var subdomains = [
    'thu',  // 清华
    'pku',  // 北大
];
var urls=[
	'xxbgwypx.cc/',
];
var otherUrls = [
	'https://huangguoai.pages.dev',
];
var foreverUrls = [
	  'https://huangguoai.com',
	JumpPage,
	'https://huangguoai.ai',
];
"#;

    #[test]
    fn parses_publish_js_arrays() {
        assert_eq!(js_array(SAMPLE, "var urls"), vec!["xxbgwypx.cc/"]);
        assert_eq!(js_array(SAMPLE, "var subdomains"), vec!["thu", "pku"]);
        assert_eq!(
            js_array(SAMPLE, "var foreverUrls"),
            vec![
                "https://huangguoai.com",
                "JumpPage",
                "https://huangguoai.ai"
            ]
        );
    }

    #[test]
    fn resolves_relative_script() {
        assert_eq!(
            absolute("https://huangguoai.pages.dev/", "publish.js?20261103-2"),
            "https://huangguoai.pages.dev/publish.js?20261103-2"
        );
        assert_eq!(
            absolute("https://huangguoai.pages.dev/", "/a/b.js"),
            "https://huangguoai.pages.dev/a/b.js"
        );
    }

    #[test]
    fn picks_script_src() {
        let html = r#"<link rel="stylesheet" href="publish.css?1" /><script type="text/javascript" src="publish.js?20261103-2"></script>"#;
        assert_eq!(script_src(html).as_deref(), Some("publish.js?20261103-2"));
    }

    #[test]
    fn extracts_nav_tails_uniquely() {
        let html = r#"
            <article data-go-home-route data-route-prefix-tail="qxeylvrkf.cc"></article>
            <article data-go-home-route data-route-prefix-tail="qxeylvrkf.cc"></article>
            <article data-go-home-route data-route-prefix-tail="hvgbwwrxd.cc"></article>
        "#;
        assert_eq!(
            extract_nav_tails(html),
            vec!["qxeylvrkf.cc", "hvgbwwrxd.cc"]
        );
    }

    /// 手动跑：`cargo test --lib -- --ignored lines::tests::mirrors_live -- --nocapture`
    #[tokio::test]
    #[ignore = "联网测试：请求上游镜像列表，手动用 --ignored 运行"]
    async fn mirrors_live() {
        match mirrors().await {
            Ok(v) => println!("{}", serde_json::to_string_pretty(&v).expect("json")),
            Err(e) => panic!("mirrors failed: {e}"),
        }
    }

    /// 手动跑：`cargo test --lib -- --ignored lines::tests::probe_live -- --nocapture`
    #[tokio::test]
    #[ignore = "联网测试：探测上游线路连通性，手动用 --ignored 运行"]
    async fn probe_live() {
        let urls = vec![
            "https://huangguoai.com".to_string(),
            "https://huangguoai.ai".to_string(),
            "https://thu.xxbgwypx.cc".to_string(),
        ];
        println!(
            "{}",
            serde_json::to_string_pretty(&probe_with(urls, |_| {}).await).expect("json")
        );
    }
}
