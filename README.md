# HGhub (跨平台桌面与移动端社区移植增强版)

> 🔗 **原项目官方仓库 / Upstream Repository**：[https://github.com/Minireel/HGhub](https://github.com/Minireel/HGhub)  
> 📌 **项目定位**：本项目派生（Fork）自官方源码，为社区全平台（macOS / Windows / Linux / iOS）预编译发行与体验增强版本。

> [!IMPORTANT]
> **本仓库代码与架构派生自上游原项目 [Minireel/HGhub](https://github.com/Minireel/HGhub)。**
> 
> 由于上游官方遵循 Source-only 策略仅发布源码标签、不分发预编译安装包，本仓库致力于为 **macOS（Apple Silicon & Intel）**、**Windows on ARM (WoA)**、**Linux（x86_64 & ARM64）** 桌面端以及 **iOS (IPA 免签生产包)** 提供开箱即用的预编译安装包与自动化 CI 构建工作流。
> 
> 本项目严格遵循上游 [PolyForm Noncommercial 1.0.0](LICENSE) 开源许可证，**纯技术实践与跨平台学习研究，严禁任何形式的商业用途、广告变现、VIP/卡密收费**。

---

## 🚀 快速下载安装包 (Releases)

### 💻 桌面端安装包
👉 **[前往 GitHub Releases 页面下载最新全平台版 (v1.3.1)](https://github.com/Kepler16f/HGhub/releases/tag/v1.3.1)**

| 操作系统 | 目标架构 | 软件包类型 | 下载文件名 | 适用设备 / 说明 |
| :--- | :--- | :--- | :--- | :--- |
| **macOS** | Apple Silicon | DMG 镜像 | `HGhub_1.3.1_arm64.dmg` | **Mac 推荐**：M1 / M2 / M3 / M4 系列芯片机型 |
| **macOS** | Intel | DMG 镜像 | `HGhub_1.3.1_x64.dmg` | 传统 Intel 处理器 Mac 机型 |
| **macOS** | 通用版 (Universal) | DMG 镜像 | `HGhub_1.3.1_universal.dmg` | 同时兼容 Apple Silicon 与 Intel |
| **Windows** | ARM64 (WoA) | 安装包 / 便携包 | `HGhub_1.3.1_arm64_setup.exe`<br>`HGhub_1.3.1_arm64_portable.zip` | **Windows on ARM 原生**：骁龙 X Elite / 微软 Surface 等 |
| **Windows** | x86_64 | 安装包 / 便携包 | `HGhub_1.3.1_x64_setup.exe`<br>`HGhub_1.3.1_x64_portable.zip` | 常规 Intel / AMD Windows 电脑 |
| **Linux** | x86_64 | deb / AppImage | `HGhub_1.3.1_amd64.deb`<br>`HGhub_1.3.1_amd64.AppImage` | Ubuntu / Debian / Deepin / Mint x86_64 桌面端 |
| **Linux** | ARM64 (aarch64) | deb / AppImage | `HGhub_1.3.1_arm64.deb`<br>`HGhub_1.3.1_aarch64.AppImage` | 树莓派 4/5、ARM64 架构 Linux 电脑与掌机 |

---

### 📱 移动端安装包
👉 **[前往 GitHub Releases 页面下载移动端安装包 (v1.3.1)](https://github.com/Kepler16f/HGhub/releases/tag/v1.3.1)**

| 操作系统 | 软件包类型 | 下载文件名 | 适用平台 / 安装方式 |
| :--- | :--- | :--- | :--- |
| **Android** | 已签名安装包 (`.apk`) | `HGhub_1.3.1_arm64.apk`<br>`HGhub_1.3.1_arm.apk` / `x86_64.apk` | 主流安卓手机/平板推荐 `arm64.apk` |
| **iOS** (16+) | 未签名生产包 (`.ipa`) | `HGhub_1.3.1_ios.ipa` | 支持 **TrollStore（巨魔）** 永久安装、AltStore / SideStore / 轻松签自签安装 |

---

### 🔄 应用内自动更新（v1.2.2 起）

桌面端在「设置 → 其他 → 检查更新」中即可检查新版本：

- 发现新版本会弹出**更新窗口**，显示版本号、更新说明与**下载进度条**；
- 可选择「立即下载」或在「后台下载」——关闭窗口后右下角仍有**悬浮进度通知**，下载不中断；
- 下载完成并校验签名后，提示「立即重启安装」，应用会自动重启完成更新；
- 「自动下载更新」开关默认开启：启动时自动检查，并在后台静默下载，完成后弹窗提醒；
- 更新包经 minisign 签名校验，校验失败不会安装。

---

## 🍎 macOS 安装与运行说明

### 1. 安装方式
下载对应的 `.dmg` 镜像后双击挂载，将 `HGhub.app` 拖入系统的「应用程序 (Applications)」目录即可。

### 2. 绕过 Gatekeeper 拦截（“已损坏，打不开”提示）
由于开源个人构建未向 Apple 购买每年 99 美元的开发者证书与公证服务，首次双击运行安装的 `HGhub.app` 时，系统 Gatekeeper 可能会提示：
> **“HGhub” 已损坏，打不开。您应该将它移到废纸篓。**  
> 或 **“无法验证开发者，macOS 无法验证此 App 是否包含恶意软件”**

只需在终端中执行一次以下命令清除系统的隔离属性（quarantine）：
```bash
sudo xattr -rd com.apple.quarantine /Applications/HGhub.app
```
*或者：在「访达」的「应用程序」目录中，**按住 Control 键并右键点击 HGhub.app**，在弹出的菜单中选择「打开」，并在确认弹窗中再次点击「打开」即可永久加入信任。*

---

## 🪟 Windows on ARM (WoA) 运行说明

针对搭载 **高通骁龙 X Elite / 骁龙 8cx / 微软 SQ 系列芯片** 的 Windows on ARM 设备（如 Surface Pro、Surface Laptop 等）：
- **原生架构执行**：针对 `aarch64-pc-windows-msvc` 原生编译，无需经过 Prism / x86 仿真转译层，CPU 占用极低、功耗大幅优化且界面流畅响应。
- **便携版与安装版双选**：
  - `HGhub_1.3.1_arm64_setup.exe`：全自动引导安装程序，创建开始菜单与桌面快捷方式；
  - `HGhub_1.3.1_arm64_portable.zip`：免安装便携绿色版，解压到任意文件夹双击 `HGhub.exe` 即可直接运行。

---

## 🐧 Linux 安装与运行说明

### 1. Debian / Ubuntu 系列 (`.deb`)
在终端中进入安装包所在目录执行：
```bash
# x86_64
sudo dpkg -i HGhub_1.3.1_amd64.deb

# ARM64
sudo dpkg -i HGhub_1.3.1_arm64.deb

# 若提示缺少底层系统库（如 webkit2gtk），执行以下命令自动修复依赖：
sudo apt-get install -f
```

### 2. 通用免安装版 (`.AppImage`)
直接赋予执行权限后双击或终端运行：
```bash
chmod +x HGhub_1.3.1_*.AppImage
./HGhub_1.3.1_*.AppImage
```

---

## 📱 iOS (IPA) 侧载安装与专属特性说明

### 1. 安装方式
- **TrollStore（巨魔商店）**：下载 `HGhub_1.3.1_ios.ipa` 后分享至巨魔商店，一键永久免签安装，无证书过期失效困扰；
- **个人自签工具**：使用 AltStore、SideStore 或 Sideloadly，通过个人 Apple ID 每 7 天续签；
- **企业证书 / 签名软件**：导入轻松签（ESign）、牛蛙助手、Feather、全能签直接签名安装。

### 2. iOS 移动端专属交互增强
- **原生横竖屏智能旋转**：横屏视频支持点击「横屏全屏」直接调用 iOS 系统底层屏幕旋转；支持手机物理横置自动进入沉浸全屏，竖回自动还原舞台；
- **双指自由缩放与视口平移**：竖屏观看横屏短剧时支持 1x~4x 双指缩放，附带「放大铺满 / 完整适应 / 还原缩放」快捷胶囊；
- **高频触控手势**：
  - 单击画面清屏（隐藏所有交互控件与背景压暗）；
  - 双击画面即时暂停 / 恢复播放；
  - 长按画面开启 2.0x 极速倍速，向上轻滑即可锁定倍速；
  - 任意位置左右横滑实时精准预览寻道（Seek）。
- **WKWebView 播放加固**：内置 AES Key 与分片内存高速缓存，规避 iOS WebKit 的跨域与内存释放限制。

---

## 🛠️ 技术栈与全端架构

| 层级 | 技术方案 |
| --- | --- |
| 跨平台核心 | Rust、Tauri 2 |
| 原生系统集成 | macOS AppKit（`objc2`）、Windows MSVC/WoA、WebKitGTK、iOS UIKit |
| 前端界面 | React 19、TypeScript、Vite、Tailwind CSS |
| 播放核心 | hls.js (MSE / Native HLS 自动切换与缓存) |
| 网络与解密 | reqwest、rustls、aes-128-cbc |

---

## 💻 本地开发与构建指南

### 0. 通用环境与前端命令

| 依赖 | 版本 / 说明 |
| --- | --- |
| Node.js | **22+**（CI 使用 Node 22） |
| pnpm | **10+**（`corepack enable` 启用） |
| Rust | **1.90+**（通过 `rustup` 安装 stable 工具链） |
| Tauri CLI | 由 `pnpm install` 安装（`@tauri-apps/cli` 2.10.1） |

```bash
# 安装前端依赖（首次）
corepack enable
pnpm install

# 仅前端开发 / 类型检查 / 构建
pnpm dev          # Vite 热重载，地址 http://localhost:1420
pnpm build        # tsc --noEmit + tsc --project tsconfig.tests.json + vite build
pnpm preview      # 预览前端生产构建

# 本地测试
pnpm test:api-loading
pnpm test:playback
# 首次运行浏览器测试如缺少 Chromium：
pnpm exec playwright-core install chromium
```

> **自动更新签名说明**：`src-tauri/tauri.macos.conf.json` 和 `src-tauri/tauri.windows.conf.json` 开启了 `createUpdaterArtifacts: true`，而 `src-tauri/tauri.conf.json` 已内置 updater 公钥。按这两个配置构建前需设置与公钥匹配的签名私钥环境变量（与 CI Secrets 同名）：
>
> ```bash
> # macOS / Linux
> export TAURI_SIGNING_PRIVATE_KEY="<私钥文件路径或私钥内容>"
> export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="<私钥密码，无密码可留空>"
> ```
> ```powershell
> # Windows PowerShell
> $env:TAURI_SIGNING_PRIVATE_KEY = "<私钥文件路径或私钥内容>"
> $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = "<私钥密码，无密码可留空>"
> ```
> 仅在本地调试打包、不需要自动更新签名产物时，可临时将对应配置里的 `createUpdaterArtifacts` 改为 `false`。通用无签名命令 `pnpm app:build`（`tauri build --no-sign`）只跳过系统代码签名，不会跳过 updater 产物签名。

---

### 1. Windows（x64 / ARM64）

**环境准备**：Windows 10/11、Visual Studio 2022 Build Tools（安装「使用 C++ 的桌面开发」与 Windows SDK）、WebView2 Runtime（Windows 11 通常自带）、Rust MSVC 工具链。

```powershell
pnpm install

# 目标架构（按需添加）
rustup target add x86_64-pc-windows-msvc      # x64
rustup target add aarch64-pc-windows-msvc     # Windows on ARM (WoA)

# 本地开发热重载（当前主机架构）
pnpm app:dev                                  # 等价于 pnpm tauri dev

# 本地构建：NSIS 安装包 + 更新包（与 CI 一致）
$env:TAURI_SIGNING_PRIVATE_KEY = "<私钥文件路径或内容>"
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = "<私钥密码，可留空>"
pnpm tauri build --config src-tauri/tauri.windows.conf.json                              # x64
pnpm tauri build --config src-tauri/tauri.windows.conf.json --target aarch64-pc-windows-msvc  # ARM64（WoA）
```

**产物路径**：`src-tauri/target/release/bundle/nsis/*.exe`（ARM64 在 `src-tauri/target/aarch64-pc-windows-msvc/release/bundle/nsis/*.exe`）；可执行文件在 `src-tauri/target/<target>/release/huangguo-client.exe`（CI 会将其打包成便携版 `*_portable.zip`）。

---

### 2. macOS（Apple Silicon / Intel / Universal）

**环境准备**：macOS + Xcode Command Line Tools（`xcode-select --install`）+ Rust stable。

```bash
pnpm install
rustup target add aarch64-apple-darwin x86_64-apple-darwin

# 本地开发热重载（使用 macOS 标题栏专用配置）
pnpm macos:dev                                # tauri dev --config src-tauri/tauri.macos.conf.json

# 生成更新包签名所需环境变量（生成 .app.tar.gz / .sig 时需要）
export TAURI_SIGNING_PRIVATE_KEY="<私钥文件路径或私钥内容>"
export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="<私钥密码，可留空>"

# 本地构建 DMG / .app / 更新包
pnpm macos:build                              # 当前本机原生架构
pnpm macos:build:arm64                        # Apple Silicon（aarch64-apple-darwin）
pnpm macos:build:x64                          # Intel（x86_64-apple-darwin）
pnpm macos:build:universal                    # 通用双架构（universal-apple-darwin）

# 或使用一键打包脚本（自动添加对应 Rust 目标）
chmod +x scripts/build-macos.sh
./scripts/build-macos.sh                      # 当前原生架构
./scripts/build-macos.sh arm64                # Apple Silicon
./scripts/build-macos.sh x64                  # Intel
./scripts/build-macos.sh universal            # 通用双架构
```

**产物路径**：`src-tauri/target/<target>/release/bundle/dmg/*.dmg`、`.../bundle/macos/*.app`（原生架构构建位于 `src-tauri/target/release/bundle/...`）。

---

### 3. Linux（x64 / ARM64）

**环境准备（Debian / Ubuntu 示例，与 CI 一致）**：

```bash
sudo apt-get update
sudo apt-get install -y \
  libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev \
  build-essential pkg-config libssl-dev patchelf libfuse2 xdg-utils \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
  gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly gstreamer1.0-libav
```

```bash
pnpm install

# 本地开发热重载
pnpm app:dev                                  # 等价于 pnpm tauri dev

# 本地构建 deb + AppImage（与 CI / Release 一致）
pnpm tauri build --bundles deb appimage
```

ARM64（aarch64）在 ARM64 机器或 `ubuntu-22.04-arm` runner 上执行同一条命令即可原生构建，无需额外交叉编译参数。  
**产物路径**：`src-tauri/target/release/bundle/deb/*.deb`、`src-tauri/target/release/bundle/appimage/*.AppImage`。

---

### 4. Android（arm64 / armv7 / x86_64）

**环境准备（与 CI 一致）**：
- **JDK 17**（建议 Temurin 17）；
- Android SDK：`platform-tools`、`platforms;android-36`、`build-tools;36.0.0`、`ndk;28.2.13676358`；
- 环境变量：`ANDROID_HOME` / `ANDROID_SDK_ROOT`、`NDK_HOME=$ANDROID_HOME/ndk/28.2.13676358`、`JAVA_HOME`；
- Rust 目标：`aarch64-linux-android`、`armv7-linux-androideabi`、`x86_64-linux-android`；
- 真机或模拟器（开发调试时使用）。

```bash
pnpm install
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android

# 如尚未安装 Android SDK 组件（需要 Android cmdline-tools 中的 sdkmanager）：
sdkmanager "platform-tools" "platforms;android-36" "build-tools;36.0.0" "ndk;28.2.13676358"
export ANDROID_HOME="$HOME/Android/Sdk"           # 按实际 SDK 路径调整
export ANDROID_SDK_ROOT="$ANDROID_HOME"
export NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"

# 首次生成 Android 工程（src-tauri/gen/android 不入库）
pnpm android:init                             # 等价于 pnpm tauri android init
# CI 非交互写法：pnpm tauri android init --ci
# 同步安卓图标并补齐存储权限（beforeBuildCommand 会自动执行，也可手动运行）
pnpm android:icons

# 本地开发热重载（先连接真机或启动模拟器）
pnpm android:dev                              # tauri android dev

# 本地构建 APK
pnpm android:build                            # tauri android build
# 与 CI 一致：按 ABI 分包编译 release APK
pnpm tauri android build --apk --split-per-abi --target aarch64 armv7 x86_64
```

**签名说明**：CI 发布流程使用 Secrets `ANDROID_KEY_BASE64`、`ANDROID_KEY_ALIAS`、`ANDROID_KEYSTORE_PASSWORD`、`ANDROID_KEY_PASSWORD`，通过 Android SDK `apksigner` 对 release APK 签名并重命名为 `HGhub_<版本>_<abi>.apk`；本地调试构建可使用 Android 默认 debug 签名。  
**产物路径**：`src-tauri/gen/android/app/build/outputs/apk/.../*.apk`（按 ABI 分包后分别位于对应 ABI 子目录）。

---

### 5. iOS（IPA）

**环境准备**：macOS + Xcode 及命令行工具 + Rust 目标 `aarch64-apple-ios`、`aarch64-apple-ios-sim`。真机调试需要在 Xcode 中配置 Apple 开发者团队与签名证书；构建免签名 `.ipa` 不需要证书。

```bash
pnpm install
xcode-select --install                        # 已安装 Xcode 可跳过
rustup target add aarch64-apple-ios aarch64-apple-ios-sim

# 首次生成 iOS Xcode 工程（src-tauri/gen/apple 不入库）
pnpm tauri ios init --ci

# 本地开发调试（连接设备 / 模拟器；真机需配置签名团队）
pnpm tauri ios dev
# 或初始化后直接用 Xcode 打开工程
pnpm tauri ios dev --open

# 构建免签名 IPA（与 CI 一致的脚本；生成 artifacts/HGhub_<版本>_ios.ipa）
bash scripts/build-ios-unsigned.sh 1.3.1
# 或自动读取 package.json 版本
bash scripts/build-ios-unsigned.sh "$(node -p "require('./package.json').version")"
```

> 本地构建免签名 IPA 前，请先按 `.github/workflows/build-ios.yml` 中「初始化 iOS Xcode 工程」步骤向 `src-tauri/gen/apple/**/Info.plist` 写入横竖屏方向与 ATS（`NSAppTransportSecurity`）配置；CI 已自动执行该步骤。  
> **产物路径**：`artifacts/HGhub_<版本>_ios.ipa`。

---

### 6. 云端构建（GitHub Actions）

无需本地安装各平台工具链，可在 Actions 页面手动运行（`workflow_dispatch`）或推送对应 tag 自动构建：

| 工作流 | 触发方式 | 构建内容 / 产物 |
| --- | --- | --- |
| `Release`（`release.yml`） | 推送 `v*` tag 或手动 | 一次性构建 Windows x64/ARM64、Linux x64/ARM64、Android 分 ABI APK、macOS arm64/x64/universal、iOS IPA，并生成 `latest.json` 发布 Release |
| `Build macOS Release`（`build-macos.yml`） | 推送到 `main` 或手动 | macOS arm64 / x64 的 DMG 与更新包 |
| `Build Linux`（`build-linux.yml`） | 手动 | Linux x64（deb + AppImage） |
| `Build Desktop ARM64 (Linux & Windows)`（`build-desktop-arm64.yml`） | 手动（可选 `all` / `windows-arm64` / `linux-arm64`） | Linux ARM64 deb/AppImage、Windows ARM64 setup + portable zip |
| `Build iOS IPA`（`build-ios.yml`） | 推送 `v*-ios` tag 或手动 | 免签名 iOS IPA（`artifacts/HGhub_<版本>_ios.ipa`） |
| `Playback diagnostics`（`playback.yml`） | 手动（可指定场景） | 运行 `pnpm test:playback` 并上传播放诊断测试产物 |

构建前请确认仓库 Secrets 已配置：`TAURI_SIGNING_PRIVATE_KEY`、`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`，以及 Android 签名所需的 `ANDROID_KEY_BASE64`、`ANDROID_KEY_ALIAS`、`ANDROID_KEYSTORE_PASSWORD`、`ANDROID_KEY_PASSWORD`。

---

## ⚖️ 非商业立场与免责声明

1. 本项目采用 [PolyForm Noncommercial 1.0.0](LICENSE) 许可证，**严格禁止任何商业用途**，包括但不限于销售、广告推广、卡密变现、收费 VIP 或作为付费服务载体。
2. 本项目为个人与社区的技术探索、跨平台交互实验项目。维护者与开发者不运营任何内容托管服务，不参与外部音视频内容的制作、上传或分发。
3. 软件按现状（AS-IS）提供，不承诺任何外部接口的持续有效性。涉及第三方内容或标识的权利均归原权利人所有。

## 👏 致谢与原项目

- **原项目官方仓库**：[Minireel/HGhub](https://github.com/Minireel/HGhub)（源码主仓库，感谢原作者团队的原生实现与架构设计）
- **跨平台应用框架**：[Tauri](https://tauri.app/)（优秀的 Rust + Webview 跨平台框架）
