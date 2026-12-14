package com.hghub.statusbar

import android.app.Activity
import android.graphics.Color
import android.os.Build
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

/**
 * 状态栏适配：
 * - 状态栏背景透明（Android 15 起系统强制边到边，旧版本主动设为透明，
 *   避免沿用 Material 主题默认的黑色）；
 * - 图标明暗跟随应用主题（应用有独立的主题开关，不能依赖系统深浅色）；
 * - 返回状态栏高度（dp），前端据此给页面留出安全区，避免内容被系统栏遮挡。
 */
@TauriPlugin
class StatusBarPlugin(private val activity: Activity) : Plugin(activity) {
  @Command
  fun apply(invoke: Invoke) {
    try {
      val dark = invoke.getArgs().getBoolean("dark", true)
      val window = activity.window

      // Android 15（API 35）起状态栏恒为透明且 setStatusBarColor 已废弃，旧版本才需要主动设置
      if (Build.VERSION.SDK_INT < Build.VERSION_CODES.VANILLA_ICE_CREAM) {
        @Suppress("DEPRECATION")
        window.statusBarColor = Color.TRANSPARENT
      }
      // 深色主题用浅色图标，浅色主题用深色图标
      WindowCompat.getInsetsController(window, window.decorView).isAppearanceLightStatusBars = !dark

      val result = JSObject()
      result.put("top", statusBarHeightDp())
      invoke.resolve(result)
    } catch (ex: Exception) {
      invoke.reject(ex.message)
    }
  }

  /** 状态栏高度，单位 dp（Android WebView 中 1 CSS px ≈ 1 dp） */
  private fun statusBarHeightDp(): Double {
    val decor = activity.window.decorView
    var px = ViewCompat.getRootWindowInsets(decor)
      ?.getInsets(WindowInsetsCompat.Type.statusBars())
      ?.top ?: 0
    if (px <= 0) {
      // 个别设备在首帧拿不到 insets，退回系统资源里的状态栏高度
      val id = activity.resources.getIdentifier("status_bar_height", "dimen", "android")
      if (id > 0) px = activity.resources.getDimensionPixelSize(id)
    }
    val density = activity.resources.displayMetrics.density
    return if (px > 0 && density > 0) px.toDouble() / density else 0.0
  }
}
