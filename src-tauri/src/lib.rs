mod api;
mod download;
mod edge_crypto;
mod lines;
mod logging;
#[cfg(target_os = "macos")]
mod macos_titlebar;
mod media;
mod mobile_ui;
mod net;
mod network_policy;
mod playback_log;
mod session;

pub use api::Api;
use tauri::Manager;

fn allowed_dev_host(host: &str) -> bool {
    if matches!(host, "localhost" | "127.0.0.1" | "::1" | "[::1]") {
        return true;
    }
    if let Some(configured) = option_env!("TAURI_DEV_HOST") {
        if host.eq_ignore_ascii_case(configured.trim()) {
            return true;
        }
    }
    std::env::var("TAURI_DEV_HOST")
        .ok()
        .is_some_and(|v| host.eq_ignore_ascii_case(v.trim()))
}

fn allowed_frontend_origin(origin: &str) -> bool {
    if matches!(
        origin,
        "tauri://localhost" | "http://tauri.localhost" | "https://tauri.localhost" | "null"
    ) {
        return true;
    }
    // 移动端开发可能使用 TAURI_DEV_HOST；严格模式下仅放行本机或显式配置的 TAURI_DEV_HOST。
    cfg!(debug_assertions)
        && url::Url::parse(origin).is_ok_and(|u| {
            u.scheme() == "http"
                && u.port() == Some(1420)
                && (!network_policy::strict_security()
                    || u.host_str().is_some_and(allowed_dev_host))
        })
}

