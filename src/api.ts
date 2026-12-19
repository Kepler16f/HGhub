import { invoke } from "@tauri-apps/api/core";
import type {
  CommentPage, Detail, Paged, PlayInfo, Post, RankItem, User, VideoCard,
} from "./types";

/* ── 运行环境 ───────────────────────────────────────────── */

/** 应用版本（构建时由 vite.config.ts 从 package.json 注入） */
export const APP_VERSION = __APP_VERSION__;

const ua = navigator.userAgent;
/** iPhone 的 UA 也带「like Mac OS X」，必须先于 macOS 判断；iPadOS 默认伪装成 Mac，用触点数区分。 */
export const isIos =
  /iPhone|iPad|iPod/i.test(ua) ||
  (/Macintosh/i.test(ua) && navigator.maxTouchPoints > 1) ||
  (typeof navigator.platform === "string" && navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
export const isAndroid = /Android/i.test(ua);
export const isMacos = !isIos && /Macintosh|Mac OS X/i.test(ua);
export const isLinux = !isAndroid && !isIos && /Linux/i.test(ua);
export const platform: "android" | "ios" | "windows" | "macos" | "linux" =
  isAndroid ? "android" : isIos ? "ios" : isMacos ? "macos" : isLinux ? "linux" : "windows";
/** 移动端（安卓 / iOS）共用触屏界面 */
export const isMobile = isAndroid || isIos;

/** 自定义协议地址随平台不同（见 tauri `register_asynchronous_uri_scheme_protocol` 文档）：
 *  Windows / Android → `http://<scheme>.localhost`
 *  macOS / iOS / Linux → `<scheme>://localhost`
 *  Rust 侧 `src-tauri/src/lib.rs` 里改写 m3u8 用的 scheme 必须与此一致。 */
export const LOCAL = isMacos || isIos || isLinux ? "hg://localhost" : "http://hg.localhost";

/** src 是否已是本地协议地址（避免在详情页把代理地址再包一层） */
export const isLocalMedia = (src: string) => src.startsWith(`${LOCAL}/`);

/** 封面：经本地协议解密（站点封面是 AES 密文）。 */
export const cover = (url?: string, _w = 480) =>
  url ? `${LOCAL}/img?u=${encodeURIComponent(url)}` : "";

/** 播放列表：经本地协议改写分片地址，规避 CORS 与防盗链。 */
export const playlist = (url: string) => `${LOCAL}/hls?u=${encodeURIComponent(url)}`;

/** 本地已下载视频：经本地协议读取文件（支持 Range，可拖动进度），不消耗流量。 */
export const localFile = (path: string) => `${LOCAL}/file?p=${encodeURIComponent(path)}`;

/** 本地已下载的 TS 视频：包装成单分片 HLS（原生 video 无法解码 TS），交给 hls.js 播放。 */
export const localHls = (path: string) => `${LOCAL}/localhls?p=${encodeURIComponent(path)}`;

/* ── 调用封装 ───────────────────────────────────────────── */

/** 写一行到应用数据目录 debug.log（用户反馈「打不开」时要的就是它） */
export const logLine = (msg: string) => invoke("debug_log", { msg }).catch(() => {});

/** 安卓状态栏：透明背景 + 图标明暗跟随应用主题，返回状态栏高度（CSS px）。非 Android 返回 0。 */
export async function applyAndroidStatusBar(dark: boolean): Promise<number> {
  if (!isAndroid) return 0;
  try {
    const top = await invoke<number>("android_status_bar_apply", { dark });
    return typeof top === "number" && Number.isFinite(top) ? top : 0;
  } catch {
    // 旧宿主或原生插件缺失时保持现状即可
    return 0;
  }
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return (await invoke(cmd, args)) as T;
  } catch (e) {
    const msg = typeof e === "string" ? e : "请求失败，请检查网络";
    // 落盘完整错误链（dns error / connection refused / 证书错误…），toast 只显示截断版
    logLine(`[api] ${cmd} → ${msg}`);
    const status = /^HTTP (\d{3})\b/.exec(msg)?.[1];
    if (status) {
      throw new Error(`服务器请求失败（HTTP ${status}），请稍后重试或在设置中切换线路`);
    }
    throw new Error(msg.length > 140 ? `${msg.slice(0, 140)}…` : msg);
  }
}

/* ── 接口 ───────────────────────────────────────────────── */

