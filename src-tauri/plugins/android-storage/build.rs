fn main() {
    // 插件自身不向前端暴露命令，权限检查由主应用命令回调到这里。
    tauri_plugin::Builder::new(&[])
        .android_path("android")
        .build();
}
