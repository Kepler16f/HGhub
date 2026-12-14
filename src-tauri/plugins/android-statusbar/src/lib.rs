//! 安卓端状态栏桥接插件。
//!
//! Android 15（targetSdk 35+）起强制边到边：状态栏透明并覆盖在 WebView 内容之上，
//! 图标明暗由系统深浅色决定。本应用的主题独立于系统设置，两者不一致时状态栏图标
//! 会与背景同色导致无法识别。原生实现见
//! `android/src/main/java/com/hghub/statusbar/StatusBarPlugin.kt`。

use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

#[cfg(target_os = "android")]
use tauri::plugin::PluginHandle;

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "com.hghub.statusbar";

/// 持有 Android 原生插件句柄；桌面端为空实现。
pub struct StatusBar<R: Runtime> {
    #[cfg(target_os = "android")]
    handle: PluginHandle<R>,
    #[cfg(not(target_os = "android"))]
    _marker: std::marker::PhantomData<fn() -> R>,
}

impl<R: Runtime> StatusBar<R> {
    /// 同步状态栏样式（`dark` 表示应用当前是否为深色主题），返回状态栏高度（CSS px，即 dp）。
    pub fn apply(&self, dark: bool) -> Result<f64, String> {
        #[cfg(target_os = "android")]
        {
            let result: serde_json::Value = self
                .handle
                .run_mobile_plugin("apply", serde_json::json!({ "dark": dark }))
                .map_err(|e| e.to_string())?;
            Ok(result.get("top").and_then(|v| v.as_f64()).unwrap_or(0.0))
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = dark;
            Ok(0.0)
        }
    }
}

/// 从任意 Tauri 管理器上获取状态栏对象。
pub trait StatusBarExt<R: Runtime> {
    fn android_status_bar(&self) -> tauri::State<'_, StatusBar<R>>;
}

impl<R: Runtime, T: Manager<R>> StatusBarExt<R> for T {
    fn android_status_bar(&self) -> tauri::State<'_, StatusBar<R>> {
        self.state::<StatusBar<R>>()
    }
}

/// 初始化插件：注册 Android 原生实现并托管句柄。
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("android-statusbar")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            {
                let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "StatusBarPlugin")?;
                app.manage(StatusBar { handle });
            }
            #[cfg(not(target_os = "android"))]
            {
                let _ = &api;
                app.manage(StatusBar { _marker: std::marker::PhantomData::<fn() -> R> });
            }
            Ok(())
        })
        .build()
}