export const api = {
  boot: () =>
    call<{
      user: User | null;
      logged_in: boolean;
      base: string;
      strict_security?: boolean;
      cli_relaxed?: boolean;
    }>("app_boot"),
  securitySet: (strict: boolean) => call<boolean>("security_set", { strict }),
  login: (username: string, password: string) =>
    call<{ user: User }>("api_login", { username, password }),
  register: (username: string, password: string, email = "") =>
    call<{ user: User }>("api_register", { username, password, email }),
  logout: () => call<{ ok: boolean }>("api_logout"),
  me: () => call<User>("api_me"),

  feed: (page = 1, size = 20) => call<Paged<VideoCard>>("api_feed", { page, size }),
  category: (cate: string, page = 1, size = 20) =>
    call<Paged<VideoCard>>("api_category", { cate, page, size }),
  rank: (kind: "hot" | "recommend" | "potential") =>
    call<{ type: string; items: RankItem[] }>("api_rank", { kind }),
  search: (q: string, page = 1, size = 20) =>
    call<{ items: VideoCard[]; pagination: Paged<VideoCard>["pagination"]; keyword: string }>(
      "api_search", { q, page, size },
    ),
  posts: (page = 1, size = 20) => call<Paged<Post>>("api_posts", { page, size }),
  post: (id: number) => call<Post & { content?: string; video_url?: string }>("api_post", { id }),

  video: (id: number) => call<Detail>("api_video", { id }),
  play: (id: number, ep: number) => call<PlayInfo>("api_play", { id, ep }),

  comments: (id: number, ep: number, page = 1, size = 20) =>
    call<CommentPage>("api_comments", { id, ep, page, size }),
  commentSend: (id: number, ep: number, text: string, replyId?: number) =>
    call<unknown>("api_comment_send", { id, ep, text, replyId: replyId ?? null }),

  clearCache: () => invoke<void>("cache_clear"),
  netDiag: () => invoke<Record<string, unknown>>("net_diag"),
  postLike: (id: number, on: boolean) => invoke<unknown>("api_post_like", { id, on }),
  postCollect: (id: number, on: boolean) => invoke<unknown>("api_post_collect", { id, on }),
  postComments: (id: number, page: number, size: number) => call<CommentPage>("api_post_comments", { id, page, size }),
  like: (id: number, ep: number, on: boolean) => call<unknown>("api_like", { id, ep, on }),
  collect: (id: number, on: boolean) => call<unknown>("api_collect", { id, on }),
  follow: (uid: number, on: boolean) => call<unknown>("api_follow", { uid, on }),

  /* 线路（数据源）：固定线路写死在 Rust 侧，镜像线路按需从地址发布页拉取 */
  lineState: () => call<LineState>("line_state"),
  lineSet: (url: string) => call<string>("line_set", { url }),
  lineMirrors: () => call<LineMirrors>("line_mirrors"),
  /** 可达性探测：后端每测完一条会推 `line://probe` 事件（见 lineStore.ts），
   *  返回值是完整数组，事件不可用时兜底。 */
  lineProbe: (urls: string[]) => call<LineProbe[]>("line_probe", { urls }),

  /* 更新检查：对比 GitHub Release 的 tag */
  checkUpdate: () => call<UpdateInfo>("check_update"),
  openUrl: (url: string) => call<void>("open_url", { url }),

  /* 下载：播放列表（单部剧全部集数） */
  downloadDirGet: () => call<{ dir: string; default: string }>("download_dir_get"),
  downloadDirSet: (dir: string) => call<string>("download_dir_set", { dir }),
  /** 已下载完成的集数（用于下载面板置灰，避免重复下载） */
  downloadDoneEpisodes: (title: string) => call<number[]>("download_done_episodes", { title }),
  /** 已下载剧集的本地文件（未下载返回 null）：播放时优先用它，命中后不再请求在线地址。
   *  container 为 ts 时需走 localHls 包装播放，mp4 可直接用 localFile 播放。 */
  downloadLocalPath: (videoId: number, ep: number, title?: string) =>
    call<{ path: string; container: "mp4" | "ts" } | null>("download_local_path", { videoId, ep, title: title || null }),
  /** 安卓端存储权限：首次下载前检查 / 触发申请（桌面端恒为 true） */
  downloadPermissionCheck: () => call<boolean>("download_permission_check"),
  downloadPermissionRequest: () => call<void>("download_permission_request"),
  /** 下载任务列表（下载管理页 + 全局进度） */
  downloadList: () => call<{ tasks: unknown[]; concurrency?: number }>("download_list"),
  /** 同时下载任务数（默认 3，可调 1~5） */
  downloadConcurrencyGet: () =>
    call<{ value: number; min: number; max: number; default: number }>("download_concurrency_get"),
  downloadConcurrencySet: (concurrency: number) =>
    call<{ value: number }>("download_concurrency_set", { concurrency }),
  /** 发起下载：入队；同一部剧重复发起会合并集数。
   *  source 传入播放器当前正在使用的地址与集数，下载会优先沿用它（同一条链路），
   *  拿不到或已过期时后端再按当前线路重新解析。 */
  downloadSeries: (
    videoId: number,
    title: string,
    episodes: number[],
    source?: { url?: string; ep?: number },
    cover?: string,
  ) =>
    call<{ id: number | null; already?: boolean }>("download_series", {
      videoId,
      title,
      episodes,
      sourceUrl: source?.url || null,
      sourceEp: source?.ep ?? null,
      cover: cover || null,
    }),
  /** 暂停当前正在下载的任务（兼容旧入口） */
  downloadCancel: () => call<void>("download_cancel"),
  downloadTaskPause: (taskId: number) => call<void>("download_task_pause", { taskId }),
  /** 继续 / 重试任务（失败集数会重新排队） */
  downloadTaskResume: (taskId: number) => call<void>("download_task_resume", { taskId }),
  downloadTaskRemove: (taskId: number) => call<void>("download_task_remove", { taskId }),
  /** 单集重试：把指定集重新放回下载队列 */
  downloadEpisodeRetry: (taskId: number, ep: number) => call<void>("download_episode_retry", { taskId, ep }),
  /** 暂停全部任务 */
  downloadPauseAll: () => call<{ paused: number }>("download_pause_all"),
  /** 继续全部已暂停 / 有失败的任务 */
  downloadResumeAll: () => call<{ resumed: number }>("download_resume_all"),
  /** 清理任务记录（不删除磁盘文件）；不传 ids 时清理所有已结束记录 */
  downloadClearRecords: (ids?: number[]) =>
    call<{ removed: number }>("download_clear_records", { ids: ids ?? null }),
  /** 扫描下载目录：已下载剧集、单集大小与是否仍有任务记录 */
  downloadDiskScan: () => call<DiskScan>("download_disk_scan"),
  /** 删除已下载的单集文件或整部剧文件夹 */
  downloadDeleteFiles: (paths: string[]) =>
    call<{ removed: number; failed: string[] }>("download_delete_files", { paths }),
  /** 用系统文件管理器打开下载目录（或其中的子目录） */
  downloadOpenDir: (path?: string) =>
    call<void>("download_open_dir", { path: path || null }),
  /** 保存 / 更新已下载目录的播放元数据（无任务记录的残留目录补全信息用） */
  downloadLibraryUpsert: (videoId: number, title: string, cover: string, folder: string) =>
    call<void>("download_library_upsert", { videoId, title, cover: cover || null, folder }),
};

