package com.hghub.storagepermission

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.Settings
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin

/**
 * 下载保存目录（公共存储 /storage/emulated/0）的权限桥接：
 * - Android 11+：检查并跳转申请「所有文件访问」特殊权限；
 * - Android 10 及以下：检查并申请 WRITE_EXTERNAL_STORAGE 运行时权限。
 */
@TauriPlugin
class StoragePermissionPlugin(private val activity: Activity) : Plugin(activity) {
  /** 当前是否已具备写公共目录的权限 */
  private fun hasPermission(): Boolean {
    return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      Environment.isExternalStorageManager()
    } else {
      activity.checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED
    }
  }

  @Command
  fun check(invoke: Invoke) {
    val result = JSObject()
    result.put("granted", hasPermission())
    invoke.resolve(result)
  }

  @Command
  fun request(invoke: Invoke) {
    try {
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
        // 「所有文件访问」没有运行时弹窗，只能跳系统设置由用户手动开启
        val intent = Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION)
        intent.data = Uri.parse("package:${activity.packageName}")
        try {
          activity.startActivity(intent)
        } catch (e: ActivityNotFoundException) {
          // 部分定制系统没有该入口，退回应用详情页
          activity.startActivity(
            Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${activity.packageName}"))
          )
        }
      } else {
        // Android 10 及以下：弹系统运行时授权
        activity.requestPermissions(arrayOf(Manifest.permission.WRITE_EXTERNAL_STORAGE), REQUEST_CODE)
      }
      val result = JSObject()
      result.put("requested", true)
      invoke.resolve(result)
    } catch (ex: Exception) {
      invoke.reject(ex.message)
    }
  }

  companion object {
    private const val REQUEST_CODE = 0x5354
  }
}
