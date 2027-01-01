import { useState, type ReactNode } from "react";
import { type DiskEpisode, type DiskScan, type DiskSeries } from "../api";
import {
  formatBytes, formatSpeed, taskBytes, taskDoneCount, taskFailedEpisodes, taskPercent,
  type DownloadTask,
} from "../downloadStore";
import {
  EPISODE_META, FolderThumb, fmtDate, folderKey, ProgressBar, samePath, STATUS_META, Thumb,
  type UpdateCheckProgress, type UpdateCheckSummary, type UpdateHint,
} from "../downloadShared";
import { Empty, Sheet } from "../components/ui";
import {
  IBack, IBroom, IBox, ICheckBox, IChevR, IChevronDown, IChevronUp, IClose, IDownload, IEye,
  IFolder, IMore, IPauseF, IPlayF, IRefresh, ISettings, ISpeed, ITrash, IWarn,
} from "../icons";

export type DownloadFilter = "all" | "active" | "done" | "error" | "files";

/** 安卓下载页控制器：数据与动作全部由 Downloads 页面注入，本组件只负责移动端展示与局部交互 */
export type AndroidDownloadsCtrl = {
  tasks: DownloadTask[];
  /** 当前筛选下已排序的任务（供「全部 / 未完成 / 已完成」标签共用） */
  sortedTasks: DownloadTask[];
  filter: DownloadFilter;
  setFilter: (f: DownloadFilter) => void;
  disk: DiskScan | null;
  diskLoading: boolean;
  diskError: string;
  pending: string | null;
  /* 聚合概览 */
  totalBytes: number;
  totalFiles: number;
  dirPath: string;
  concurrency: number;
  activeCount: number;
  resumableCount: number;
  finishedCount: number;
  errorCount: number;
  unfinishedCount: number;
  totalSpeed: number;
  /* 统一检查更新 / 可更新集合 */
  updatesByKey: Record<string, UpdateHint>;
  updateList: UpdateHint[];
  updateEpsTotal: number;
  checkingAll: UpdateCheckProgress | null;
  lastCheck: UpdateCheckSummary | null;
  onCheckAll: () => void;
  onOpenUpdates: () => void;
  /* 任务操作 */
  onPlayTask: (task: DownloadTask, ep?: number) => void;
  onOpenTaskPage: (task: DownloadTask) => void;
  onPauseTask: (task: DownloadTask) => void;
  onResumeTask: (task: DownloadTask) => void;
  onRetryEpisode: (task: DownloadTask, ep: number) => void;
  onRemoveTask: (task: DownloadTask) => void;
  onDeleteEpisode: (task: DownloadTask, ep: number, path: string | undefined, bytes: number) => void;
  onPauseAll: () => void;
  onResumeAll: () => void;
  onRefresh: () => void;
  /* 本地文件 */
  onRescan: () => void;
  onOpenFolderPage: (s: DiskSeries, ep?: number) => void;
  onDeleteFolder: (s: DiskSeries) => void;
  onDeleteDiskFile: (s: DiskSeries, f: DiskEpisode) => void;
  onDeleteOrphans: (paths: string[], files: number, bytes: number) => void;
  /* 批量选择 */
  selectMode: boolean;
  onSetSelectMode: (on: boolean) => void;
  checkedIds: Set<number>;
  toggleChecked: (id: number) => void;
  toggleSelectAll: () => void;
  allChecked: boolean;
  pickedActiveCount: number;
  pickedResumableCount: number;
  pickedErrorCount: number;
  onBatchPause: () => void;
  onBatchResume: () => void;
  onBatchRetry: () => void;
  onBatchRemove: () => void;
  /* 设置 */
  onSetConcurrency: (n: number) => void;
  onBack: () => void;
};

/** 底部弹层里的单行操作 */
function SheetAction({ icon, label, hint, danger, onClick }: {
  icon: ReactNode; label: string; hint?: string; danger?: boolean; onClick: () => void;
}) {
  return (
    <button onClick={onClick}
      className={`w-full flex items-center gap-3 px-3.5 py-3 text-left pressable ${danger ? "text-danger" : "text-on/90"}`}>
      <span className={`shrink-0 ${danger ? "text-danger" : "text-primary"}`}>{icon}</span>
      <span className="flex-1 min-w-0 text-[12.5px] font-semibold">
        {label}
        {hint && <span className="ml-1.5 text-[10px] font-normal text-dim">{hint}</span>}
      </span>
      <IChevR size={14} className="text-dim shrink-0" />
    </button>
  );
}

function BatchBtn({ icon, children, disabled, onClick }: {
  icon: ReactNode; children: ReactNode; disabled?: boolean; onClick: () => void;
}) {
  return (
    <button disabled={disabled} onClick={onClick}
      className="shrink-0 inline-flex items-center justify-center gap-1.5 h-8 px-3 rounded-(--r-ctl) bg-s3 text-on/85 text-[11.5px] font-semibold pressable disabled:opacity-50">
      {icon}{children}
    </button>
  );
}