/* ── 更新检查 ───────────────────────────────────────────── */

export type UpdateInfo = {
  current: string;
  latest: string;
  tag?: string;
  has_update: boolean;
  url: string;
  name?: string;
  published_at?: string;
  notes?: string;
};

/* ── 线路（数据源） ─────────────────────────────────────── */

export type LineItem = { name?: string; url: string; host?: string };
export type LineState = { base: string; default: string; fixed: LineItem[] };
export type LineMirrors = { source: string; script?: string; items: LineItem[] };
/** 单条线路的测速结果。`ms` 是接口握手延迟，`kbps` 是真实拉流吞吐（可能测不出）。 */
export type LineProbe = {
  url: string;
  ok: boolean;
  status?: number | null;
  ms: number;
  kbps?: number | null;
  error?: string;
};

/** `https://a.b/c` → `a.b`（线路展示用） */
export const hostOf = (url: string) => {
  try { return new URL(url).host; } catch { return url.replace(/^https?:\/\//, "").replace(/\/.*$/, ""); }
};

/* ── 下载目录扫描（本地文件管理） ─────────────────────────── */

/** 下载目录里的单个视频文件（一集） */
export type DiskEpisode = {
  ep: number;
  file: string;
  path: string;
  size: number;
  modified: number;
};

/** 下载目录里的一个剧集文件夹 */
export type DiskSeries = {
  title: string;
  folder: string;
  path: string;
  episodes: DiskEpisode[];
  size: number;
  modified: number;
  /** 是否仍有对应的下载任务记录；false 表示记录已移除但文件仍在的残留目录 */
  tracked: boolean;
  video_id: number;
  /** 封面地址（来自任务记录或下载库，无记录时为空） */
  cover: string;
  active: boolean;
  task_id: number;
};

export type DiskScan = {
  root: string;
  total_size: number;
  total_episodes: number;
  series: DiskSeries[];
};

/* ── 自检：验证 webview → 本地协议 → 上游 的取流链路 ───────── */
export async function selfTest(): Promise<string> {
  const steps: string[] = [];
  try {
    const info = await api.play(117, 3);
    steps.push(`play:${info?.video_url ? "ok" : "empty"}`);
    const hlsUrl = `${LOCAL}/hls?u=${encodeURIComponent(info.video_url)}`;
    const r1 = await fetch(hlsUrl);
    const txt = await r1.text();
    steps.push(`hls:${r1.status}/${txt.length}/${txt.startsWith("#EXTM3U") ? "m3u8" : "bad"}`);
    const keyLine = txt.split("\n").find((l) => l.startsWith("#EXT-X-KEY"));
    if (keyLine) {
      const m = keyLine.match(/URI="([^"]+)"/);
      if (m) {
        const rustUrl = m[1];
        steps.push(`rustUrl:${rustUrl.slice(0, 60)}`);
        // A/B：用 JS 重新编码同一条上游地址
        const inner = decodeURIComponent(rustUrl.split("?u=")[1] || "");
        steps.push(`inner:${inner.slice(0, 50)}`);
        try {
          const rk = await fetch(rustUrl);
          const bk = await rk.arrayBuffer();
          steps.push(`keyRust:${rk.status}/${bk.byteLength}`);
        } catch (e) { steps.push(`keyRust:throw:${(e as Error).message.slice(0, 30)}`); }
        try {
          const rk2 = await fetch(`${LOCAL}/seg?u=${encodeURIComponent(inner)}`);
          const bk2 = await rk2.arrayBuffer();
          steps.push(`keyJs:${rk2.status}/${bk2.byteLength}`);
        } catch (e) { steps.push(`keyJs:throw:${(e as Error).message.slice(0, 30)}`); }
      }
    }
    const segLine = txt.split("\n").find((l) => l && !l.startsWith("#") && l.includes("/seg?u="));
    if (segLine) {
      try {
        const r2 = await fetch(segLine.trim());
        const buf = await r2.arrayBuffer();
        steps.push(`seg:${r2.status}/${buf.byteLength}`);
      } catch (e) { steps.push(`seg:throw:${(e as Error).message.slice(0, 40)}`); }
    } else steps.push("seg:no-line");
  } catch (e) {
    steps.push(`err:${(e as Error).message.slice(0, 60)}`);
  }
  return steps.join(" | ");
}

/* ── 格式化 ─────────────────────────────────────────────── */

export const fmt = (n: number | undefined) => {
  const v = Number(n) || 0;
  if (v >= 100_000_000) return `${(v / 100_000_000).toFixed(1).replace(/\.0$/, "")}亿`;
  if (v >= 10_000) return `${(v / 10_000).toFixed(1).replace(/\.0$/, "")}万`;
  return String(v);
};

export const fmtTime = (s: number) => {
  if (!isFinite(s) || s < 0) s = 0;
  const m = Math.floor(s / 60);
  const ss = Math.floor(s % 60);
  return `${m}:${ss.toString().padStart(2, "0")}`;
};

export const dur = (s?: number | string) => {
  const n = Number(s) || 0;
  if (n <= 0) return "";
  const m = Math.floor(n / 60);
  const ss = n % 60;
  return `${m}:${String(ss).padStart(2, "0")}`;
};

/** 非 m3u8 媒体（mp4 等）走 /seg 原样透传 */
export function directMedia(url: string): string {
  return `${LOCAL}/seg?u=${encodeURIComponent(url)}`;
}

/** 按扩展名选择代理方式：m3u8 → 播放列表改写；其它 → 原样透传 */
export function mediaUrl(url: string): string {
  return /\.m3u8(\?|$)/i.test(url) ? playlist(url) : directMedia(url);
}
