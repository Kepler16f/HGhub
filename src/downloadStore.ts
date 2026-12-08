/* 下载状态：监听 Rust 侧 download://progress 事件，跨页面共享进度。
 * 桌面端与移动端共用同一份状态；Feed 的「下载本剧」按钮和设置页的目录配置都订阅它。 */
import { useSyncExternalStore } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { api } from "./api";

export type DownloadState = {
  active: boolean;
  status: "idle" | "downloading" | "done" | "error" | "all_done";
  /** 当前下载的集数 */
  ep: number;
  epTotal: number;
  /** 已完成的集数索引（0-based） */
  epIndex: number;
  /** 当前集的分片进度 */
  segment: number;
  segmentTotal: number;
  error: string;
  folder: string;
};

let state: DownloadState = {
  active: false,
  status: "idle",
  ep: 0,
  epTotal: 0,
  epIndex: 0,
  segment: 0,
  segmentTotal: 0,
  error: "",
  folder: "",
};

const listeners = new Set<() => void>();

function emit(patch: Partial<DownloadState>) {
  state = { ...state, ...patch };
  listeners.forEach((fn) => fn());
}

export function subscribe(fn: () => void) {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

export function getDownloadState(): DownloadState {
  return state;
}

export function useDownloadState(): DownloadState {
  return useSyncExternalStore(subscribe, getDownloadState, getDownloadState);
}

let unlisten: UnlistenFn | null = null;

/** 启动时注册一次事件监听。 */
export async function initDownloadListener() {
  if (unlisten) return;
  unlisten = await listen<Record<string, unknown>>("download://progress", (e) => {
    const p = e.payload;
    switch (p.status) {
      case "start":
        emit({ active: true, status: "downloading", ep: p.ep as number, epTotal: p.ep_total as number, epIndex: p.ep_index as number, segment: 0, segmentTotal: 0, error: "" });
        break;
      case "downloading":
        emit({ ep: p.ep as number, segment: p.segment as number, segmentTotal: p.segment_total as number });
        break;
      case "done":
        emit({ ep: p.ep as number, segment: p.segment as number, segmentTotal: p.segment_total as number });
        break;
      case "error":
        emit({ active: false, status: "error", error: p.error as string });
        break;
      case "episode_done":
        emit({ epIndex: p.ep_index as number });
        break;
      case "all_done":
        emit({ active: false, status: "all_done", folder: p.folder as string });
        break;
    }
  });
}

/** 发起下载：拉详情 → 取集数列表 → 调用 Rust 侧 download_series。 */
export async function startDownload(videoId: number, title: string): Promise<void> {
  // 拉详情拿集数列表
  const detail = await api.video(videoId);
  const episodes = (detail.episodes || []).map((e) => e.ep_num);
  if (!episodes.length) throw new Error("该剧暂无集数");
  await api.downloadSeries(videoId, title, episodes);
}

export async function cancelDownload() {
  await api.downloadCancel();
  emit({ active: false, status: "idle" });
}

/** 重置状态（下载完成后或取消后调用）。 */
export function resetDownload() {
  emit({ active: false, status: "idle", ep: 0, epTotal: 0, epIndex: 0, segment: 0, segmentTotal: 0, error: "", folder: "" });
}
