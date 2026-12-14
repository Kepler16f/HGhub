fn main() {
    // 插件自身不向前端暴露命令，状态栏同步由主应用的 android_status_bar_apply 命令回调到这里。
    tauri_plugin::Builder::new(&[])
        .android_path("android")
        .build();
}