/// reqwest 0.13（tauri-plugin-updater 传递依赖）以 `rustls-no-provider` 构建 Client：
/// 进程内必须先安装一次加密 provider，否则首次构建 Client 即 panic（启动闪退的根因）。
/// 用 OnceLock 保证幂等：多个调用点 / 多次启动只安装一次。
fn install_rustls_provider() {
    static ONCE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if ONCE.set(()).is_err() {
        return;
    }
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("安装 rustls ring 加密 provider 失败");
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 必须在任何 Client 构建（含插件内部）之前完成安装
    install_rustls_provider();
    tauri::Builder::default()
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_android_storage::init())
        .plugin(tauri_plugin_android_statusbar::init())
        .manage(Api::new())
        .setup(|app| {
            if let Ok(dir) = app.path().app_data_dir() {
                let _ = std::fs::create_dir_all(&dir);
                // 上次选择的线路（设置 → 线路）在启动时恢复
                net::bind_base(&dir);
                playback_log::bind(&dir);
                download::bind(app.handle());
                let state: tauri::State<Api> = app.state();
                state.session.bind(dir);
            }
            // macOS 主窗口在此创建：先按系统红绿灯尺寸算出居中位置（见 macos_titlebar.rs）
            #[cfg(target_os = "macos")]
            macos_titlebar::create_main_window(app)?;
            Ok(())
        })
        .plugin(
            tauri::plugin::Builder::<_, ()>::new("navigation-guard")
                .on_navigation(|_webview, url| {
                    (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
                        || allowed_frontend_origin(&url.origin().ascii_serialization())
                        || (!network_policy::strict_security()
                            && matches!(url.scheme(), "http" | "https"))
                })
                .build(),
        )
        .register_asynchronous_uri_scheme_protocol("hg", |app, request, responder| {
            let request_origin = request
                .headers()
                .get("Origin")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            // 本地已下载视频的 Range 请求：播放器拖动进度条依赖 206 分段响应
            let range_header = request
                .headers()
                .get("Range")
                .and_then(|v| v.to_str().ok())
                .filter(|v| v.len() <= 100 && v.bytes().all(|b| b.is_ascii_digit() || b"bytes=,- ".contains(&b)))
                .map(str::to_string);
            if playback_log::enabled() {
                let resource = url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
                    .find(|(key, _)| key == "u")
                    .map(|(_, value)| playback_log::resource_id(&value));
                let route = match request.uri().path() { "/hls" => "playlist", "/seg" => "segment_or_key", "/img" => "image", _ => "unknown" };
                let range = request.headers().get("Range").and_then(|v| v.to_str().ok())
                    .filter(|v| v.len() <= 100 && v.bytes().all(|b| b.is_ascii_digit() || b"bytes=,- ".contains(&b)));
                let origin_kind = match request_origin.as_deref() { None => "missing", Some("null") => "null", Some(origin) if allowed_frontend_origin(origin) => "app", _ => "other" };
                playback_log::record("protocol.request", serde_json::json!({"resource": resource, "route": route, "method": request.method().as_str(), "range": range, "origin_kind": origin_kind}));
            }
            if network_policy::strict_security()
                && request_origin
                    .as_deref()
                    .is_some_and(|origin| !allowed_frontend_origin(origin))
            {
                playback_log::record("security.origin_denied", serde_json::json!({"origin_null": request_origin.as_deref() == Some("null")}));
                responder.respond(
                    tauri::http::Response::builder()
                        .status(403)
                        .body(b"origin denied".to_vec())
                        .unwrap(),
                );
                return;
            }
            let uri = request.uri().clone();
            let path = uri.path().to_string();
            let query = uri.query().unwrap_or("").to_string();
            // 自定义协议基址随平台不同，统一定义在 media::LOCAL_ORIGIN
            // （Windows/Android 是 http://<scheme>.localhost，macOS/iOS/Linux 是 <scheme>://localhost）。
            // 它同时是 m3u8 分片/key 改写用的前缀，必须与前端 src/api.ts 的 LOCAL 一致。
            let app_handle = app.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut resp = if path == "/file" || path == "/localhls" {
                    // `?p=<绝对路径>`：直接播放本地已下载文件（不消耗流量）；
                    // 只允许读取下载目录内的文件（见 media::local_file 的校验）。
                    let file = url::form_urlencoded::parse(query.as_bytes())
                        .find_map(|(key, value)| (key == "p").then(|| value.into_owned()))
                        .unwrap_or_default();
                    let root = download::media_root(&app_handle);
                    if path == "/localhls" {
                        // TS 分片拼接产物无法被 <video> 原生解码：包装成单分片 HLS 交给 hls.js
                        media::local_playlist(&file, &root, media::LOCAL_ORIGIN)
                    } else {
                        media::local_file(&file, range_header.as_deref(), &root)
                    }
                } else {
                    media::handle(&path, &query, media::LOCAL_ORIGIN).await
                };
                if let Some(origin) =
                    request_origin.and_then(|s| tauri::http::HeaderValue::from_str(&s).ok())
                {
                    resp.headers_mut()
                        .insert("Access-Control-Allow-Origin", origin);
                    resp.headers_mut()
                        .insert("Vary", tauri::http::HeaderValue::from_static("Origin"));
                } else {
                    resp.headers_mut().insert(
                        "Access-Control-Allow-Origin",
                        tauri::http::HeaderValue::from_static("*"),
                    );
                }
                responder.respond(resp);
            });
        })
        .invoke_handler(tauri::generate_handler![
            api::app_boot,
            playback_log::playback_log_status,
            playback_log::playback_log_set,
            playback_log::playback_log_write,
            playback_log::playback_log_read,
            api::security_set,
            api::debug_log,
            api::net_diag,
            api::line_state,
            api::line_set,
            api::line_mirrors,
            api::line_probe,
            api::check_update,
            api::open_url,
            api::set_orientation,
            mobile_ui::android_status_bar_apply,
            api::api_login,
            api::api_register,
            api::api_logout,
            api::api_me,
            api::api_feed,
            api::api_category,
            api::api_rank,
            api::api_search,
            api::cache_clear,
            api::api_posts,
            api::api_post,
            api::api_post_like,
            api::api_post_collect,
            api::api_post_comments,
            api::api_video,
            api::api_play,
            api::api_comments,
            api::api_comment_send,
            api::api_like,
            api::api_collect,
            api::api_follow,
            download::download_dir_get,
            download::download_dir_set,
            download::download_done_episodes,
            download::download_local_path,
            download::download_permission_check,
            download::download_permission_request,
            download::download_list,
            download::download_concurrency_get,
            download::download_concurrency_set,
            download::download_series,
            download::download_cancel,
            download::download_task_pause,
            download::download_task_resume,
            download::download_task_remove,
            download::download_episode_retry,
            download::download_pause_all,
            download::download_resume_all,
            download::download_clear_records,
            download::download_disk_scan,
            download::download_delete_files,
            download::download_open_dir,
            download::download_library_upsert,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
