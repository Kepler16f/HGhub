/* 下载状态：监听 Rust 侧 download://tasks 事件，跨页面共享任务列表与进度。
 * 下载任务由 Rust 队列统一串行执行；这里只负责订阅快照和提交管理操作。
 * 注意：必须在应用启动时调用 initDownloadStore()（见 main.tsx），否则收不到进度。 */
import { useSyncExternalStore } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { api, type DiskScan } from "./api";

export type DownloadEpisodeStatus = "pending" | "downloading" | "done" | "failed";
export type DownloadTaskStatus = "queued" | "downloading" | "paused" | "done" | "error";

export type DownloadEpisode = {
  ep: number;
  status: DownloadEpisodeStatus;
  segments: number;
  segments_total: number;
  /** 累计失败重试次数（自动 + 手动） */
  attempts: number;
  error: string;
  /** 该集已写入的字节数（下载中实时更新，完成后为文件大小） */
  bytes?: number;
};

export type DownloadTask = {
  id: number;
  video_id: number;
  title: string;
  folder: string;
  status: DownloadTaskStatus;
  episodes: DownloadEpisode[];
  /** 当前集及分片进度（仅 downloading 时有意义） */
  current_ep: number;
  segment: number;
  segment_total: number;
  error: string;
  created_at: number;
  updated_at: number;
  /** 最近一次解析下载地址所用的线路（origin），切换线路后会变化 */
  line?: string;
  /** 封面地址（来自视频详情，用于卡片缩略图） */
  cover?: string;
  /** 当前下载速度（字节/秒，仅下载中有意义） */
  speed?: number;
};

type Snapshot = { tasks: DownloadTask[]; ready: boolean; concurrency: number };

let snapshot: Snapshot = { tasks: [], ready: false, concurrency: 3 };
const listeners = new Set<() => void>();

function setTasks(tasks: DownloadTask[], concurrency?: number) {
  snapshot = { tasks, ready: true, concurrency: concurrency ?? snapshot.concurrency };
  listeners.forEach((fn) => fn());
}

export function subscribe(fn: () => void) {
  listeners.add(fn);
  return () => listeners.delete(fn);
}

const getSnapshot = () => snapshot;
const getTasks = () => snapshot.tasks;

export function useDownloadTasks(): DownloadTask[] {
  return useSyncExternalStore(subscribe, getTasks, getTasks);
}

export function useDownloadReady(): boolean {
  return useSyncExternalStore(subscribe, () => snapshot.ready, () => snapshot.ready);
}

/** 同时下载任务数（1~5，默认 3）。 */
export function useDownloadConcurrency(): number {
  return useSyncExternalStore(subscribe, () => snapshot.concurrency, () => snapshot.concurrency);
}

export function getDownloadTasks(): DownloadTask[] {
  return snapshot.tasks;
}

async function refresh(): Promise<void> {
  try {
    const r = await api.downloadList();
    const concurrency = typeof r.concurrency === "number" ? r.concurrency : undefined;
    setTasks((r.tasks as DownloadTask[]) || [], concurrency);
  } catch {
    // 非 Tauri 环境（浏览器预览）或后端异常：保留现有快照
    if (!snapshot.ready) setTasks([]);
  }
}

let initPromise: Promise<void> | null = null;
let unlisten: UnlistenFn | null = null;

/** 启动时注册一次事件监听，并拉取一次任务快照。 */
export function initDownloadStore(): Promise<void> {
  if (initPromise) return initPromise;
  initPromise = (async () => {
    try {
      unlisten = await listen<{ tasks?: DownloadTask[] }>("download://tasks", (e) => {
        setTasks(Array.isArray(e.payload?.tasks) ? e.payload.tasks : []);
      });
    } catch {
      // 浏览器预览没有 Tauri 事件系统，忽略
    }
    await refresh();
  })();
  return initPromise;
}

/** 手动刷新（下载管理页打开时调用，避免错过事件）。 */
export async function refreshDownloadTasks(): Promise<void> {
  await refresh();
}

function ensureListening() {
  if (!initPromise) void initDownloadStore();
}

/** 拉取下载面板所需数据：全部集数 + 已下载/已在队列中的集数。 */
export async function loadDownloadInfo(videoId: number, title: string): Promise<{ episodes: number[]; done: number[] }> {
  const [detail, done] = await Promise.all([
    api.video(videoId),
    api.downloadDoneEpisodes(title),
  ]);
  const episodes = (detail.episodes || []).map((e) => e.ep_num);
  const inQueue = snapshot.tasks
    .filter((t) => t.video_id === videoId && t.title === title)
    .flatMap((t) => t.episodes.filter((e) => e.status !== "failed").map((e) => e.ep));
  const merged = Array.from(new Set([...done, ...inQueue]));
  return { episodes, done: episodes.length ? merged.filter((ep) => episodes.includes(ep)) : merged };
}