/* 安卓下载页：信息聚合（存储/进度/更新集中在一张概览卡）+ 精简卡片操作（主操作 + 更多弹层）。
   入口：我的 → 下载管理 */
export default function AndroidDownloads({ ctrl }: { ctrl: AndroidDownloadsCtrl }) {
  const [expanded, setExpanded] = useState<Set<number>>(new Set());
  const [openFolders, setOpenFolders] = useState<Set<string>>(new Set());
  const [actionTaskId, setActionTaskId] = useState<number | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);

  /** 弹层里的任务取最新快照，避免下载进度更新后显示旧数据 */
  const actionTask = actionTaskId == null ? null : ctrl.tasks.find((t) => t.id === actionTaskId) || null;

  const toggleExpanded = (id: number) => setExpanded((prev) => {
    const next = new Set(prev);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    return next;
  });

  const toggleFolder = (path: string) => setOpenFolders((prev) => {
    const next = new Set(prev);
    if (next.has(path)) next.delete(path);
    else next.add(path);
    return next;
  });

  const tabs: { key: DownloadFilter; label: string; count: number }[] = [
    { key: "all", label: "全部", count: ctrl.tasks.length },
    { key: "active", label: "未完成", count: ctrl.unfinishedCount },
    { key: "done", label: "已完成", count: ctrl.finishedCount },
    { key: "files", label: "本地", count: ctrl.disk?.series.length ?? 0 },
  ];

  /** 任务主操作：同一时间只强调一个主按钮，其余收进「更多」 */
  const renderPrimary = (task: DownloadTask, done: number, failed: number[]) => {
    if (task.status === "downloading" || task.status === "queued") {
      return (
        <button disabled={!!ctrl.pending} onClick={() => ctrl.onPauseTask(task)}
          className="h-8 px-3 rounded-(--r-ctl) bg-s3 text-[11.5px] font-semibold text-on/85 inline-flex items-center gap-1.5 pressable disabled:opacity-50">
          <IPauseF size={10} />{task.status === "queued" ? "取消排队" : "暂停"}
        </button>
      );
    }
    if (task.status === "paused" || task.status === "error") {
      return (
        <button disabled={!!ctrl.pending} onClick={() => ctrl.onResumeTask(task)}
          className="h-8 px-3 rounded-(--r-ctl) bg-primary text-on-primary text-[11.5px] font-semibold inline-flex items-center gap-1.5 pressable disabled:opacity-50">
          {task.status === "error" ? <IRefresh size={11} /> : <IPlayF size={10} />}
          {task.status === "error" && failed.length ? `重试 ${failed.length} 集` : "继续下载"}
        </button>
      );
    }
    if (done > 0) {
      return (
        <button disabled={!!ctrl.pending} onClick={() => ctrl.onPlayTask(task)}
          className="h-8 px-3 rounded-(--r-ctl) bg-primary text-on-primary text-[11.5px] font-semibold inline-flex items-center gap-1.5 pressable disabled:opacity-50">
          <IPlayF size={10} />播放缓存
        </button>
      );
    }
    return null;
  };

  /** 剧集列表（展开后显示，按集号排序） */
  const renderEpisodes = (task: DownloadTask) => {
    const episodes = [...task.episodes].sort((a, b) => a.ep - b.ep);
    const done = taskDoneCount(task);
    const failed = taskFailedEpisodes(task).length;
    const diskFolder = ctrl.disk?.series.find((s) => samePath(s.folder, task.folder));
    return (
      <div>
        <div className="flex items-center gap-2 mb-2">
          <span className="text-[11px] font-semibold text-on/85 shrink-0">剧集列表</span>
          <span className="flex-1 min-w-0 text-[10px] text-dim tabular-nums truncate">
            {episodes.length} 集 · 已完成 {done}{failed ? ` · 失败 ${failed}` : ""}
          </span>
          <button onClick={() => ctrl.onOpenTaskPage(task)}
            className="shrink-0 inline-flex items-center gap-1 h-7 px-2.5 rounded-(--r-ctl) bg-s3 text-[10.5px] text-on/80 pressable">
            <IEye size={11} />打开页面
          </button>
        </div>
        <div className="rounded-(--r-sm) bg-s3/40 divide-y divide-on/6 max-h-[280px] scroll-y scroll-chain">
          {episodes.map((e) => {
            const em = EPISODE_META[e.status] || EPISODE_META.pending;
            const diskFile = diskFolder?.episodes.find((f) => f.ep === e.ep);
            const epBytes = (Number(e.bytes) || 0) || diskFile?.size || 0;
            return (
              <div key={e.ep} className="flex items-center gap-2 px-2.5 py-2">
                <span className={`w-1.5 h-1.5 rounded-full shrink-0 ${em.dot}`} />
                <span className="w-[46px] shrink-0 text-[11.5px] font-semibold text-on/90 tabular-nums">第{e.ep}集</span>
                <div className="flex-1 min-w-0 text-[10.5px] leading-tight">
                  {e.status === "downloading" ? (
                    <span className="text-primary tabular-nums">
                      {e.segments_total > 0 ? `分片 ${e.segments}/${e.segments_total}` : "正在获取播放列表…"}
                      {epBytes > 0 ? ` · ${formatBytes(epBytes)}` : ""}
                    </span>
                  ) : e.status === "failed" ? (
                    <span className="text-danger/90 block truncate" title={e.error}>
                      {e.error || "下载失败"}{e.attempts > 0 ? ` · 已重试 ${e.attempts} 次` : ""}
                    </span>
                  ) : e.status === "done" ? (
                    <span className="text-mut">已保存{epBytes > 0 ? ` · ${formatBytes(epBytes)}` : ""}</span>
                  ) : (
                    <span className="text-dim">等待下载</span>
                  )}
                </div>
                {e.status === "failed" && (
                  <button disabled={!!ctrl.pending} onClick={() => ctrl.onRetryEpisode(task, e.ep)}
                    className="shrink-0 inline-flex items-center gap-1 h-7 px-2.5 rounded-(--r-ctl) bg-s3 text-[10.5px] text-primary pressable disabled:opacity-50">
                    <IRefresh size={11} />重试
                  </button>
                )}
                {e.status === "done" && (
                  <div className="shrink-0 flex items-center gap-1">
                    <button onClick={() => ctrl.onPlayTask(task, e.ep)} aria-label={`播放第${e.ep}集`}
                      className="w-7 h-7 rounded-(--r-ctl) bg-s3 text-primary flex items-center justify-center pressable">
                      <IPlayF size={10} />
                    </button>
                    <button disabled={!!ctrl.pending || !diskFile} onClick={() => ctrl.onDeleteEpisode(task, e.ep, diskFile?.path, epBytes)}
                      aria-label={`删除第${e.ep}集本地文件`} title="删除这一集的本地文件"
                      className="w-7 h-7 rounded-(--r-ctl) bg-s3 text-mut flex items-center justify-center pressable disabled:opacity-40">
                      <ITrash size={11} />
                    </button>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </div>
    );
  };

  /* ——— 任务卡片 ——— */
  const renderTaskCard = (task: DownloadTask) => {
    const done = taskDoneCount(task);
    const total = task.episodes.length;
    const failed = taskFailedEpisodes(task);
    const pct = taskPercent(task);
    const meta = STATUS_META[task.status] || STATUS_META.paused;
    const downloading = task.status === "downloading";
    const open = expanded.has(task.id);
    const checked = ctrl.checkedIds.has(task.id);
    const size = taskBytes(task);
    const speed = formatSpeed(task.speed);
    const title = task.title || `视频 ${task.video_id}`;
    const hint = ctrl.updatesByKey[folderKey(task.folder)];

    return (
      <div key={task.id}
        onClick={() => { if (ctrl.selectMode) ctrl.toggleChecked(task.id); else toggleExpanded(task.id); }}
        className={`mx-4 mb-2.5 rounded-(--r-lg) p-3 cursor-pointer transition-colors ${
          checked ? "bg-s2 ring-1 ring-primary/60" : "bg-s2"
        }`}>
        <div className="flex items-start gap-3">
          {ctrl.selectMode && (
            <span className={`mt-1 shrink-0 ${checked ? "text-primary" : "text-dim"}`}>
              {checked ? <ICheckBox size={20} /> : <IBox size={20} />}
            </span>
          )}
          <Thumb coverUrl={task.cover} title={title} size={56} active={downloading} />
          <div className="flex-1 min-w-0">
            <div className="flex items-start gap-2">
              <div className="flex-1 min-w-0 text-[13.5px] font-semibold text-on leading-snug clamp-2">{title}</div>
              <span className={`shrink-0 px-2 py-0.5 rounded-full text-[10px] font-semibold ${meta.cls}`}>{meta.label}</span>
            </div>
            <div className="flex items-center gap-1.5 mt-1 text-[11px] text-mut tabular-nums flex-wrap">
              <span>{done}/{total} 集</span>
              <span className="text-dim">·</span>
              <span>{pct}%</span>
              {size > 0 && <><span className="text-dim">·</span><span>{formatBytes(size)}</span></>}
              {downloading && speed && <><span className="text-dim">·</span><span className="text-primary font-semibold">{speed}</span></>}
            </div>
            <div className="mt-2">
              <ProgressBar pct={pct} active={downloading} color={meta.bar} />
            </div>
            {hint && (
              <button onClick={(e) => { e.stopPropagation(); ctrl.onOpenUpdates(); }}
                className="mt-2 inline-flex items-center gap-1.5 h-6 px-2.5 rounded-(--r-ctl) bg-amber/14 text-amber text-[10px] font-semibold pressable">
                <IDownload size={10} />可更新 {hint.newEps.length} 集
              </button>
            )}
          </div>
        </div>

        {downloading && (
          <div className="mt-1.5 text-[10.5px] text-primary truncate">
            正在下载 第 {task.current_ep} 集{task.segment_total > 0 ? ` · 分片 ${task.segment}/${task.segment_total}` : ""}
          </div>
        )}
        {failed.length > 0 && !downloading && (
          <div className="mt-1.5 text-[10.5px] text-danger/90 truncate">
            第 {failed.join("、")} 集失败{task.error ? ` · ${task.error}` : ""}
          </div>
        )}

        {!ctrl.selectMode && (
          <div className="mt-2.5 pt-2.5 border-t border-on/8 flex flex-wrap items-center gap-2" onClick={(e) => e.stopPropagation()}>
            {renderPrimary(task, done, failed)}
            {done > 0 && task.status !== "done" && (
              <button disabled={!!ctrl.pending} onClick={() => ctrl.onPlayTask(task)}
                className="h-8 px-3 rounded-(--r-ctl) bg-s3 text-[11.5px] font-semibold text-on/85 inline-flex items-center gap-1.5 pressable disabled:opacity-50">
                <IPlayF size={10} />播放
              </button>
            )}
            <button onClick={() => toggleExpanded(task.id)}
              className="ml-auto h-8 px-3 rounded-(--r-ctl) bg-s3 text-[11.5px] text-on/80 inline-flex items-center gap-1 pressable">
              {open ? <IChevronUp size={12} /> : <IChevronDown size={12} />}选集 {total}
            </button>
            <button aria-label="更多操作" title="更多操作" onClick={() => setActionTaskId(task.id)}
              className="w-8 h-8 rounded-full bg-s3 text-mut flex items-center justify-center pressable">
              <IMore size={15} />
            </button>
          </div>
        )}

        {!ctrl.selectMode && open && (
          <div className="mt-3 pt-3 border-t border-on/8" onClick={(e) => e.stopPropagation()}>
            {renderEpisodes(task)}
          </div>
        )}
      </div>
    );
  };

  /* ——— 任务列表 ——— */
  const renderTaskList = () => {
    if (!ctrl.tasks.length) {
      return (
        <Empty icon={<IDownload size={24} />} title="还没有下载任务"
          sub="在播放页点「下载」选择集数即可离线缓存；进度、速度和更新都会聚合在这里"
          action="去逛逛" onAction={ctrl.onBack} />
      );
    }
    if (!ctrl.sortedTasks.length) {
      return (
        <div className="flex flex-col items-center justify-center py-14 px-6 text-center">
          <div className="w-12 h-12 rounded-full bg-s2 flex items-center justify-center text-dim mb-3">
            <IDownload size={20} />
          </div>
          <div className="text-[13px] font-semibold text-on/80">没有符合条件的任务</div>
          <button onClick={() => ctrl.setFilter("all")}
            className="mt-3 h-8 px-4 rounded-(--r-ctl) bg-s3 text-[11.5px] text-primary pressable">查看全部任务</button>
        </div>
      );
    }
    return <>{ctrl.sortedTasks.map(renderTaskCard)}</>;
  };

  /* ——— 本地文件 ——— */
  const renderDiskView = () => {
    const series = ctrl.disk?.series || [];
    const orphanSeries = series.filter((s) => !s.tracked);
    const orphanPaths = orphanSeries.map((s) => s.path);
    const orphanFiles = orphanSeries.reduce((sum, s) => sum + s.episodes.length, 0);
    const orphanBytes = orphanSeries.reduce((sum, s) => sum + s.size, 0);

    return (
      <>
        <div className="mx-4 mb-2.5 rounded-(--r-lg) bg-s2 p-3.5">
          <div className="flex items-center gap-3">
            <span className="w-9 h-9 rounded-full bg-primary/12 text-primary flex items-center justify-center shrink-0">
              <IFolder size={17} />
            </span>
            <div className="flex-1 min-w-0">
              <div className="text-[13px] font-semibold text-on">
                {series.length} 个文件夹 · {ctrl.disk?.total_episodes ?? 0} 个文件
              </div>
              <div className="text-[10.5px] text-mut mt-0.5 truncate" title={ctrl.disk?.root || ctrl.dirPath}>
                {ctrl.disk?.root || ctrl.dirPath || "默认下载目录"}
              </div>
            </div>
            <button aria-label="重新扫描下载目录" disabled={ctrl.diskLoading} onClick={ctrl.onRescan}
              className="w-9 h-9 rounded-full bg-s3 text-mut flex items-center justify-center pressable disabled:opacity-50">
              <IRefresh size={14} className={ctrl.diskLoading ? "animate-spin" : ""} />
            </button>
          </div>
          {orphanSeries.length > 0 && (
            <div className="mt-3 pt-2.5 border-t border-on/8 flex items-center gap-2">
              <span className="flex-1 min-w-0 text-[10.5px] text-amber/90 truncate">
                有 {orphanSeries.length} 个无任务记录的文件夹（{formatBytes(orphanBytes)}）
              </span>
              <button onClick={() => ctrl.onDeleteOrphans(orphanPaths, orphanFiles, orphanBytes)}
                className="shrink-0 h-7 px-2.5 rounded-(--r-ctl) bg-danger/12 text-danger text-[10.5px] font-semibold inline-flex items-center gap-1 pressable">
                <IBroom size={11} />清理
              </button>
            </div>
          )}
        </div>

        {ctrl.diskLoading && !ctrl.disk ? (
          <div className="flex justify-center py-12"><div className="w-6 h-6 spinner" /></div>
        ) : ctrl.diskError && !ctrl.disk ? (
          <Empty icon={<IWarn size={24} />} title="无法读取下载目录" sub={ctrl.diskError}
            action="重试" onAction={ctrl.onRescan} />
        ) : series.length === 0 ? (
          <Empty icon={<IFolder size={24} />} title="下载目录里还没有文件"
            sub="已下载的剧集会按剧名保存在下载目录里，可在这里查看占用空间并删除不需要的内容" />
        ) : series.map((s) => {
          const open = openFolders.has(s.path);
          return (
            <div key={s.path} className="mx-4 mb-2.5 rounded-(--r-lg) bg-s2 p-3 cursor-pointer"
              onClick={() => toggleFolder(s.path)}>
              <div className="flex items-center gap-3">
                <FolderThumb coverUrl={s.cover} tone={s.tracked ? "tracked" : "orphan"} size={42} />
                <div className="flex-1 min-w-0">
                  <div className="flex items-center gap-2">
                    <span className="flex-1 min-w-0 text-[13px] font-semibold text-on truncate">{s.title}</span>
                    {!s.tracked && (
                      <span className="shrink-0 px-2 py-0.5 rounded-full text-[9.5px] font-semibold text-amber bg-amber/12">无记录</span>
                    )}
                  </div>
                  <div className="mt-1 flex items-center gap-1.5 text-[10.5px] text-mut tabular-nums flex-wrap">
                    <span>{s.episodes.length} 集</span>
                    <span className="text-dim">·</span>
                    <span>{formatBytes(s.size)}</span>
                    <span className="text-dim">·</span>
                    <span>{fmtDate(s.modified)}</span>
                  </div>
                </div>
                <span className="shrink-0 w-8 h-8 rounded-full bg-s3 text-mut flex items-center justify-center">
                  {open ? <IChevronUp size={13} /> : <IChevronDown size={13} />}
                </span>
              </div>
              {open && (
                <div className="mt-3 pt-3 border-t border-on/8" onClick={(e) => e.stopPropagation()}>
                  <div className="flex items-center gap-2 mb-2">
                    <span className="text-[11px] font-semibold text-on/85 shrink-0">文件列表</span>
                    <span className="flex-1 min-w-0 text-[10px] text-dim tabular-nums truncate">
                      {s.episodes.length} 集 · {formatBytes(s.size)}
                    </span>
                    <button disabled={!!ctrl.pending} onClick={() => ctrl.onOpenFolderPage(s)}
                      className="shrink-0 inline-flex items-center gap-1 h-7 px-2.5 rounded-(--r-ctl) bg-s3 text-[10.5px] text-on/80 pressable disabled:opacity-50">
                      <IEye size={11} />打开页面
                    </button>
                    <button disabled={!!ctrl.pending} onClick={() => ctrl.onDeleteFolder(s)}
                      aria-label="删除整个文件夹" title="删除整个文件夹"
                      className="shrink-0 w-7 h-7 rounded-(--r-ctl) bg-danger/12 text-danger flex items-center justify-center pressable disabled:opacity-50">
                      <ITrash size={11} />
                    </button>
                  </div>
                  {!s.tracked && (
                    <div className="mb-2 flex items-start gap-1.5 text-[10.5px] text-amber/90 leading-relaxed">
                      <IWarn size={13} className="shrink-0 mt-0.5" />
                      <span>该文件夹没有对应的下载任务记录，仍可播放、打开页面；也可直接删除释放空间。</span>
                    </div>
                  )}
                  <div className="rounded-(--r-sm) bg-s3/40 divide-y divide-on/6 max-h-[280px] scroll-y scroll-chain">
                    {s.episodes.map((f) => (
                      <div key={f.path} className="flex items-center gap-2 px-2.5 py-2">
                        <span className="w-[46px] shrink-0 text-[11.5px] font-semibold text-on/90 tabular-nums">第{f.ep}集</span>
                        <div className="flex-1 min-w-0 text-[10.5px] text-mut truncate">
                          <span className="tabular-nums">{formatBytes(f.size)}</span>
                          <span className="text-dim"> · {fmtDate(f.modified)}</span>
                        </div>
                        <button disabled={!!ctrl.pending} onClick={() => ctrl.onOpenFolderPage(s, f.ep)}
                          aria-label={`播放第${f.ep}集`}
                          className="shrink-0 w-7 h-7 rounded-(--r-ctl) bg-s3 text-primary flex items-center justify-center pressable disabled:opacity-50">
                          <IPlayF size={10} />
                        </button>
                        <button disabled={!!ctrl.pending} onClick={() => ctrl.onDeleteDiskFile(s, f)}
                          aria-label={`删除第${f.ep}集本地文件`}
                          className="shrink-0 w-7 h-7 rounded-(--r-ctl) bg-s3 text-mut flex items-center justify-center pressable disabled:opacity-50">
                          <ITrash size={11} />
                        </button>
                      </div>
                    ))}
                  </div>
                </div>
              )}
            </div>
          );
        })}
      </>
    );
  };

  /* ——— 批量操作条 ——— */
  const renderBatchBar = () => (
    <div className="shrink-0 z-30 bg-s1/95 backdrop-blur border-t border-on/8"
      style={{ paddingBottom: "max(var(--sab, 0px), 8px)" }}>
      <div className="px-4 pt-2.5 pb-1.5 flex items-center gap-2">
        <button onClick={ctrl.toggleSelectAll}
          className="inline-flex items-center gap-1.5 h-8 px-3 rounded-(--r-ctl) bg-s3 text-[11.5px] font-semibold text-on/85 pressable">
          {ctrl.allChecked ? <ICheckBox size={15} className="text-primary" /> : <IBox size={15} />}
          {ctrl.allChecked ? "取消全选" : "全选"}
        </button>
        <span className="ml-auto text-[11.5px] text-mut">已选 <b className="text-on tabular-nums">{ctrl.checkedIds.size}</b> 项</span>
      </div>
      <div className="px-4 pb-1 flex items-center gap-1.5 overflow-x-auto no-bar">
        {ctrl.pickedActiveCount > 0 && (
          <BatchBtn icon={<IPauseF size={10} />} disabled={!!ctrl.pending} onClick={ctrl.onBatchPause}>暂停</BatchBtn>
        )}
        {ctrl.pickedResumableCount > 0 && (
          <BatchBtn icon={<IPlayF size={10} />} disabled={!!ctrl.pending} onClick={ctrl.onBatchResume}>继续</BatchBtn>
        )}
        {ctrl.pickedErrorCount > 0 && (
          <BatchBtn icon={<IRefresh size={11} />} disabled={!!ctrl.pending} onClick={ctrl.onBatchRetry}>重试</BatchBtn>
        )}
        <BatchBtn icon={<IBroom size={11} />} disabled={!!ctrl.pending || !ctrl.checkedIds.size} onClick={ctrl.onBatchRemove}>
          移除记录
        </BatchBtn>
      </div>
    </div>
  );

  const checking = ctrl.checkingAll;
  const subtitle = ctrl.tasks.length
    ? `${ctrl.tasks.length} 个任务 · ${ctrl.finishedCount} 个已完成${ctrl.errorCount ? ` · ${ctrl.errorCount} 个失败` : ""}`
    : "离线缓存与更新集中管理";

  return (
    <>
      {/* 顶栏：只保留返回、标题与高频入口 */}
      <div className="shrink-0 relative overflow-hidden bg-s1" style={{ paddingTop: "var(--sat, 0px)" }}>
        <div className="absolute inset-0 pointer-events-none"
          style={{ background: "radial-gradient(90% 120% at 100% 0%, var(--p-pc) 0%, transparent 60%)", opacity: 0.3 }} />
        <div className="relative px-3 pt-2 pb-3 flex items-center gap-2">
          <button onClick={ctrl.onBack} aria-label="返回"
            className="w-10 h-10 shrink-0 rounded-full flex items-center justify-center text-on hover:bg-s3 pressable">
            <IBack size={20} />
          </button>
          <div className="flex-1 min-w-0 ml-0.5">
            <div className="text-[18px] font-bold tracking-wide text-on leading-tight">下载</div>
            <div className="text-[10.5px] text-mut mt-0.5 truncate">{subtitle}</div>
          </div>
          {!ctrl.selectMode && ctrl.tasks.length > 0 && ctrl.filter !== "files" && (
            <button onClick={() => ctrl.onSetSelectMode(true)}
              className="shrink-0 h-9 px-3 rounded-(--r-ctl) bg-s3 text-[11.5px] font-semibold text-on/85 pressable">多选</button>
          )}
          {ctrl.selectMode && (
            <button onClick={() => ctrl.onSetSelectMode(false)}
              className="shrink-0 h-9 px-3 rounded-(--r-ctl) bg-primary text-on-primary text-[11.5px] font-semibold pressable">完成</button>
          )}
          <button aria-label="下载设置" onClick={() => setSettingsOpen(true)}
            className="w-9 h-9 shrink-0 rounded-full bg-s3 text-mut flex items-center justify-center pressable">
            <ISettings size={16} strokeWidth={1.7} />
          </button>
        </div>
      </div>

      <div className="flex-1 min-h-0 scroll-y px-0 pt-3 pb-8">
        {/* 聚合概览：存储占用 / 任务统计 / 更新入口集中在一张卡 */}
        <div className="mx-4 rounded-(--r-lg) bg-s2 p-3.5 elev-1">
          <div className="flex items-center gap-3">
            <div className="flex-1 min-w-0">
              <div className="flex items-baseline gap-2">
                <span className="text-[21px] font-bold text-on tabular-nums leading-none">{formatBytes(ctrl.totalBytes)}</span>
                <span className="text-[10.5px] text-mut">本地已占用</span>
              </div>
              <div className="mt-1.5 text-[10.5px] text-mut tabular-nums truncate">
                {ctrl.totalFiles} 集已缓存 · {ctrl.finishedCount} 个任务已完成
              </div>
            </div>
            {ctrl.totalSpeed > 0 && (
              <span className="shrink-0 inline-flex items-center gap-1 h-7 px-2.5 rounded-full bg-primary/14 text-primary text-[11.5px] font-semibold tabular-nums">
                <ISpeed size={12} />{formatSpeed(ctrl.totalSpeed)}
              </span>
            )}
            <button aria-label="刷新任务" disabled={ctrl.pending === "refresh"} onClick={ctrl.onRefresh}
              className="shrink-0 w-9 h-9 rounded-full bg-s3 text-mut flex items-center justify-center pressable disabled:opacity-50">
              <IRefresh size={14} className={ctrl.pending === "refresh" ? "animate-spin" : ""} />
            </button>
          </div>

          {/* 统一检查更新 + 一键更新：取代列表里逐个「检查更新」 */}
          <div className="mt-3 pt-3 border-t border-on/8 flex items-center gap-2">
            <button disabled={!!checking || !!ctrl.pending} onClick={ctrl.onCheckAll}
              className="flex-1 inline-flex items-center justify-center gap-1.5 h-9 rounded-(--r-ctl) bg-primary/14 text-primary text-[12px] font-semibold pressable disabled:opacity-50">
              <IRefresh size={13} className={checking ? "animate-spin" : ""} />
              {checking ? (checking.total > 0 ? `检查中 ${checking.done}/${checking.total}` : "正在检查…") : "检查全部更新"}
            </button>
            {ctrl.updateList.length > 0 ? (
              <button onClick={ctrl.onOpenUpdates} disabled={!!checking}
                className="shrink-0 inline-flex items-center justify-center gap-1.5 h-9 px-3.5 rounded-(--r-ctl) bg-primary text-on-primary text-[12px] font-semibold pressable disabled:opacity-50">
                <IDownload size={13} />一键更新 {ctrl.updateList.length}
              </button>
            ) : ctrl.lastCheck && !checking ? (
              <span className={`shrink-0 text-[10.5px] font-semibold ${ctrl.lastCheck.failed ? "text-amber" : "text-mint"}`}>
                {ctrl.lastCheck.failed ? `${ctrl.lastCheck.failed} 部检查失败` : "已是最新"}
              </span>
            ) : null}
          </div>

          {(ctrl.activeCount > 0 || ctrl.resumableCount > 0) && (
            <div className="mt-2 flex items-center gap-2">
              {ctrl.activeCount > 0 && (
                <button disabled={!!ctrl.pending} onClick={ctrl.onPauseAll}
                  className="flex-1 inline-flex items-center justify-center gap-1.5 h-8 rounded-(--r-ctl) bg-s3 text-[11.5px] font-semibold text-on/85 pressable disabled:opacity-50">
                  <IPauseF size={10} />暂停全部（{ctrl.activeCount}）
                </button>
              )}
              {ctrl.resumableCount > 0 && (
                <button disabled={!!ctrl.pending} onClick={ctrl.onResumeAll}
                  className="flex-1 inline-flex items-center justify-center gap-1.5 h-8 rounded-(--r-ctl) bg-s3 text-[11.5px] font-semibold text-primary pressable disabled:opacity-50">
                  <IPlayF size={10} />继续全部（{ctrl.resumableCount}）
                </button>
              )}
            </div>
          )}
        </div>

        {/* 筛选标签：任务 3 档 + 本地文件 */}
        <div className="mx-4 mt-3 flex items-center gap-1 bg-s2 rounded-(--r-ctl) p-1">
          {tabs.map((t) => (
            <button key={t.key} onClick={() => ctrl.setFilter(t.key)}
              className={`flex-1 h-8 rounded-(--r-ctl) text-[11.5px] font-semibold inline-flex items-center justify-center gap-1 pressable ${
                ctrl.filter === t.key ? "bg-primary text-on-primary" : "text-mut"
              }`}>
              {t.label}
              {t.count > 0 && (
                <span className={`text-[10px] tabular-nums ${ctrl.filter === t.key ? "opacity-80" : "text-dim"}`}>{t.count}</span>
              )}
            </button>
          ))}
        </div>

        {/* 可更新聚合提示条：列表滚动后也能快捷进入一键更新 */}
        {ctrl.filter !== "files" && ctrl.updateList.length > 0 && (
          <button onClick={ctrl.onOpenUpdates} disabled={!!checking}
            className="mx-4 mt-3 w-[calc(100%-2rem)] flex items-center gap-2.5 rounded-(--r-md) bg-amber/12 px-3.5 py-2.5 text-left pressable disabled:opacity-50">
            <span className="w-8 h-8 rounded-full bg-amber/18 text-amber flex items-center justify-center shrink-0">
              <IDownload size={14} />
            </span>
            <span className="flex-1 min-w-0">
              <span className="block text-[12px] font-semibold text-on truncate">
                发现 {ctrl.updateList.length} 部可更新 · 共 {ctrl.updateEpsTotal} 集
              </span>
              <span className="block text-[10px] text-mut mt-0.5">默认全选，可取消不想下载的剧集</span>
            </span>
            <span className="shrink-0 text-[11px] font-semibold text-amber">去更新</span>
            <IChevR size={13} className="text-amber shrink-0" />
          </button>
        )}

        <div className="mt-3">
          {ctrl.filter === "files" ? renderDiskView() : renderTaskList()}
        </div>
      </div>

      {ctrl.selectMode && ctrl.filter !== "files" && renderBatchBar()}

      {/* 任务「更多」操作弹层：把播放 / 打开页面 / 移除记录等次级操作聚合起来 */}
      <Sheet open={!!actionTask} onClose={() => setActionTaskId(null)}>
        {actionTask && (() => {
          const done = taskDoneCount(actionTask);
          const total = actionTask.episodes.length;
          const title = actionTask.title || `视频 ${actionTask.video_id}`;
          return (
            <div className="px-4 pb-4">
              <div className="flex items-center gap-3 pb-3">
                <Thumb coverUrl={actionTask.cover} title={title} size={44} />
                <div className="flex-1 min-w-0">
                  <div className="text-[13.5px] font-semibold text-on truncate">{title}</div>
                  <div className="text-[10.5px] text-mut mt-0.5 tabular-nums">{done}/{total} 集 · {formatBytes(taskBytes(actionTask))}</div>
                </div>
                <button onClick={() => setActionTaskId(null)} aria-label="关闭"
                  className="w-8 h-8 rounded-full bg-s3 flex items-center justify-center text-mut pressable">
                  <IClose size={14} />
                </button>
              </div>
              <div className="rounded-(--r-md) bg-s3/60 overflow-hidden divide-y divide-on/6">
                {done > 0 && (
                  <SheetAction icon={<IPlayF size={13} />} label="播放缓存"
                    onClick={() => { setActionTaskId(null); ctrl.onPlayTask(actionTask); }} />
                )}
                <SheetAction icon={<IEye size={14} />} label="打开剧集页面"
                  onClick={() => { setActionTaskId(null); ctrl.onOpenTaskPage(actionTask); }} />
                <SheetAction icon={<IRefresh size={14} />} label="刷新任务状态"
                  onClick={() => { setActionTaskId(null); ctrl.onRefresh(); }} />
                <SheetAction icon={<ITrash size={14} />} label="移除下载记录" hint="本地文件保留" danger
                  onClick={() => { setActionTaskId(null); ctrl.onRemoveTask(actionTask); }} />
              </div>
              <button onClick={() => setActionTaskId(null)}
                className="mt-3 w-full h-10 rounded-(--r-ctl) bg-s3 text-[12.5px] font-semibold text-on/80 pressable">取消</button>
            </div>
          );
        })()}
      </Sheet>

      {/* 下载设置弹层：同时下载任务数 + 保存位置 */}
      <Sheet open={settingsOpen} onClose={() => setSettingsOpen(false)}>
        <div className="px-4 pb-4">
          <div className="flex items-center justify-between pb-2">
            <div className="text-[15px] font-bold text-on">下载设置</div>
            <button onClick={() => setSettingsOpen(false)} aria-label="关闭"
              className="w-8 h-8 rounded-full bg-s3 flex items-center justify-center text-mut pressable">
              <IClose size={14} />
            </button>
          </div>
          <div className="text-[11.5px] text-mut mt-1">同时下载任务数</div>
          <div className="flex items-center gap-1.5 mt-2">
            {[1, 2, 3, 4, 5].map((n) => (
              <button key={n} disabled={!!ctrl.pending} onClick={() => ctrl.onSetConcurrency(n)}
                aria-pressed={n === ctrl.concurrency} aria-label={`同时下载 ${n} 个任务`}
                className={`flex-1 h-10 rounded-(--r-sm) text-[13px] font-bold tabular-nums pressable disabled:opacity-50 ${
                  n === ctrl.concurrency ? "bg-primary text-on-primary" : "bg-s4 text-on/80"
                }`}>
                {n}
              </button>
            ))}
          </div>
          <div className="text-[10.5px] text-dim mt-2 leading-relaxed">
            默认 3 · 最大 5。调大后立即补充下载位；调小不会中断正在下载的任务，只是不再接新任务。
          </div>
          <div className="mt-4 pt-3 border-t border-on/8">
            <div className="text-[10.5px] text-dim">保存位置</div>
            <div className="text-[11.5px] text-on/85 mt-1 break-all">{ctrl.dirPath || "默认下载目录"}</div>
            {ctrl.diskError && <div className="text-[10.5px] text-danger mt-2 break-all">{ctrl.diskError}</div>}
          </div>
        </div>
      </Sheet>
    </>
  );
}
