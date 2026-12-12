//! 安卓端存储权限桥接插件。
//!
//! Android 11+ 写公共目录需要「所有文件访问」（MANAGE_EXTERNAL_STORAGE），
//! 该系统权限没有运行时弹窗，只能跳转系统设置页由用户手动开启；
//! Android 10 及以下则走传统的 WRITE_EXTERNAL_STORAGE 运行时权限。
//! 原生实现见 `android/src/main/java/com/hghub/storagepermission/StoragePermissionPlugin.kt`。

use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

#[cfg(target_os = "android")]
use tauri::plugin::PluginHandle;

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "com.hghub.storagepermission";

/// 持有 Android 原生插件句柄；桌面端为空实现，检查恒为已授权。
pub struct StoragePermission<R: Runtime> {
    #[cfg(target_os = "android")]
    handle: PluginHandle<R>,
    #[cfg(not(target_os = "android"))]
    _marker: std::marker::PhantomData<fn() -> R>,
}

impl<R: Runtime> StoragePermission<R> {
    /// 是否已获得写入公共下载目录的权限。桌面端恒为 true。
    pub fn check(&self) -> Result<bool, String> {
        #[cfg(target_os = "android")]
        {
            let result: serde_json::Value = self
                .handle
                .run_mobile_plugin("check", ())
                .map_err(|e| e.to_string())?;
            Ok(result.get("granted").and_then(|v| v.as_bool()).unwrap_or(false))
        }
        #[cfg(not(target_os = "android"))]
        {
            Ok(true)
        }
    }

    /// 触发系统授权流程：Android 11+ 跳转「所有文件访问」设置页，旧版本弹运行时权限。
    pub fn request(&self) -> Result<(), String> {
        #[cfg(target_os = "android")]
        {
            let _: serde_json::Value = self
                .handle
                .run_mobile_plugin("request", ())
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        #[cfg(not(target_os = "android"))]
        {
            Ok(())
        }
    }
}

/// 从任意 Tauri 管理器上获取存储权限对象。
pub trait StoragePermissionExt<R: Runtime> {
    fn storage_permission(&self) -> tauri::State<'_, StoragePermission<R>>;
}

impl<R: Runtime, T: Manager<R>> StoragePermissionExt<R> for T {
    fn storage_permission(&self) -> tauri::State<'_, StoragePermission<R>> {
        self.state::<StoragePermission<R>>()
    }
}

/// 初始化插件：注册 Android 原生实现并托管句柄。
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("android-storage")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            {
                let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "StoragePermissionPlugin")?;
                app.manage(StoragePermission { handle });
            }
            #[cfg(not(target_os = "android"))]
            {
                let _ = &api;
                app.manage(StoragePermission { _marker: std::marker::PhantomData::<fn() -> R> });
            }
            Ok(())
        })
        .build()
}