/** 发起下载：episodes 为下载面板里选中的集数；不传时回退为整部剧。
 *  source 传入播放器正在使用的地址与集数：后端会优先沿用同一条链路，
 *  避免「接口重新解析拿到另一条不通的 CDN」导致播放正常、下载超时。
 *  返回是否真的入队（全部已下载时为 false）。 */
export async function startDownload(
  videoId: number,
  title: string,
  episodes?: number[],
  source?: { url?: string; ep?: number },
  cover?: string,
): Promise<boolean> {
  ensureListening();
  let list = episodes ?? [];
  if (!list.length) {
    // 兼容未传集数的旧调用：先拉详情拿全部集数
    const detail = await api.video(videoId);
    list = (detail.episodes || []).map((e) => e.ep_num);
    if (!cover) cover = detail.cover || undefined;
  }
  if (!list.length) throw new Error("该剧暂无集数");
  const res = await api.downloadSeries(videoId, title, list, source, cover);
  await refresh();
  return !!res?.id;
}

/** 暂停所有正在下载 / 排队中的任务（播放页浮层与下载管理页的「全部暂停」都用它）。 */
export async function pauseAllTasks(): Promise<void> {
  await api.downloadPauseAll();
  await refresh();
}

/** 继续所有已暂停 / 有失败的任务。 */
export async function resumeAllTasks(): Promise<number> {
  const res = await api.downloadResumeAll();
  await refresh();
  return res?.resumed ?? 0;
}

export async function pauseTask(taskId: number): Promise<void> {
  await api.downloadTaskPause(taskId);
  await refresh();
}

/** 设置同时下载任务数（1~5）。调小不会打断已在进行中的任务，只是不再接新的。 */
export async function setConcurrency(value: number): Promise<number> {
  const res = await api.downloadConcurrencySet(value);
  setTasks(snapshot.tasks, res?.value ?? value);
  return res?.value ?? value;
}

export async function resumeTask(taskId: number): Promise<void> {
  await api.downloadTaskResume(taskId);
  await refresh();
}

export async function removeTask(taskId: number): Promise<void> {
  await api.downloadTaskRemove(taskId);
  await refresh();
}

/** 批量移除任务记录（只从下载列表移除，不删除本地文件与播放数据）。 */
export async function clearRecords(ids?: number[]): Promise<number> {
  const res = await api.downloadClearRecords(ids);
  await refresh();
  return res?.removed ?? 0;
}

/** 扫描下载目录（本地文件管理）。 */
export async function scanDownloadDisk(): Promise<DiskScan> {
  return api.downloadDiskScan();
}

/** 删除下载目录里的单集文件 / 整部文件夹（后端会同步任务记录）。 */
export async function deleteDownloadFiles(paths: string[]): Promise<{ removed: number; failed: string[] }> {
  const res = await api.downloadDeleteFiles(paths);
  await refresh();
  return res;
}

/** 用系统文件管理器打开下载目录（可传入其中的子目录 / 文件路径）。 */
export async function openDownloadDir(path?: string): Promise<void> {
  await api.downloadOpenDir(path);
}

/** 单集重试：只把这一集重新排队，其他集不受影响。 */
export async function retryEpisode(taskId: number, ep: number): Promise<void> {
  await api.downloadEpisodeRetry(taskId, ep);
  await refresh();
}

/* ── 展示格式化 ─────────────────────────────────────────── */

/** 字节数 → 人类可读（B / KB / MB / GB） */
export function formatBytes(bytes: number | undefined): string {
  const v = Number(bytes) || 0;
  if (v <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let n = v;
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i += 1;
  }
  return `${n >= 100 || i === 0 ? Math.round(n) : n.toFixed(1)} ${units[i]}`;
}

/** 速度（字节/秒）→ "1.2 MB/s"；无速度返回空串 */
export function formatSpeed(bytesPerSec: number | undefined): string {
  const v = Number(bytesPerSec) || 0;
  return v > 0 ? `${formatBytes(v)}/s` : "";
}

/** 任务总字节：优先用后端统计，旧记录回退为各集字节求和 */
export function taskBytes(task: DownloadTask): number {
  const fromEpisodes = task.episodes.reduce((sum, e) => sum + (Number(e.bytes) || 0), 0);
  return Math.max(fromEpisodes, 0);
}

/** 任务整体进度（0~100）：已完成集数 + 当前集的分片进度。 */
export function taskPercent(task: DownloadTask): number {
  const total = task.episodes.length;
  if (!total) return 0;
  const done = task.episodes.filter((e) => e.status === "done").length;
  const frac = task.status === "downloading" && task.segment_total > 0 ? task.segment / task.segment_total : 0;
  return Math.min(100, Math.max(0, Math.round(((done + frac) / total) * 100)));
}

export function taskDoneCount(task: DownloadTask): number {
  return task.episodes.filter((e) => e.status === "done").length;
}

export function taskFailedEpisodes(task: DownloadTask): number[] {
  return task.episodes.filter((e) => e.status === "failed").map((e) => e.ep);
}
