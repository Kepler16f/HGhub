/* 下载管理共享模块：目录归一化、集数区间格式化、更新提示结构，
 * 以及 Downloads 页面与安卓下载页面共用的状态样式和小组件，避免两边逻辑漂移。 */
import { useEffect, useState } from "react";
import { cover } from "./api";
import type { DownloadEpisodeStatus, DownloadTaskStatus } from "./downloadStore";
import { IFolder } from "./icons";

/** 统一路径分隔符与末尾斜杠，用于任务目录与磁盘扫描结果匹配 */
export const normPath = (p: string) => p.replace(/\\/g, "/").replace(/\/+$/, "");
export const samePath = (a: string, b: string) => normPath(a).toLowerCase() === normPath(b).toLowerCase();
/** 剧集更新提示 / 检查中状态的 key（按目录归一化，任务与本地文件夹共用） */
export const folderKey = (folder: string) => normPath(folder).toLowerCase();

/** 集数压缩显示：[13,14,15,17] → "13-15、17" */
export function formatEpRanges(eps: number[]): string {
  const sorted = Array.from(new Set(eps)).sort((a, b) => a - b);
  const parts: string[] = [];
  let i = 0;
  while (i < sorted.length) {
    let j = i;
    while (j + 1 < sorted.length && sorted[j + 1] === sorted[j] + 1) j += 1;
    parts.push(i === j ? String(sorted[i]) : `${sorted[i]}-${sorted[j]}`);
    i = j + 1;
  }
  return parts.join("、");
}

/** 从视频详情里取全部可下载集数：优先 episodes 列表，缺失时用总集数兜底 */
export function detailEpisodeNums(detail: {
  episodes?: { ep_num: number }[];
  episode_count?: number;
  total_episodes?: number;
}): number[] {
  const eps = (detail.episodes || []).map((e) => Number(e.ep_num)).filter((n) => n > 0);
  if (eps.length) return Array.from(new Set(eps)).sort((a, b) => a - b);
  const n = Math.max(Number(detail.episode_count) || 0, Number(detail.total_episodes) || 0);
  return Array.from({ length: n }, (_, i) => i + 1);
}

/** 某部已下载剧集检查到的新剧集提示 */
export type UpdateHint = {
  /** 归一化后的目录 key，用于去重与选择 */
  key: string;
  videoId: number;
  title: string;
  cover: string;
  newEps: number[];
};

/** 全部检查更新的进度（done/total 用于按钮文案） */
export type UpdateCheckProgress = {
  done: number;
  total: number;
  failed: number;
};

/** 最近一次全部检查更新的结果摘要 */
export type UpdateCheckSummary = {
  at: number;
  updatable: number;
  failed: number;
};

/* ——— 两个下载页面共用的小组件 ——— */

/** 任务状态徽标：文案 / 配色 / 进度条颜色 */
export const STATUS_META: Record<DownloadTaskStatus, { label: string; cls: string; bar: string }> = {
  queued: { label: "排队中", cls: "text-cyan bg-cyan/12", bar: "var(--p-primary)" },
  downloading: { label: "下载中", cls: "text-primary bg-primary/14", bar: "var(--p-primary)" },
  paused: { label: "已暂停", cls: "text-mut bg-s3", bar: "var(--p-dim)" },
  done: { label: "已完成", cls: "text-mint bg-mint/12", bar: "var(--p-success)" },
  error: { label: "有失败", cls: "text-danger bg-danger/12", bar: "var(--p-danger)" },
};

/** 单集状态圆点配色 */
export const EPISODE_META: Record<DownloadEpisodeStatus, { dot: string }> = {
  pending: { dot: "bg-dim/50" },
  downloading: { dot: "bg-primary" },
  done: { dot: "bg-mint" },
  failed: { dot: "bg-danger" },
};

/** 秒级时间戳 → "MM-DD HH:mm"（跨年显示完整日期） */
export function fmtDate(ts: number): string {
  if (!ts) return "—";
  const d = new Date(ts * 1000);
  const now = new Date();
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return d.getFullYear() === now.getFullYear() ? `${mm}-${dd} ${hh}:${mi}` : `${d.getFullYear()}-${mm}-${dd}`;
}

/** 细进度条：active 时带流动动画，color 可覆盖默认主题色 */
export function ProgressBar({ pct, active, color }: { pct: number; active?: boolean; color?: string }) {
  return (
    <div className={`dl-bar h-1.5 ${active ? "is-active" : ""}`}>
      <i style={{ width: `${Math.min(100, Math.max(0, pct))}%`, background: color || "var(--p-primary)" }} />
    </div>
  );
}

/** 封面缩略图（任务卡 / 详情 / 更多弹层 / 更新面板共用）：
 *  有封面显示封面（加载中带 shimmer），无封面或加载失败显示剧名首字；active 时叠加加载遮罩 */
export function Thumb({ coverUrl, title, size = 56, active }: { coverUrl?: string; title: string; size?: number; active?: boolean }) {
  const [broken, setBroken] = useState(false);
  useEffect(() => { setBroken(false); }, [coverUrl]);
  const initial = title.trim().charAt(0) || "剧";
  const show = !!coverUrl && !broken;
  return (
    <div className="relative shrink-0 rounded-(--r-sm) overflow-hidden bg-s3" style={{ width: size, height: size }}>
      {show ? (
        <>
          <div className="absolute inset-0 shimmer" />
          <img src={cover(coverUrl)} alt="" loading="lazy" draggable={false} onError={() => setBroken(true)}
            className="absolute inset-0 w-full h-full object-cover" />
        </>
      ) : (
        <div className="absolute inset-0 flex items-center justify-center bg-pc text-on-pc font-bold"
          style={{ fontSize: Math.round(size * 0.36) }}>{initial}</div>
      )}
      {active && (
        <div className="absolute inset-0 bg-black/35 flex items-center justify-center">
          <span className="w-5 h-5 spinner" />
        </div>
      )}
    </div>
  );
}

/** 本地文件夹缩略图：tracked 主色 / orphan 琥珀色，无封面显示文件夹图标 */
export function FolderThumb({ coverUrl, tone, size = 42 }: { coverUrl?: string; tone: "tracked" | "orphan"; size?: number }) {
  const [broken, setBroken] = useState(false);
  useEffect(() => { setBroken(false); }, [coverUrl]);
  const show = !!coverUrl && !broken;
  return (
    <div className={`relative shrink-0 rounded-(--r-sm) overflow-hidden flex items-center justify-center ${
      tone === "tracked" ? "bg-primary/12 text-primary" : "bg-amber/12 text-amber"
    }`} style={{ width: size, height: size }}>
      {show ? (
        <>
          <div className="absolute inset-0 shimmer" />
          <img src={cover(coverUrl)} alt="" loading="lazy" draggable={false} onError={() => setBroken(true)}
            className="absolute inset-0 w-full h-full object-cover" />
        </>
      ) : (
        <IFolder size={Math.round(size * 0.45)} />
      )}
    </div>
  );
}
