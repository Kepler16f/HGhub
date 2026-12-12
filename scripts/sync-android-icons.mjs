#!/usr/bin/env node
/**
 * 把仓库里跟踪的安卓图标同步进生成的 Android 工程，并补齐下载所需的存储权限。
 *
 * 为什么需要：
 *   `src-tauri/gen/` 不入库，CI 和换机器都会重新 `tauri android init`，
 *   而 init 只会写 Tauri 模板自带的默认图标（那个青黄「8」），**不会**读
 *   `src-tauri/icons/android/`。于是本地手动拷过图标的人看着正常，
 *   CI 打出来的包却是默认图标 —— 典型的「works on my machine」。
 *
 *   同理，init 生成的 AndroidManifest.xml 也没有下载保存到公共存储所需的
 *   权限声明，必须在这里补齐，否则 CI 打出的包在安卓上下载会写入失败。
 *
 * 用法：
 *   node scripts/sync-android-icons.mjs
 *   （tauri.conf.json 的 beforeBuildCommand 已自动调用，一般不用手动跑）
 */
import { cpSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const src = join(root, "src-tauri", "icons", "android");
const dest = join(root, "src-tauri", "gen", "android", "app", "src", "main", "res");

/** 补齐 AndroidManifest 的存储权限（幂等，重复执行不会重复插入）。 */
function patchAndroidManifest() {
  const manifest = join(root, "src-tauri", "gen", "android", "app", "src", "main", "AndroidManifest.xml");
  if (!existsSync(manifest)) {
    console.log("[android] 跳过权限补丁：AndroidManifest.xml 还没生成（先跑 tauri android init）");
    return;
  }
  let xml = readFileSync(manifest, "utf8");
  const before = xml;

  if (!xml.includes("android.permission.MANAGE_EXTERNAL_STORAGE")) {
    const permissions = [
      "<!-- 下载保存到公共目录：Android 11+ 需「所有文件访问」，旧版本需外部存储写权限 -->",
      '<uses-permission android:name="android.permission.MANAGE_EXTERNAL_STORAGE" />',
      '<uses-permission android:name="android.permission.WRITE_EXTERNAL_STORAGE" android:maxSdkVersion="28" />',
    ].join("\n    ");
    const internet = /(<uses-permission android:name="android\.permission\.INTERNET" \/>)/;
    xml = internet.test(xml)
      ? xml.replace(internet, `$1\n    ${permissions}`)
      : xml.replace(/(<application\b)/, `    ${permissions}\n    $1`);
  }
  // Android 10 需要传统存储模式才能写公共目录（更高版本由 MANAGE_EXTERNAL_STORAGE 接管）
  if (!xml.includes("android:requestLegacyExternalStorage")) {
    xml = xml.replace(/(<application\b)/, `$1\n        android:requestLegacyExternalStorage="true"`);
  }

  if (xml !== before) {
    writeFileSync(manifest, xml);
    console.log(`[android] 存储权限已补齐 → ${manifest}`);
  } else {
    console.log("[android] 存储权限已存在，跳过");
  }
}

if (!existsSync(src)) {
  console.log(`[icons] 跳过：缺少 ${src}`);
} else if (!existsSync(dest)) {
  console.log("[icons] 跳过：gen/android 还没生成（先跑 tauri android init）");
} else {
  cpSync(src, dest, { recursive: true, force: true });
  console.log(`[icons] 安卓图标已同步 → ${dest}`);
}

// 图标只是资源，manifest 权限即使图标缺目录也要尝试补齐
patchAndroidManifest();