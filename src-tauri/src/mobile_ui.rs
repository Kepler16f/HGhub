//! 移动端系统界面适配。
//!
//! 应用有自己的深色/浅色主题开关，而 Android 状态栏图标的明暗默认跟随系统深浅色。
//! 两者不一致时（例如系统浅色 + 应用深色），状态栏图标会与背景同色而无法识别。
//! 前端在启动和切换主题时调用本命令，让原生状态栏跟随应用主题。

use tauri::AppHandle;
use tauri_plugin_android_statusbar::StatusBarExt;

/// 同步安卓状态栏：透明背景 + 图标明暗跟随应用主题，返回状态栏高度（CSS px）。
/// 非 Android 平台直接返回 0（前端只在 Android 调用）。
#[tauri::command]
pub async fn android_status_bar_apply(app: AppHandle, dark: bool) -> Result<f64, String> {
    app.android_status_bar().apply(dark)
}
