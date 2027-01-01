import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useStore } from "../store";
import { CloseBtn, Empty, Modal, Sheet } from "../components/ui";
import { api, hostOf, isAndroid, isMobile, type DiskEpisode, type DiskScan, type DiskSeries } from "../api";
import {
  clearRecords, deleteDownloadFiles, formatBytes, formatSpeed, getDownloadTasks, openDownloadDir, pauseAllTasks, pauseTask,
  refreshDownloadTasks, removeTask, resumeAllTasks, resumeTask, retryEpisode,
  scanDownloadDisk, setConcurrency, startDownload, taskBytes, taskDoneCount, taskFailedEpisodes, taskPercent,
  useDownloadConcurrency, useDownloadTasks,
  type DownloadTask, type DownloadTaskStatus,
} from "../downloadStore";
import {
  detailEpisodeNums, EPISODE_META, FolderThumb, fmtDate, formatEpRanges, folderKey, normPath, samePath,
  ProgressBar, STATUS_META, Thumb,
  type UpdateCheckProgress, type UpdateCheckSummary, type UpdateHint,
} from "../downloadShared";
import AndroidDownloads, { type AndroidDownloadsCtrl } from "./AndroidDownloads";
import {
  IBack, IBox, IBroom, ICheckBox, IChevronDown, IChevronUp, IDownload, IDrive, IExternal, IEye, IFolder,
  IFolderOpen, IPauseF, IPlayF, IRefresh, ISettings, ISort, ISpeed, ITrash, IWarn,
} from "../icons";

type Filter = "all" | "active" | "done" | "error" | "files";
type SortKey = "recent" | "name" | "size";

const STATUS_ORDER: Record<DownloadTaskStatus, number> = {
  downloading: 0,
  queued: 1,
  error: 2,
  paused: 3,
  done: 4,
};

const SORT_LABEL: Record<SortKey, string> = { recent: "最近", name: "名称", size: "大小" };
const SORT_NEXT: Record<SortKey, SortKey> = { recent: "name", name: "size", size: "recent" };

type ConfirmState = {
  title: string;
  message: string;
  confirmLabel: string;
  danger?: boolean;
  onConfirm: () => void | Promise<void>;
};

/* ——— 小组件 ——— */

function Stat({ label, value, accent }: { label: string; value: string; accent?: boolean }) {
  return (
    <div className="rounded-(--r-sm) bg-s2 px-3 py-2.5 min-w-0">
      <div className="text-[10px] text-dim">{label}</div>
      <div className={`text-[12.5px] font-semibold mt-0.5 truncate tabular-nums ${accent ? "text-primary" : "text-on/90"}`}>{value}</div>
    </div>
  );
}

/** 通用操作按钮：primary 主操作 / ghost 次要操作 / danger 危险操作 */
function ActionBtn({ children, icon, onClick, variant = "ghost", size = "sm", disabled, className = "" }: {
  children: ReactNode; icon?: ReactNode; onClick?: () => void;
  variant?: "primary" | "ghost" | "danger"; size?: "sm" | "md"; disabled?: boolean; className?: string;
}) {
  const tone = variant === "primary"
    ? "bg-primary text-on-primary font-semibold"
    : variant === "danger"
      ? "bg-danger/12 text-danger"
      : "bg-s3 text-on/85";
  const dims = size === "md" ? "h-9 px-4 text-[12px]" : "h-8 px-3 text-[11.5px]";
  return (
    <button disabled={disabled} onClick={onClick}
      className={`inline-flex items-center justify-center gap-1.5 rounded-(--r-ctl) pressable disabled:opacity-50 ${dims} ${tone} ${className}`}>
      {icon}{children}
    </button>
  );
}

/* 下载管理：存储概览 / 任务队列 / 本地文件管理 / 批量操作 / 宽屏双栏。
   入口：我的 → 下载管理、桌面侧栏 */
export default function Downloads({ onBack, wide }: { onBack: () => void; wide: boolean }) {
  const { toast, push } = useStore();
  const tasks = useDownloadTasks();
  const concurrency = useDownloadConcurrency();
  /** 桌面宽屏（>640 且非移动端）启用左侧列表 + 右侧详情双栏 */
  const desktop = wide && !isMobile;
  const canOpenFolder = !isMobile;

  const [pending, setPending] = useState<string | null>(null);
  const [filter, setFilter] = useState<Filter>("all");
  const [sort, setSort] = useState<SortKey>("recent");
  const [selectedId, setSelectedId] = useState<number | null>(null);
  /** 移动端手风琴展开的任务 id 集合：首次加载时自动展开下载中 / 有失败的任务 */
  const [expanded, setExpanded] = useState<Set<number>>(new Set());
  const seeded = useRef(false);

  /* 批量选择 */
  const [selectMode, setSelectMode] = useState(false);
  const [checkedIds, setCheckedIds] = useState<Set<number>>(new Set());

  /* 下载目录扫描（本地文件管理） */
  const [disk, setDisk] = useState<DiskScan | null>(null);
  const [diskError, setDiskError] = useState("");
  const [diskLoading, setDiskLoading] = useState(false);
  const [openFolders, setOpenFolders] = useState<Set<string>>(new Set());
  const [dlDir, setDlDir] = useState("");

  /* 检查更新：统一检查全部视频，结果按目录 key 存储；可更新列表默认全选后一键下载 */
  const [updates, setUpdates] = useState<Record<string, UpdateHint>>({});
  const [checkingAll, setCheckingAll] = useState<UpdateCheckProgress | null>(null);
  const [lastCheck, setLastCheck] = useState<UpdateCheckSummary | null>(null);
  const [updateSheetOpen, setUpdateSheetOpen] = useState(false);
  const [updatePicked, setUpdatePicked] = useState<Set<string>>(new Set());
  /** 同步防重入标记：checkAll 启动后、state 尚未刷新前的连续点击也只跑一次 */
  const checkAllRunning = useRef(false);

  /* 弹窗 */
  const [confirm, setConfirm] = useState<ConfirmState | null>(null);
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);

  const openConfirm = (c: ConfirmState) => {
    setConfirm(c);
    setConfirmOpen(true);
  };
  const closeConfirm = () => setConfirmOpen(false);

  /* 通用异步动作包装：执行期间禁用按钮，失败弹 toast */
  const run = async (key: string, action: () => Promise<unknown>, failMsg: string) => {
    if (pending) return;
    setPending(key);
    try {
      await action();
    } catch (e) {
      toast((e as Error).message || failMsg, "info");
    } finally {
      setPending(null);
    }
  };

  const loadDisk = async (silent = false): Promise<DiskScan | null> => {
    if (!silent) setDiskLoading(true);
    try {
      const res = await scanDownloadDisk();
      setDisk(res);
      setDiskError("");
      return res;
    } catch (e) {
      // 记录错误供「本地文件」页展示（静默刷新失败时由调用方忽略）
      if (!silent) setDiskError((e as Error).message || "扫描下载目录失败");
      throw e;
    } finally {
      if (!silent) setDiskLoading(false);
    }
  };

  useEffect(() => {
    void refreshDownloadTasks();
    void loadDisk(true).catch(() => {});
    api.downloadDirGet().then((r) => setDlDir(r.dir || r.default || "")).catch(() => {});
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  /* 任务状态变化后（如下载完成）延迟刷新磁盘占用，避免频繁扫描 */
  const taskSig = tasks.map((t) => `${t.id}:${t.status}:${taskDoneCount(t)}`).join("|");
  useEffect(() => {
    const timer = window.setTimeout(() => { void loadDisk(true).catch(() => {}); }, 800);
    return () => window.clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [taskSig]);

  /* 同时下载任务数：调大后后端立刻补 worker，调小只是不再接新任务 */
  const changeConcurrency = (n: number) => {
    if (n === concurrency || pending) return;
    setPending("concurrency");
    setConcurrency(n)
      .then((value) => toast(`同时下载任务数已设为 ${value}`, "ok"))
      .catch((e) => toast((e as Error).message || "设置失败", "info"))
      .finally(() => setPending(null));
  };

  /* 首次加载时自动展开下载中 / 有失败的任务（移动端手风琴） */
  useEffect(() => {
    if (seeded.current || !tasks.length) return;
    seeded.current = true;
    setExpanded(new Set(tasks.filter((t) => t.status === "downloading" || t.status === "error").map((t) => t.id)));
  }, [tasks]);

  const runningCount = tasks.filter((t) => t.status === "downloading").length;
  const activeCount = tasks.filter((t) => t.status === "downloading" || t.status === "queued").length;
  const finished = tasks.filter((t) => t.status === "done").length;
  const errorCount = tasks.filter((t) => t.status === "error").length;
  /** 未完成：下载中 / 排队 / 暂停 / 有失败都算，避免失败任务从「未完成」标签里消失 */
  const unfinished = tasks.filter(
    (t) => t.status === "downloading" || t.status === "queued" || t.status === "paused" || t.status === "error",
  ).length;
  const resumableCount = tasks.filter(
    (t) => (t.status === "paused" || t.status === "error") && t.episodes.some((e) => e.status === "pending" || e.status === "failed"),
  ).length;
  const totalSpeed = tasks.reduce((sum, t) => sum + (t.status === "downloading" ? Number(t.speed) || 0 : 0), 0);

  const filtered = useMemo(() => {
    if (filter === "active") {
      return tasks.filter((t) => t.status === "downloading" || t.status === "queued" || t.status === "paused" || t.status === "error");
    }
    if (filter === "done") return tasks.filter((t) => t.status === "done");
    if (filter === "error") return tasks.filter((t) => t.status === "error");
    return tasks;
  }, [tasks, filter]);

  const sorted = useMemo(() => {
    const arr = [...filtered];
    if (sort === "name") arr.sort((a, b) => (a.title || "").localeCompare(b.title || "", "zh-CN"));
    else if (sort === "size") arr.sort((a, b) => taskBytes(b) - taskBytes(a));
    else arr.sort((a, b) => (STATUS_ORDER[a.status] - STATUS_ORDER[b.status]) || (b.updated_at - a.updated_at));
    return arr;
  }, [filtered, sort]);

  /* 桌面端：选中任务不在当前列表时自动选第一个 */
  useEffect(() => {
    if (!desktop || filter === "files") return;
    if (!sorted.some((t) => t.id === selectedId)) setSelectedId(sorted[0]?.id ?? null);
  }, [desktop, filter, sorted, selectedId]);

  /* 切到本地文件时退出批量选择 */
  useEffect(() => {
    if (filter === "files") {
      setSelectMode(false);
      setCheckedIds(new Set());
    }
  }, [filter]);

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

  const toggleSelectMode = () => {
    setSelectMode(!selectMode);
    setCheckedIds(new Set());
  };

  const toggleChecked = (id: number) => setCheckedIds((prev) => {
    const next = new Set(prev);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    return next;
  });

  /* ——— 任务操作 ——— */

  /** 打开播放页：带上标题 / 封面 / 已下载集数兜底，详情接口不可用（离线）时也能播放与选集 */
  const openSeriesPage = (opts: {
    videoId: number;
    title: string;
    cover?: string;
    startEp?: number;
    fallbackEps?: number[];
  }) => {
    push({
      kind: "feed",
      videoIds: [opts.videoId],
      index: 0,
      title: opts.title,
      startEp: opts.startEp,
      fallbackTitle: opts.title || undefined,
      fallbackCover: opts.cover || undefined,
      fallbackEpisodes: opts.fallbackEps && opts.fallbackEps.length ? opts.fallbackEps : undefined,
    });
  };

  /** 播放已下载剧集：走播放页的本地缓存播放（不再请求在线地址，不消耗流量）。
   *  ep 不传时从最早下载完成的一集开始。 */
  const playTask = (task: DownloadTask, ep?: number) => {
    const doneEps = task.episodes.filter((e) => e.status === "done").map((e) => e.ep).sort((a, b) => a - b);
    const startEp = ep && doneEps.includes(ep) ? ep : doneEps[0];
    if (!startEp) {
      toast("该任务还没有下载完成的集数", "info");
      return;
    }
    openSeriesPage({
      videoId: task.video_id,
      title: task.title || `视频 ${task.video_id}`,
      cover: task.cover,
      startEp,
      fallbackEps: doneEps,
    });
  };

  /** 打开该剧的播放页（不限定必须从已下载集开始） */
  const openTaskPage = (task: DownloadTask) => {
    const doneEps = task.episodes.filter((e) => e.status === "done").map((e) => e.ep).sort((a, b) => a - b);
    const allEps = task.episodes.map((e) => e.ep).sort((a, b) => a - b);
    openSeriesPage({
      videoId: task.video_id,
      title: task.title || `视频 ${task.video_id}`,
      cover: task.cover,
      startEp: doneEps[0] || allEps[0] || 1,
      fallbackEps: doneEps.length ? doneEps : allEps,
    });
  };

  const doPause = (task: DownloadTask) =>
    run(`pause:${task.id}`, () => pauseTask(task.id), "暂停失败");
  const doResume = (task: DownloadTask) =>
    run(`resume:${task.id}`, () => resumeTask(task.id), "继续下载失败");

  const doPauseAll = () => run("pause-all", async () => {
    await pauseAllTasks();
    toast("已暂停全部任务", "ok");
  }, "全部暂停失败");

  const doResumeAll = () => run("resume-all", async () => {
    const n = await resumeAllTasks();
    toast(n > 0 ? `已继续 ${n} 个任务` : "没有可继续的任务", "ok");
  }, "全部继续失败");

  const openDir = (path?: string) => {
    openDownloadDir(path).catch((e) => toast((e as Error).message || "打开文件夹失败", "info"));
  };

  const refreshAll = () => run("refresh", async () => {
    await refreshDownloadTasks();
    await loadDisk(true).catch(() => {});
  }, "刷新失败");

  /** 移除记录：只从下载列表移除界面记录，本地文件与播放数据保留 */
  const askRemoveTask = (task: DownloadTask) => {
    const title = task.title || `视频 ${task.video_id}`;
    openConfirm({
      title: "移除下载记录",
      message: `仅从下载列表移除「${title}」的记录，已下载的本地文件与播放数据会保留，仍可在「本地文件」中播放、打开页面或删除。`,
      confirmLabel: "移除记录",
      onConfirm: () => run(`remove:${task.id}`, async () => {
        await removeTask(task.id);
        await loadDisk(true).catch(() => {});
        toast("已移除下载记录（本地文件保留）", "info");
      }, "移除失败"),
    });
  };

  /** 删除单集本地文件（任务记录保留，该集恢复为待下载） */
  const askDeleteEpisode = (task: DownloadTask, ep: number, path: string | undefined, bytes: number) => {
    openConfirm({
      title: `删除第 ${ep} 集本地文件？`,
      message: `将永久删除该集视频文件${bytes > 0 ? `（${formatBytes(bytes)}）` : ""}，任务记录会保留，之后可重新下载该集。`,
      confirmLabel: "删除文件",
      danger: true,
      onConfirm: () => run(`del-ep:${task.id}:${ep}`, async () => {
        if (!path) throw new Error("未找到本地文件");
        const res = await deleteDownloadFiles([path]);
        await loadDisk(true).catch(() => {});
        if (res.failed?.length) throw new Error(res.failed[0]);
        toast(`已删除第 ${ep} 集本地文件`, "ok");
      }, "删除失败"),
    });
  };

  /* ——— 本地文件（磁盘）操作 ——— */

  const askDeleteFolder = (s: DiskSeries) => {
    openConfirm({
      title: `删除「${s.title}」整个文件夹？`,
      message: `将永久删除该文件夹及其中 ${s.episodes.length} 个视频文件（${formatBytes(s.size)}）。${s.tracked ? "对应的任务记录会保留并变为已暂停。" : "该文件夹没有对应的任务记录。"}此操作无法恢复。`,
      confirmLabel: "删除整个文件夹",
      danger: true,
      onConfirm: () => run(`del-folder:${s.path}`, async () => {
        const res = await deleteDownloadFiles([s.path]);
        await loadDisk(true).catch(() => {});
        if (res.failed?.length) throw new Error(res.failed[0]);
        const k = folderKey(s.folder);
        setUpdates((prev) => { if (!prev[k]) return prev; const next = { ...prev }; delete next[k]; return next; });
        toast("已删除整个文件夹", "ok");
      }, "删除失败"),
    });
  };

  const askDeleteDiskFile = (s: DiskSeries, f: DiskEpisode) => {
    openConfirm({
      title: `删除第 ${f.ep} 集本地文件？`,
      message: `将永久删除「${s.title}」第 ${f.ep} 集（${formatBytes(f.size)}）。${s.tracked ? "对应任务记录里的这一集会恢复为待下载。" : ""}`,
      confirmLabel: "删除文件",
      danger: true,
      onConfirm: () => run(`del-file:${f.path}`, async () => {
        const res = await deleteDownloadFiles([f.path]);
        await loadDisk(true).catch(() => {});
        if (res.failed?.length) throw new Error(res.failed[0]);
        toast("已删除本地文件", "ok");
      }, "删除失败"),
    });
  };

  const askDeleteOrphans = (paths: string[], files: number, bytes: number) => {
    openConfirm({
      title: "清理无任务记录的残留文件",
      message: `将删除 ${paths.length} 个没有任务记录的文件夹，共 ${files} 个视频文件（${formatBytes(bytes)}），无法恢复。`,
      confirmLabel: "清理残留文件",
      danger: true,
      onConfirm: () => run("del-orphans", async () => {
        const res = await deleteDownloadFiles(paths);
        await loadDisk(true).catch(() => {});
        if (res.failed?.length) throw new Error(res.failed[0]);
        const removedKeys = new Set(paths.map((p) => folderKey(p)));
        (disk?.series || []).forEach((s) => { if (paths.includes(s.path)) removedKeys.add(folderKey(s.folder)); });
        setUpdates((prev) => {
          let changed = false;
          const next = { ...prev };
          removedKeys.forEach((k) => { if (next[k]) { delete next[k]; changed = true; } });
          return changed ? next : prev;
        });
        toast("已清理残留文件", "ok");
      }, "清理失败"),
    });
  };

  /* ——— 播放数据补全 / 打开页面 / 检查新剧集 ——— */

  /** 把补全到的播放元数据同步到当前磁盘扫描结果（避免等待下一次扫描） */
  const applySeriesMetaToDisk = (folder: string, meta: { videoId: number; title: string; cover: string }) => {
    setDisk((prev) => prev ? {
      ...prev,
      series: prev.series.map((x) => samePath(x.folder, folder)
        ? { ...x, video_id: meta.videoId || x.video_id, cover: meta.cover || x.cover }
        : x),
    } : prev);
  };

  /** 为没有播放数据的本地文件夹补全剧集信息：按标题搜索并写回下载库，找不到则抛出 */
  const lookupFolderMeta = async (s: DiskSeries): Promise<{ videoId: number; title: string; cover: string }> => {
    if (s.video_id > 0) return { videoId: s.video_id, title: s.title, cover: s.cover || "" };
    const res = await api.search(s.title, 1, 10);
    const items = res?.items || [];
    const exact = items.find((it) => it.title === s.title) || items.find((it) => it.title.trim() === s.title.trim());
    if (!exact) throw new Error(`未找到「${s.title}」的在线剧集信息`);
    const meta = { videoId: exact.id, title: s.title, cover: exact.cover || "" };
    // 写回下载库：之后即使任务记录被移除，也能凭播放数据播放 / 打开页面
    try { await api.downloadLibraryUpsert(exact.id, s.title, meta.cover, s.folder); } catch { /* 写库失败不阻断播放 */ }
    applySeriesMetaToDisk(s.folder, meta);
    return meta;
  };

  /** 打开本地文件夹对应的播放页 / 播放指定集：缺播放数据时先搜索补全；离线则退回纯本地播放（videoId=0） */
  const openFolderPage = (s: DiskSeries, ep?: number) => {
    void run(`open-folder:${s.path}`, async () => {
      let meta: { videoId: number; title: string; cover: string };
      try {
        meta = await lookupFolderMeta(s);
      } catch {
        meta = { videoId: s.video_id || 0, title: s.title, cover: s.cover || "" };
      }
      const eps = s.episodes.map((f) => f.ep).sort((a, b) => a - b);
      const startEp = ep && eps.includes(ep) ? ep : eps[0] || 1;
      openSeriesPage({ videoId: meta.videoId, title: meta.title, cover: meta.cover, startEp, fallbackEps: eps });
    }, "打开失败");
  };

  /* ——— 统一检查更新 / 一键更新所选 ——— */

  const updateList = useMemo(
    () => Object.values(updates).sort((a, b) => b.newEps.length - a.newEps.length || a.title.localeCompare(b.title, "zh-CN")),
    [updates],
  );
  const updateEpsTotal = useMemo(() => updateList.reduce((sum, h) => sum + h.newEps.length, 0), [updateList]);
  const pickedUpdates = updateList.filter((h) => updatePicked.has(h.key));
  const pickedUpdateEps = pickedUpdates.reduce((sum, h) => sum + h.newEps.length, 0);
  const updatesAllPicked = updateList.length > 0 && updateList.every((h) => updatePicked.has(h.key));

  /** 打开可更新列表：保留上次勾选（过滤已失效条目），不再每次打开都重置为全选；
   *  首次打开时的全选由 checkAllUpdates 结束时预置 */
  const openUpdateSheet = () => {
    if (checkingAll) { toast("正在检查更新，请稍候", "info"); return; }
    const keys = Object.keys(updates);
    if (!keys.length) return;
    setUpdatePicked((prev) => new Set(keys.filter((k) => prev.has(k))));
    setUpdateSheetOpen(true);
  };

  const toggleUpdatePicked = (key: string) => setUpdatePicked((prev) => {
    const next = new Set(prev);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    return next;
  });

  const toggleAllUpdates = () => {
    setUpdatePicked(updatesAllPicked ? new Set() : new Set(updateList.map((h) => h.key)));
  };

  /** 收集全部检查目标：任务 + 本地文件夹按目录去重合并 */
  const collectUpdateTargets = (diskSnapshot: DiskScan | null) => {
    const map = new Map<string, {
      key: string; folder: string; videoId: number; title: string; cover: string; diskSeries?: DiskSeries;
    }>();
    tasks.forEach((t) => {
      const key = folderKey(t.folder);
      if (!key || map.has(key)) return;
      map.set(key, {
        key,
        folder: t.folder,
        videoId: Number(t.video_id) || 0,
        title: t.title || `视频 ${t.video_id}`,
        cover: t.cover || "",
      });
    });
    (diskSnapshot?.series || []).forEach((s) => {
      const key = folderKey(s.folder);
      if (!key) return;
      const existing = map.get(key);
      if (existing) {
        if (!existing.videoId && s.video_id) existing.videoId = s.video_id;
        if (!existing.cover && s.cover) existing.cover = s.cover;
        existing.diskSeries = s;
      } else {
        map.set(key, {
          key,
          folder: s.folder,
          videoId: Number(s.video_id) || 0,
          title: s.title,
          cover: s.cover || "",
          diskSeries: s,
        });
      }
    });
    return [...map.values()];
  };

  /** 一键检查全部已下载 / 任务中视频的更新（并发 4 个，结果汇总到统一可更新列表） */
  const checkAllUpdates = () => {
    if (checkAllRunning.current || checkingAll || pending) return;
    checkAllRunning.current = true;
    void (async () => {
      try {
        // 先进入检查态，目录扫描期间按钮也有反馈并防止重复触发
        setCheckingAll({ done: 0, total: 0, failed: 0 });
        let diskSnapshot = disk;
        if (!diskSnapshot) {
          try { diskSnapshot = await loadDisk(true); } catch { /* 目录扫描失败时只检查任务 */ }
        }
        const targets = collectUpdateTargets(diskSnapshot);
        if (!targets.length) {
          setCheckingAll(null);
          toast("还没有可检查的已下载视频", "info");
          return;
        }
        const total = targets.length;
        const snapshotTasks = tasks;
        const snapshotDisk = diskSnapshot;
        let done = 0;
        let failed = 0;
        let failedSample = "";
        const nextUpdates: Record<string, UpdateHint> = {};
        setCheckingAll({ done: 0, total, failed: 0 });
        setUpdateSheetOpen(false);
        let cursor = 0;
        const worker = async () => {
          while (cursor < total) {
            const target = targets[cursor++];
            try {
              let videoId = target.videoId;
              let cover = target.cover;
              const title = target.title;
              if (videoId <= 0) {
                const ds = target.diskSeries || snapshotDisk?.series.find((s) => samePath(s.folder, target.folder));
                if (!ds) throw new Error("找不到对应的本地文件夹");
                const meta = await lookupFolderMeta(ds);
                videoId = meta.videoId;
                cover = meta.cover;
              }
              const detail = await api.video(videoId);
              const allEps = detailEpisodeNums(detail);
              if (!allEps.length) throw new Error("该剧暂无可下载的集数信息");
              const latestCover = detail.cover || cover;
              // 补全封面等播放数据（标题保持与本地文件名一致，避免找不到缓存文件）
              if (latestCover) {
                void api.downloadLibraryUpsert(videoId, title, latestCover, target.folder).catch(() => {});
                applySeriesMetaToDisk(target.folder, { videoId, title, cover: latestCover });
              }
              const known = new Set<number>();
              snapshotTasks.filter((t) => samePath(t.folder, target.folder)).forEach((t) => t.episodes.forEach((e) => known.add(e.ep)));
              snapshotDisk?.series.filter((s) => samePath(s.folder, target.folder)).forEach((s) => s.episodes.forEach((f) => known.add(f.ep)));
              const newEps = allEps.filter((ep) => !known.has(ep));
              if (newEps.length) {
                nextUpdates[target.key] = { key: target.key, videoId, title, cover: latestCover, newEps };
              }
            } catch (e) {
              failed += 1;
              if (!failedSample) failedSample = (e as Error).message || "检查更新失败";
            }
            done += 1;
            setCheckingAll({ done, total, failed });
          }
        };
        await Promise.all(Array.from({ length: Math.min(4, total) }, () => worker()));
        // 检查期间可能删除过文件夹 / 移除过记录：以最新快照过滤，避免复活已删除条目的更新提示
        const freshDisk = await loadDisk(true).catch(() => null);
        const aliveFolders = new Set<string>();
        getDownloadTasks().forEach((t) => { const k = folderKey(t.folder); if (k) aliveFolders.add(k); });
        (freshDisk || snapshotDisk || disk)?.series.forEach((s) => { const k = folderKey(s.folder); if (k) aliveFolders.add(k); });
        const found = Object.values(nextUpdates).filter((h) => aliveFolders.has(h.key));
        const eps = found.reduce((sum, h) => sum + h.newEps.length, 0);
        const foundMap: Record<string, UpdateHint> = {};
        found.forEach((h) => { foundMap[h.key] = h; });
        setUpdates(foundMap);
        setLastCheck({ at: Date.now(), updatable: found.length, failed });
        setCheckingAll(null);
        setUpdatePicked(new Set(found.map((h) => h.key)));
        const failedNote = failed ? `（另有 ${failed} 部检查失败）` : "";
        if (found.length) {
          setUpdateSheetOpen(true);
          toast(`发现 ${found.length} 部可更新，共 ${eps} 集${failedNote}`, "ok");
        } else if (failed) {
          toast(failed === total
            ? `检查更新失败${failedSample ? `：${failedSample}` : ""}`
            : `检查完成：没有可更新剧集，${failed} 部检查失败`, "info");
        } else {
          toast(`全部已是最新（已检查 ${total} 部）`, "ok");
        }
      } catch (e) {
        setCheckingAll(null);
        toast((e as Error).message || "检查更新失败", "info");
      } finally {
        checkAllRunning.current = false;
      }
    })();
  };

  /** 一键更新所选：按可更新列表逐部加入下载队列（默认全选，可取消不想下载的） */
  const downloadPickedUpdates = () => {
    const chosen = updateList.filter((h) => updatePicked.has(h.key));
    if (!chosen.length) { toast("请选择要更新的剧集", "info"); return; }
    void run("update-download", async () => {
      if (isAndroid) {
        try {
          const granted = await api.downloadPermissionCheck();
          if (!granted) {
            await api.downloadPermissionRequest();
            toast("请在系统设置中开启「所有文件访问」权限后重试", "info");
            return;
          }
        } catch { /* 权限检查失败时交给下载命令自行报错 */ }
      }
      let ok = 0;
      let eps = 0;
      let skipped = 0;
      let failed = 0;
      let lastErr = "";
      for (const hint of chosen) {
        try {
          const queued = await startDownload(hint.videoId, hint.title, hint.newEps, undefined, hint.cover);
          if (queued) { ok += 1; eps += hint.newEps.length; } else { skipped += 1; }
          setUpdates((prev) => { if (!prev[hint.key]) return prev; const next = { ...prev }; delete next[hint.key]; return next; });
          setUpdatePicked((prev) => {
            if (!prev.has(hint.key)) return prev;
            const next = new Set(prev);
            next.delete(hint.key);
            return next;
          });
        } catch (e) {
          failed += 1;
          lastErr = (e as Error).message || "加入下载队列失败";
        }
      }
      await loadDisk(true).catch(() => {});
      if (!failed) setUpdateSheetOpen(false);
      const parts: string[] = [];
      if (ok) parts.push(`已加入 ${ok} 部（${eps} 集）`);
      if (skipped) parts.push(`${skipped} 部已在队列中`);
      if (failed) parts.push(`${failed} 部失败`);
      toast(
        parts.length ? `更新：${parts.join("，")}${failed && lastErr ? ` · ${lastErr}` : ""}` : "没有可更新的剧集",
        failed ? "info" : "ok",
      );
    }, "一键更新失败");
  };

  /** 已发现可更新剧集的提示徽标（任务卡 / 详情 / 本地文件夹共用），点击打开统一更新列表 */
  const renderUpdateHint = (folder: string) => {
    const hint = updates[folderKey(folder)];
    if (!hint) return null;
    return (
      <button onClick={(e) => { e.stopPropagation(); openUpdateSheet(); }}
        className="mt-2 inline-flex items-center gap-1.5 h-7 px-2.5 rounded-(--r-ctl) bg-amber/14 text-amber text-[10.5px] font-semibold pressable">
        <IDownload size={11} />可更新 {hint.newEps.length} 集 · 查看
      </button>
    );
  };

  /* ——— 批量操作 ——— */

  const picked = tasks.filter((t) => checkedIds.has(t.id));
  const pickedActive = picked.filter((t) => t.status === "downloading" || t.status === "queued");
  const pickedResumable = picked.filter((t) => t.status === "paused" || t.status === "error");
  const pickedError = picked.filter((t) => t.status === "error");
  const allChecked = sorted.length > 0 && sorted.every((t) => checkedIds.has(t.id));

  const toggleSelectAll = () => {
    if (allChecked) setCheckedIds(new Set());
    else setCheckedIds(new Set(sorted.map((t) => t.id)));
  };

  const batchPause = () => {
    const ids = pickedActive.map((t) => t.id);
    if (!ids.length) { toast("所选任务中没有正在下载的任务", "info"); return; }
    void run("batch-pause", async () => {
      for (const id of ids) await pauseTask(id);
      toast(`已暂停 ${ids.length} 个任务`, "ok");
    }, "批量暂停失败");
  };

  const batchResume = () => {
    const ids = pickedResumable.map((t) => t.id);
    if (!ids.length) { toast("所选任务中没有可继续的任务", "info"); return; }
    void run("batch-resume", async () => {
      for (const id of ids) await resumeTask(id);
      toast(`已继续 ${ids.length} 个任务`, "ok");
    }, "批量继续失败");
  };

  const batchRetry = () => {
    const ids = pickedError.map((t) => t.id);
    if (!ids.length) return;
    void run("batch-retry", async () => {
      for (const id of ids) await resumeTask(id);
      toast(`已重试 ${ids.length} 个任务`, "ok");
    }, "批量重试失败");
  };

  const askBatchRemoveRecords = () => {
    const ids = picked.map((t) => t.id);
    if (!ids.length) return;
    openConfirm({
      title: "批量移除下载记录",
      message: `仅从下载列表移除所选 ${ids.length} 个任务的记录，本地已下载的文件与播放数据会保留，仍可在「本地文件」中播放、打开页面或删除。`,
      confirmLabel: "移除记录",
      onConfirm: () => run("batch-remove", async () => {
        const n = await clearRecords(ids);
        await loadDisk(true).catch(() => {});
        setCheckedIds(new Set());
        toast(`已移除 ${n} 条任务记录`, "ok");
      }, "批量移除失败"),
    });
  };

  /* ——— 渲染：概览卡 ——— */

  const totalLocalBytes = disk?.total_size ?? tasks.reduce((sum, t) => sum + taskBytes(t), 0);
  const totalLocalFiles = disk?.total_episodes ?? tasks.reduce((sum, t) => sum + taskDoneCount(t), 0);
  const dirPath = disk?.root || dlDir;

  const renderOverview = () => (
    <div className="rounded-(--r-lg) bg-s2 p-3.5 mb-3 elev-1">
      <div className="flex items-center gap-3">
        <span className="w-10 h-10 rounded-full bg-primary/12 text-primary flex items-center justify-center shrink-0">
          <IDrive size={19} />
        </span>
        <div className="flex-1 min-w-0">
          <div className="flex items-baseline gap-2">
            <span className="text-[20px] font-bold text-on tabular-nums leading-none">{formatBytes(totalLocalBytes)}</span>
            <span className="text-[10.5px] text-mut">本地已占用</span>
            {totalSpeed > 0 && (
              <span className="ml-auto text-[11.5px] font-semibold text-primary tabular-nums inline-flex items-center gap-1 shrink-0">
                <ISpeed size={12} />{formatSpeed(totalSpeed)}
              </span>
            )}
          </div>
          <div className="text-[10.5px] text-mut mt-1.5 truncate">
            {totalLocalFiles} 集本地文件 · {tasks.length} 个任务{finished ? ` · ${finished} 个已完成` : ""}
          </div>
        </div>
      </div>

      <div className="mt-3 pt-2.5 border-t border-on/8 flex items-center gap-2">
        <IFolder size={14} className="text-mut shrink-0" />
        <div className="flex-1 min-w-0 text-[10.5px] text-mut truncate" title={dirPath}>{dirPath || "默认下载目录"}</div>
        {canOpenFolder && (
          <button onClick={() => openDir()} aria-label="打开下载文件夹"
            className="shrink-0 inline-flex items-center gap-1 h-7 px-2.5 rounded-(--r-ctl) bg-s3 text-[10.5px] text-on/85 pressable">
            <IExternal size={11} />打开
          </button>
        )}
        <button onClick={() => setSettingsOpen(true)} aria-label="下载设置"
          className="shrink-0 inline-flex items-center gap-1 h-7 px-2.5 rounded-(--r-ctl) bg-s3 text-[10.5px] text-on/85 pressable">
          <ISettings size={11} />并发 {concurrency}
        </button>
      </div>

      {/* 统一检查更新：不再在每个子列表里单独点「检查更新」 */}
      <div className="mt-2.5 flex items-center gap-2 flex-wrap">
        <button disabled={!!checkingAll || !!pending} onClick={checkAllUpdates}
          className="inline-flex items-center justify-center gap-1.5 h-8 px-3 rounded-(--r-ctl) bg-primary/14 text-[11.5px] font-semibold text-primary pressable disabled:opacity-50">
          <IRefresh size={12} className={checkingAll ? "animate-spin" : ""} />
          {checkingAll ? (checkingAll.total > 0 ? `正在检查 ${checkingAll.done}/${checkingAll.total}` : "正在检查…") : "检查全部更新"}
        </button>
        {updateList.length > 0 && (
          <button onClick={openUpdateSheet} disabled={!!checkingAll}
            className="inline-flex items-center justify-center gap-1.5 h-8 px-3 rounded-(--r-ctl) bg-amber/14 text-[11.5px] font-semibold text-amber pressable disabled:opacity-50">
            <IDownload size={11} />一键更新（{updateList.length} 部 · {updateEpsTotal} 集）
          </button>
        )}
        {lastCheck && !checkingAll && updateList.length === 0 && (
          <span className={`text-[10.5px] ${lastCheck.failed ? "text-amber" : "text-mint"}`}>
            {lastCheck.failed ? `${lastCheck.failed} 部检查失败` : "检查完成 · 全部已是最新"}
          </span>
        )}
      </div>

      {(activeCount > 0 || resumableCount > 0) && (
        <div className="mt-2.5 flex items-center gap-2">
          {activeCount > 0 && (
            <button disabled={!!pending} onClick={doPauseAll}
              className={`${desktop ? "" : "flex-1"} inline-flex items-center justify-center gap-1.5 h-8 px-3 rounded-(--r-ctl) bg-s3 text-[11.5px] font-semibold text-on/85 pressable disabled:opacity-50`}>
              <IPauseF size={10} />暂停全部（{activeCount}）
            </button>
          )}
          {resumableCount > 0 && (
            <button disabled={!!pending} onClick={doResumeAll}
              className={`${desktop ? "" : "flex-1"} inline-flex items-center justify-center gap-1.5 h-8 px-3 rounded-(--r-ctl) bg-primary/14 text-[11.5px] font-semibold text-primary pressable disabled:opacity-50`}>
              <IPlayF size={10} />继续全部（{resumableCount}）
            </button>
          )}
        </div>
      )}
    </div>
  );

  /* ——— 渲染：筛选标签栏 ——— */

  const tabs: { key: Filter; label: string; count: number }[] = [
    { key: "all", label: "全部", count: tasks.length },
    { key: "active", label: "未完成", count: unfinished },
    { key: "done", label: "已完成", count: finished },
    { key: "error", label: "失败", count: errorCount },
    { key: "files", label: "本地文件", count: disk?.series.length ?? 0 },
  ];

  const renderTabs = () => (
    <div className="flex items-center gap-2 mb-3">
      <div className="flex-1 min-w-0 flex items-center gap-1.5 overflow-x-auto no-bar">
        {tabs.map((t) => (
          <button key={t.key} onClick={() => setFilter(t.key)}
            className={`shrink-0 h-8 px-3 rounded-(--r-ctl) text-[11.5px] font-semibold inline-flex items-center gap-1.5 pressable ${
              filter === t.key ? "bg-primary text-on-primary" : "bg-s2 text-mut"
            }`}>
            {t.label}
            {t.count > 0 && (
              <span className={`text-[10px] tabular-nums ${filter === t.key ? "opacity-80" : "text-dim"}`}>{t.count}</span>
            )}
          </button>
        ))}
      </div>
      {desktop && filter !== "files" && tasks.length > 0 && (
        <button onClick={() => setSort(SORT_NEXT[sort])} aria-label="切换排序方式"
          className="shrink-0 h-8 px-2.5 rounded-(--r-ctl) bg-s2 text-[11px] text-mut inline-flex items-center gap-1 pressable">
          <ISort size={12} />{SORT_LABEL[sort]}
        </button>
      )}
    </div>
  );

  /* ——— 渲染：剧集列表（任务详情 / 移动端展开共用） ——— */

  const renderEpisodes = (task: DownloadTask) => {
    const episodes = [...task.episodes].sort((a, b) => a.ep - b.ep);
    const done = taskDoneCount(task);
    const failed = taskFailedEpisodes(task).length;
    const diskFolder = disk?.series.find((s) => samePath(s.folder, task.folder));
    return (
      <div>
        <div className="flex items-center gap-1.5 mb-1.5">
          <span className="text-[11px] font-semibold text-on/85 shrink-0">剧集列表</span>
          <span className="flex-1 min-w-0 text-[10px] text-dim tabular-nums truncate">
            {episodes.length} 集 · 已完成 {done}{failed ? ` · 失败 ${failed}` : ""}
          </span>
          <button onClick={() => openTaskPage(task)}
            className="shrink-0 inline-flex items-center gap-1 h-6 px-2 rounded-(--r-ctl) bg-s3 text-[10.5px] text-on/80 pressable">
            <IEye size={11} />打开页面
          </button>
        </div>
        <div className="rounded-(--r-sm) bg-s3/40 divide-y divide-on/6 max-h-[300px] scroll-y scroll-chain">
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
                  <button disabled={!!pending}
                    onClick={() => run(`ep:${task.id}:${e.ep}`, () => retryEpisode(task.id, e.ep), "重试失败")}
                    className="shrink-0 inline-flex items-center gap-1 h-7 px-2.5 rounded-(--r-ctl) bg-s3 text-[10.5px] text-primary pressable disabled:opacity-50">
                    <IRefresh size={11} />重试
                  </button>
                )}
                {e.status === "done" && (
                  <div className="shrink-0 flex items-center gap-1">
                    <button onClick={() => playTask(task, e.ep)} aria-label={`播放第${e.ep}集`}
                      className="w-7 h-7 rounded-(--r-ctl) bg-s3 text-primary flex items-center justify-center pressable">
                      <IPlayF size={10} />
                    </button>
                    <button disabled={!!pending || !diskFile} onClick={() => askDeleteEpisode(task, e.ep, diskFile?.path, epBytes)}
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

  /* ——— 渲染：任务卡片 ——— */

  const renderTaskCard = (task: DownloadTask) => {
    const done = taskDoneCount(task);
    const total = task.episodes.length;
    const failed = taskFailedEpisodes(task);
    const pct = taskPercent(task);
    const meta = STATUS_META[task.status] || STATUS_META.paused;
    const downloading = task.status === "downloading";
    const open = desktop ? selectedId === task.id : expanded.has(task.id);
    const checked = checkedIds.has(task.id);
    const size = taskBytes(task);
    const speed = formatSpeed(task.speed);
    const title = task.title || `视频 ${task.video_id}`;

    const onCardClick = () => {
      if (selectMode) { toggleChecked(task.id); return; }
      if (desktop) { setSelectedId(task.id); return; }
      toggleExpanded(task.id);
    };

    return (
      <div key={task.id} onClick={onCardClick}
        className={`rounded-(--r-lg) p-3 mb-2.5 cursor-pointer transition-colors ${
          open && desktop ? "bg-s2 ring-1 ring-primary/45" : "bg-s2"
        } ${checked ? "ring-1 ring-primary/60" : ""}`}>
        <div className="flex items-start gap-3">
          {selectMode && (
            <span className={`mt-1 shrink-0 ${checked ? "text-primary" : "text-dim"}`}>
              {checked ? <ICheckBox size={19} /> : <IBox size={19} />}
            </span>
          )}
          <Thumb coverUrl={task.cover} title={title} size={54} active={downloading} />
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
              {downloading && speed && (
                <><span className="text-dim">·</span><span className="text-primary font-semibold">{speed}</span></>
              )}
            </div>
            <div className="mt-2">
              <ProgressBar pct={pct} active={downloading} color={meta.bar} />
            </div>
            {renderUpdateHint(task.folder)}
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
          </div>
        </div>

        {!selectMode && (
          <div className="flex items-center gap-1.5 mt-2.5" onClick={(e) => e.stopPropagation()}>
            {done > 0 && (
              <ActionBtn variant={task.status === "done" ? "primary" : "ghost"} icon={<IPlayF size={10} />}
                disabled={!!pending} onClick={() => playTask(task)}>
                {task.status === "done" ? "播放缓存" : "播放"}
              </ActionBtn>
            )}
            {(downloading || task.status === "queued") && (
              <ActionBtn icon={<IPauseF size={10} />} disabled={!!pending} onClick={() => doPause(task)}>
                {task.status === "queued" ? "取消排队" : "暂停"}
              </ActionBtn>
            )}
            {(task.status === "paused" || task.status === "error") && (
              <ActionBtn variant="primary" icon={task.status === "error" ? <IRefresh size={11} /> : <IPlayF size={10} />}
                disabled={!!pending} onClick={() => doResume(task)}>
                {task.status === "error" && failed.length ? `重试 ${failed.length} 集` : "继续下载"}
              </ActionBtn>
            )}
            {!desktop && (
              <ActionBtn icon={open ? <IChevronUp size={12} /> : <IChevronDown size={12} />} onClick={() => toggleExpanded(task.id)}>
                {open ? "收起" : `选集 ${total}`}
              </ActionBtn>
            )}
            <button aria-label="移除记录" title="仅从下载列表移除记录（本地文件保留）" disabled={!!pending} onClick={() => askRemoveTask(task)}
              className="ml-auto w-8 h-8 rounded-full bg-s3 text-mut flex items-center justify-center pressable disabled:opacity-50">
              <ITrash size={13} />
            </button>
          </div>
        )}

        {!desktop && !selectMode && open && (
          <div className="mt-3 pt-3 border-t border-on/8" onClick={(e) => e.stopPropagation()}>
            {renderEpisodes(task)}
          </div>
        )}
      </div>
    );
  };

  /* ——— 渲染：任务列表 ——— */

  const renderTaskList = () => {
    if (!tasks.length) {
      return (
        <Empty icon={<IDownload size={24} />} title="还没有下载任务"
          sub="在播放页点「下载」，选择集数后即可离线缓存；进度、速度和失败信息都会显示在这里"
          action="去逛逛" onAction={onBack} />
      );
    }
    if (!sorted.length) {
      return (
        <div className="flex flex-col items-center justify-center py-14 px-6 text-center">
          <div className="w-12 h-12 rounded-full bg-s2 flex items-center justify-center text-dim mb-3">
            <IDownload size={20} />
          </div>
          <div className="text-[13px] font-semibold text-on/80">没有符合条件的任务</div>
          <button onClick={() => setFilter("all")}
            className="mt-3 h-8 px-4 rounded-(--r-ctl) bg-s3 text-[11.5px] text-primary pressable">查看全部任务</button>
        </div>
      );
    }
    return <>{sorted.map(renderTaskCard)}</>;
  };

  /* ——— 渲染：桌面右侧任务详情 ——— */

  const renderTaskDetail = () => {
    const task = sorted.find((t) => t.id === selectedId) || sorted[0];
    if (!task) {
      return (
        <div className="h-full min-h-[320px] flex items-center justify-center p-8">
          <div className="text-center max-w-[280px]">
            <div className="w-14 h-14 rounded-(--r-md) bg-s2 flex items-center justify-center mx-auto mb-3 text-dim">
              <IDownload size={24} />
            </div>
            <div className="text-[13px] font-semibold text-on/80">没有可查看的任务</div>
            <div className="text-[11px] text-mut mt-1 leading-relaxed">
              在左侧选择任务查看详情与选集，或切换到「本地文件」管理已下载内容
            </div>
          </div>
        </div>
      );
    }
    const done = taskDoneCount(task);
    const total = task.episodes.length;
    const failed = taskFailedEpisodes(task);
    const retries = task.episodes.reduce((sum, e) => sum + (e.attempts || 0), 0);
    const pct = taskPercent(task);
    const meta = STATUS_META[task.status] || STATUS_META.paused;
    const downloading = task.status === "downloading";
    const size = taskBytes(task);
    const speed = formatSpeed(task.speed);
    const title = task.title || `视频 ${task.video_id}`;

    return (
      <div className="p-5">
        <div className="flex items-start gap-4">
          <Thumb coverUrl={task.cover} title={title} size={92} active={downloading} />
          <div className="flex-1 min-w-0">
            <div className="text-[18px] font-bold text-on leading-snug break-words">{title}</div>
            <div className="flex items-center gap-2 mt-2 flex-wrap">
              <span className={`px-2 py-0.5 rounded-full text-[10.5px] font-semibold ${meta.cls}`}>{meta.label}</span>
              <span className="text-[11.5px] text-mut tabular-nums">{done}/{total} 集 · {pct}%</span>
              {downloading && speed && (
                <span className="text-[11.5px] font-semibold text-primary tabular-nums inline-flex items-center gap-1">
                  <ISpeed size={12} />{speed}
                </span>
              )}
            </div>
            <div className="mt-3">
              <ProgressBar pct={pct} active={downloading} color={meta.bar} />
            </div>
            {downloading && (
              <div className="mt-2 text-[11px] text-primary">
                正在下载 第 {task.current_ep} 集{task.segment_total > 0 ? ` · 分片 ${task.segment}/${task.segment_total}` : ""}
              </div>
            )}
          </div>
        </div>

        {task.error && task.status !== "downloading" && (
          <div className="mt-3 rounded-(--r-sm) bg-danger/10 px-3 py-2 text-[11px] text-danger/90 break-all">{task.error}</div>
        )}
        {failed.length > 0 && (
          <div className="mt-2 rounded-(--r-sm) bg-danger/10 px-3 py-2 text-[11px] text-danger/90 break-all">
            失败：第 {failed.join("、")} 集{retries > 0 ? `（累计重试 ${retries} 次）` : ""}
          </div>
        )}

        <div className="mt-4 grid grid-cols-2 gap-2">
          <Stat label="已下载大小" value={size > 0 ? formatBytes(size) : "—"} />
          <Stat label="当前速度" value={downloading && speed ? speed : "—"} accent={downloading && !!speed} />
          <Stat label="下载线路" value={task.line ? hostOf(task.line) : "—"} />
          <Stat label="更新时间" value={fmtDate(task.updated_at)} />
        </div>

        <div className="mt-3 rounded-(--r-sm) bg-s2 px-3 py-2.5 flex items-center gap-2">
          <IFolder size={14} className="text-primary shrink-0" />
          <div className="flex-1 min-w-0">
            <div className="text-[10px] text-dim">保存位置</div>
            <div className="text-[11px] text-on/85 truncate" title={task.folder}>{task.folder}</div>
          </div>
          {canOpenFolder && (
            <ActionBtn icon={<IExternal size={11} />} onClick={() => openDir(task.folder)}>打开</ActionBtn>
          )}
        </div>

        <div className="mt-4 flex items-center gap-2 flex-wrap">
          {done > 0 && (
            <ActionBtn variant={task.status === "done" ? "primary" : "ghost"} size="md" icon={<IPlayF size={11} />}
              disabled={!!pending} onClick={() => playTask(task)}>
              播放缓存
            </ActionBtn>
          )}
          {(downloading || task.status === "queued") && (
            <ActionBtn size="md" icon={<IPauseF size={11} />} disabled={!!pending} onClick={() => doPause(task)}>
              {task.status === "queued" ? "取消排队" : "暂停"}
            </ActionBtn>
          )}
          {(task.status === "paused" || task.status === "error") && (
            <ActionBtn variant="primary" size="md" icon={task.status === "error" ? <IRefresh size={12} /> : <IPlayF size={11} />}
              disabled={!!pending} onClick={() => doResume(task)}>
              {task.status === "error" && failed.length ? `重试 ${failed.length} 集` : "继续下载"}
            </ActionBtn>
          )}
          <ActionBtn size="md" icon={<ITrash size={12} />} disabled={!!pending} onClick={() => askRemoveTask(task)}>
            移除记录
          </ActionBtn>
        </div>
        {renderUpdateHint(task.folder)}

        <div className="mt-5">{renderEpisodes(task)}</div>
      </div>
    );
  };

  /* ——— 渲染：本地文件（磁盘扫描） ——— */

  const renderDiskView = () => {
    const series = disk?.series || [];
    const orphanSeries = series.filter((s) => !s.tracked);
    const orphanPaths = orphanSeries.map((s) => s.path);
    const orphanFiles = orphanSeries.reduce((sum, s) => sum + s.episodes.length, 0);
    const orphanBytes = orphanSeries.reduce((sum, s) => sum + s.size, 0);

    return (
      <div>
        <div className="rounded-(--r-lg) bg-s2 p-3.5 mb-3 elev-1">
          <div className="flex items-center gap-3">
            <span className="w-10 h-10 rounded-full bg-primary/12 text-primary flex items-center justify-center shrink-0">
              <IFolder size={19} />
            </span>
            <div className="flex-1 min-w-0">
              <div className="text-[13px] font-semibold text-on">
                下载目录 · {formatBytes(disk?.total_size ?? 0)}
              </div>
              <div className="text-[10.5px] text-mut mt-0.5 truncate" title={disk?.root || dlDir}>
                {disk?.root || dlDir || "正在读取…"}
              </div>
            </div>
          </div>
          <div className="mt-3 pt-2.5 border-t border-on/8 flex items-center gap-2 flex-wrap">
            <span className="text-[10.5px] text-mut tabular-nums">
              {series.length} 个文件夹 · {disk?.total_episodes ?? 0} 个文件{orphanSeries.length ? ` · ${orphanSeries.length} 个无记录` : ""}
            </span>
            <div className="ml-auto flex items-center gap-1.5 flex-wrap">
              {canOpenFolder && (
                <ActionBtn icon={<IExternal size={11} />} onClick={() => openDir()}>打开目录</ActionBtn>
              )}
              <ActionBtn icon={<IRefresh size={11} className={diskLoading ? "animate-spin" : ""} />}
                disabled={diskLoading} onClick={() => void run("scan", () => loadDisk(false), "扫描下载目录失败")}>
                重新扫描
              </ActionBtn>
              {orphanSeries.length > 0 && (
                <ActionBtn variant="danger" icon={<IBroom size={11} />}
                  onClick={() => askDeleteOrphans(orphanPaths, orphanFiles, orphanBytes)}>
                  清理无记录（{orphanSeries.length}）
                </ActionBtn>
              )}
            </div>
          </div>
        </div>

        {diskLoading && !disk ? (
          <div className="flex justify-center py-12"><div className="w-6 h-6 spinner" /></div>
        ) : diskError && !disk ? (
          <Empty icon={<IWarn size={24} />} title="无法读取下载目录" sub={diskError}
            action="重试" onAction={() => void run("scan", () => loadDisk(false), "扫描下载目录失败")} />
        ) : series.length === 0 ? (
          <Empty icon={<IFolder size={24} />} title="下载目录里还没有文件"
            sub="已下载的剧集会按剧名保存在下载目录里，可在这里查看占用空间并删除不需要的内容" />
        ) : series.map((s) => {
          const open = openFolders.has(s.path);
          return (
            <div key={s.path} className="rounded-(--r-lg) bg-s2 p-3.5 mb-2.5">
              <div className="flex items-start gap-3 cursor-pointer" onClick={() => toggleFolder(s.path)}>
                <FolderThumb coverUrl={s.cover} tone={s.tracked ? "tracked" : "orphan"} size={40} />
                <div className="flex-1 min-w-0">
                  <div className="flex items-center gap-2">
                    <span className="flex-1 min-w-0 text-[13px] font-semibold text-on truncate">{s.title}</span>
                    {!s.tracked && (
                      <span className="shrink-0 px-2 py-0.5 rounded-full text-[10px] font-semibold text-amber bg-amber/12">无任务记录</span>
                    )}
                  </div>
                  <div className="mt-1 flex items-center gap-1.5 text-[11px] text-mut tabular-nums flex-wrap">
                    <span>{s.episodes.length} 集</span>
                    <span className="text-dim">·</span>
                    <span>{formatBytes(s.size)}</span>
                    <span className="text-dim">·</span>
                    <span>{fmtDate(s.modified)}</span>
                  </div>
                  {renderUpdateHint(s.folder)}
                </div>
                <div className="shrink-0 flex items-center gap-1" onClick={(e) => e.stopPropagation()}>
                  <button aria-label="打开页面" title="打开播放页" disabled={!!pending} onClick={() => openFolderPage(s)}
                    className="w-8 h-8 rounded-full bg-primary/14 text-primary flex items-center justify-center pressable disabled:opacity-50">
                    <IPlayF size={11} />
                  </button>
                  <button aria-label="删除整个文件夹" disabled={!!pending} onClick={() => askDeleteFolder(s)}
                    className="w-8 h-8 rounded-full bg-s3 text-mut flex items-center justify-center pressable disabled:opacity-50">
                    <ITrash size={13} />
                  </button>
                  <button aria-label={open ? "收起文件列表" : "展开文件列表"} onClick={() => toggleFolder(s.path)}
                    className="w-8 h-8 rounded-full bg-s3 text-mut flex items-center justify-center pressable">
                    {open ? <IChevronUp size={13} /> : <IChevronDown size={13} />}
                  </button>
                </div>
              </div>
              {open && (
                <div className="mt-3 pt-3 border-t border-on/8">
                  <div className="flex items-center gap-1.5 mb-2">
                    <span className="text-[11px] font-semibold text-on/85 shrink-0">文件列表</span>
                    <span className="flex-1 min-w-0 text-[10px] text-dim tabular-nums truncate">
                      {s.episodes.length} 集 · {formatBytes(s.size)}
                    </span>
                    <button disabled={!!pending} onClick={() => openFolderPage(s)}
                      className="shrink-0 inline-flex items-center gap-1 h-6 px-2 rounded-(--r-ctl) bg-s3 text-[10.5px] text-on/80 pressable disabled:opacity-50">
                      <IEye size={11} />打开页面
                    </button>
                  </div>
                  {!s.tracked && (
                    <div className="mb-2 flex items-start gap-1.5 text-[10.5px] text-amber/90 leading-relaxed">
                      <IWarn size={13} className="shrink-0 mt-0.5" />
                      <span>该文件夹没有对应的下载任务记录，仍可播放、打开页面；也可直接删除释放空间。</span>
                    </div>
                  )}
                  <div className="rounded-(--r-sm) bg-s3/40 divide-y divide-on/6 max-h-[300px] scroll-y scroll-chain">
                    {s.episodes.map((f) => (
                      <div key={f.path} className="flex items-center gap-2 px-2.5 py-2">
                        <span className="w-[46px] shrink-0 text-[11.5px] font-semibold text-on/90 tabular-nums">第{f.ep}集</span>
                        <div className="flex-1 min-w-0 text-[10.5px] text-mut truncate">
                          <span className="tabular-nums">{formatBytes(f.size)}</span>
                          <span className="text-dim"> · {fmtDate(f.modified)}</span>
                        </div>
                        <button disabled={!!pending} onClick={() => openFolderPage(s, f.ep)} aria-label={`播放第${f.ep}集`}
                          className="shrink-0 inline-flex items-center gap-1 h-7 px-2.5 rounded-(--r-ctl) bg-s3 text-[10.5px] text-primary pressable disabled:opacity-50">
                          <IPlayF size={10} />播放
                        </button>
                        <button disabled={!!pending} onClick={() => askDeleteDiskFile(s, f)} aria-label={`删除第${f.ep}集本地文件`}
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
      </div>
    );
  };

  /* ——— 渲染：批量操作条 ——— */

  const renderBatchBar = () => (
    <div className="shrink-0 z-30 bg-s1/95 backdrop-blur border-t border-on/8"
      style={{ paddingBottom: "max(var(--sab, 0px), 8px)" }}>
      <div className="px-3 pt-2.5 pb-1.5 flex items-center gap-2">
        <button onClick={toggleSelectAll}
          className="inline-flex items-center gap-1.5 h-8 px-2.5 rounded-(--r-ctl) bg-s3 text-[11.5px] font-semibold text-on/85 pressable">
          {allChecked ? <ICheckBox size={15} className="text-primary" /> : <IBox size={15} />}
          {allChecked ? "取消全选" : "全选"}
        </button>
        <span className="text-[11.5px] text-mut">已选 <b className="text-on tabular-nums">{checkedIds.size}</b> 项</span>
        <button onClick={() => { setSelectMode(false); setCheckedIds(new Set()); }}
          className="ml-auto text-[11.5px] text-primary pressable">完成</button>
      </div>
      <div className="px-3 pb-1 flex items-center gap-1.5 overflow-x-auto no-bar">
        {pickedActive.length > 0 && (
          <ActionBtn className="shrink-0" icon={<IPauseF size={10} />} disabled={!!pending} onClick={batchPause}>暂停</ActionBtn>
        )}
        {pickedResumable.length > 0 && (
          <ActionBtn className="shrink-0" icon={<IPlayF size={10} />} disabled={!!pending} onClick={batchResume}>继续</ActionBtn>
        )}
        {pickedError.length > 0 && (
          <ActionBtn className="shrink-0" icon={<IRefresh size={11} />} disabled={!!pending} onClick={batchRetry}>重试</ActionBtn>
        )}
        <ActionBtn className="shrink-0" icon={<IBroom size={11} />} disabled={!!pending || !checkedIds.size} onClick={askBatchRemoveRecords}>
          移除记录
        </ActionBtn>
      </div>
    </div>
  );

  const subtitle = tasks.length
    ? `${tasks.length} 个任务 · ${runningCount} 个下载中${errorCount ? ` · ${errorCount} 个有失败` : ""}`
    : "离线缓存的剧集会显示在这里";

  const header = (
    <div className="shrink-0 relative overflow-hidden bg-s1" style={{ paddingTop: "var(--sat, 0px)" }}>
      <div className="absolute inset-0 pointer-events-none"
        style={{ background: "radial-gradient(90% 120% at 100% 0%, var(--p-pc) 0%, transparent 60%)", opacity: 0.32 }} />
      <div className="relative px-3 pt-2 pb-3.5">
        <div className="flex items-center gap-2">
          <button onClick={onBack} aria-label="返回"
            className="w-10 h-10 shrink-0 rounded-full flex items-center justify-center text-on hover:bg-s3 pressable">
            <IBack size={20} />
          </button>
          <span className="w-9 h-9 shrink-0 rounded-(--r-sm) bg-pc text-on-pc flex items-center justify-center">
            <IDownload size={18} />
          </span>
          <div className="flex-1 min-w-0 ml-0.5">
            <div className="text-[19px] font-bold tracking-wide text-on leading-tight">下载管理</div>
            <div className="text-[10.5px] text-mut mt-0.5 truncate">{subtitle}</div>
          </div>
          {tasks.length > 0 && filter !== "files" && (
            <button onClick={toggleSelectMode} aria-pressed={selectMode}
              className={`shrink-0 h-9 px-3 rounded-(--r-ctl) text-[11.5px] font-semibold pressable ${
                selectMode ? "bg-primary text-on-primary" : "bg-s3 text-on/85"
              }`}>
              {selectMode ? "完成" : "批量"}
            </button>
          )}
          <button aria-label="刷新任务" disabled={pending === "refresh"} onClick={refreshAll}
            className="w-9 h-9 shrink-0 rounded-full bg-s3 flex items-center justify-center text-mut pressable disabled:opacity-50">
            <IRefresh size={16} className={pending === "refresh" ? "animate-spin" : ""} />
          </button>
        </div>
      </div>
    </div>
  );

  /* ——— 可更新剧集选择面板（桌面用居中弹窗 / 移动端用底部弹层） ——— */

  const renderUpdatePanel = () => (
    <div className="flex flex-col h-full min-h-0">
      <div className="shrink-0 px-4 pt-2 pb-3">
        <div className="flex items-center gap-2.5">
          <span className="w-9 h-9 rounded-full bg-amber/14 text-amber flex items-center justify-center shrink-0">
            <IDownload size={16} />
          </span>
          <div className="flex-1 min-w-0">
            <div className="text-[14.5px] font-bold text-on leading-tight">可更新剧集</div>
            <div className="text-[10.5px] text-mut mt-0.5 truncate">
              {updateList.length ? `发现 ${updateList.length} 部 · 共 ${updateEpsTotal} 集新剧集，默认全选` : "暂无可更新剧集"}
            </div>
          </div>
          <CloseBtn onClick={() => setUpdateSheetOpen(false)} />
        </div>
        <div className="flex items-center gap-2 mt-3">
          <button onClick={toggleAllUpdates} disabled={!updateList.length}
            className="inline-flex items-center gap-1.5 h-8 px-3 rounded-(--r-ctl) bg-s3 text-[11.5px] font-semibold text-on/85 pressable disabled:opacity-50">
            {updatesAllPicked ? <ICheckBox size={15} className="text-primary" /> : <IBox size={15} />}
            {updatesAllPicked ? "取消全选" : "全选"}
          </button>
          <span className="text-[11px] text-mut truncate">
            已选 <b className="text-on tabular-nums">{pickedUpdates.length}</b> 部 · {pickedUpdateEps} 集
          </span>
          <button disabled={!!checkingAll || !!pending} onClick={checkAllUpdates}
            className="ml-auto shrink-0 inline-flex items-center gap-1 text-[11px] text-primary pressable disabled:opacity-50">
            <IRefresh size={11} className={checkingAll ? "animate-spin" : ""} />
            {checkingAll ? (checkingAll.total > 0 ? `检查中 ${checkingAll.done}/${checkingAll.total}` : "正在检查…") : "重新检查"}
          </button>
        </div>
      </div>
      <div className="flex-1 min-h-0 scroll-y px-4 pb-2">
        {updateList.length ? updateList.map((hint) => {
          const on = updatePicked.has(hint.key);
          return (
            <button key={hint.key} onClick={() => toggleUpdatePicked(hint.key)}
              className={`w-full flex items-center gap-3 p-2.5 mb-2 rounded-(--r-md) text-left pressable transition-colors ${
                on ? "bg-s3 ring-1 ring-primary/45" : "bg-s3/50"
              }`}>
              <span className={`shrink-0 ${on ? "text-primary" : "text-dim"}`}>
                {on ? <ICheckBox size={19} /> : <IBox size={19} />}
              </span>
              <Thumb coverUrl={hint.cover} title={hint.title} size={42} />
              <span className="flex-1 min-w-0">
                <span className="block text-[12.5px] font-semibold text-on truncate">{hint.title}</span>
                <span className="block text-[10.5px] text-amber mt-1 truncate">
                  新增第 {formatEpRanges(hint.newEps)} 集 · 共 {hint.newEps.length} 集
                </span>
              </span>
            </button>
          );
        }) : (
          <div className="flex flex-col items-center justify-center py-10 text-center">
            <div className="text-[12.5px] font-semibold text-on/80">没有可下载的新剧集</div>
            <div className="text-[10.5px] text-dim mt-1">可点「重新检查」再扫描一次，或稍后再来看看</div>
          </div>
        )}
      </div>
      <div className="shrink-0 px-4 pt-2 pb-4 border-t border-on/8">
        <button disabled={!pickedUpdates.length || !!pending} onClick={downloadPickedUpdates}
          className={`w-full h-11 rounded-(--r-ctl) text-[12.5px] font-bold pressable disabled:opacity-50 ${
            pickedUpdates.length ? "bg-primary text-on-primary" : "bg-s3 text-dim"
          }`}>
          {pending === "update-download"
            ? "正在加入下载队列…"
            : pickedUpdates.length
              ? `一键更新所选（${pickedUpdates.length} 部 · ${pickedUpdateEps} 集）`
              : "请选择要更新的剧集"}
        </button>
      </div>
    </div>
  );

  const confirmModal = (
    <Modal open={confirmOpen} onClose={() => { if (!pending) closeConfirm(); }} width={360}>
      {confirm && (
        <div className="p-5">
          <div className="text-[15px] font-bold text-on leading-snug">{confirm.title}</div>
          <div className="text-[12px] text-mut mt-2 leading-relaxed whitespace-pre-line">{confirm.message}</div>
          <div className="mt-5 flex flex-col gap-2">
            <button disabled={!!pending}
              onClick={() => {
                const c = confirm;
                closeConfirm();
                void c.onConfirm();
              }}
              className={`w-full h-10 rounded-(--r-ctl) text-[12.5px] font-bold pressable disabled:opacity-50 ${
                confirm.danger ? "bg-danger text-on-danger" : "bg-primary text-on-primary"
              }`}>
              {confirm.confirmLabel}
            </button>
            <button disabled={!!pending} onClick={closeConfirm}
              className="w-full h-9 rounded-(--r-ctl) text-[12px] text-mut pressable disabled:opacity-50">取消</button>
          </div>
        </div>
      )}
    </Modal>
  );

  const settingsModal = (
    <Modal open={settingsOpen} onClose={() => setSettingsOpen(false)} width={360}>
      <div className="p-5">
        <div className="flex items-center justify-between">
          <div className="text-[15px] font-bold text-on">下载设置</div>
          <CloseBtn onClick={() => setSettingsOpen(false)} />
        </div>
        <div className="text-[11.5px] text-mut mt-3">同时下载任务数</div>
        <div className="flex items-center gap-1.5 mt-2">
          {[1, 2, 3, 4, 5].map((n) => (
            <button key={n} disabled={pending === "concurrency"} onClick={() => changeConcurrency(n)}
              aria-pressed={n === concurrency} aria-label={`同时下载 ${n} 个任务`}
              className={`flex-1 h-10 rounded-(--r-sm) text-[13px] font-bold tabular-nums pressable disabled:opacity-50 ${
                n === concurrency ? "bg-primary text-on-primary" : "bg-s4 text-on/80"
              }`}>
              {n}
            </button>
          ))}
        </div>
        <div className="text-[10.5px] text-dim mt-2 leading-relaxed">
          默认 3 · 最大 5。调大后立即补充下载位；调小不会中断正在下载的任务，只是不再接新任务。
          {runningCount > 1 ? ` 当前 ${runningCount} 个任务并行。` : ""}
        </div>
        <div className="mt-4 pt-3 border-t border-on/8">
          <div className="text-[10.5px] text-dim">保存位置</div>
          <div className="text-[11.5px] text-on/85 mt-1 break-all">{dirPath || "默认下载目录"}</div>
          {canOpenFolder && (
            <button onClick={() => openDir()}
              className="mt-2 inline-flex items-center gap-1.5 h-8 px-3 rounded-(--r-ctl) bg-s4 text-[11.5px] text-on/85 pressable">
              <IFolderOpen size={12} />打开下载文件夹
            </button>
          )}
        </div>
      </div>
    </Modal>
  );

  /** 安卓（移动端）下载页控制器：聚合数据与操作，由 AndroidDownloads 负责界面 */
  const changeSelectMode = (on: boolean) => {
    setSelectMode(on);
    setCheckedIds(new Set());
  };

  const androidCtrl: AndroidDownloadsCtrl = {
    tasks,
    sortedTasks: sorted,
    filter,
    setFilter,
    disk,
    diskLoading,
    diskError,
    pending,
    totalBytes: totalLocalBytes,
    totalFiles: totalLocalFiles,
    dirPath,
    concurrency,
    activeCount,
    resumableCount,
    finishedCount: finished,
    errorCount,
    unfinishedCount: unfinished,
    totalSpeed,
    updatesByKey: updates,
    updateList,
    updateEpsTotal,
    checkingAll,
    lastCheck,
    onCheckAll: checkAllUpdates,
    onOpenUpdates: openUpdateSheet,
    onPlayTask: playTask,
    onOpenTaskPage: openTaskPage,
    onPauseTask: doPause,
    onResumeTask: doResume,
    onRetryEpisode: (task, ep) => {
      void run(`ep:${task.id}:${ep}`, () => retryEpisode(task.id, ep), "重试失败");
    },
    onRemoveTask: askRemoveTask,
    onDeleteEpisode: askDeleteEpisode,
    onPauseAll: doPauseAll,
    onResumeAll: doResumeAll,
    onRefresh: refreshAll,
    onRescan: () => { void run("scan", () => loadDisk(false), "扫描下载目录失败"); },
    onOpenFolderPage: openFolderPage,
    onDeleteFolder: askDeleteFolder,
    onDeleteDiskFile: askDeleteDiskFile,
    onDeleteOrphans: askDeleteOrphans,
    selectMode,
    onSetSelectMode: changeSelectMode,
    checkedIds,
    toggleChecked,
    toggleSelectAll,
    allChecked,
    pickedActiveCount: pickedActive.length,
    pickedResumableCount: pickedResumable.length,
    pickedErrorCount: pickedError.length,
    onBatchPause: batchPause,
    onBatchResume: batchResume,
    onBatchRetry: batchRetry,
    onBatchRemove: askBatchRemoveRecords,
    onSetConcurrency: changeConcurrency,
    onBack,
  };

  const closeUpdateSheet = () => { if (pending !== "update-download") setUpdateSheetOpen(false); };

  return (
    <div className="absolute inset-0 bg-bg flex flex-col">
      {isMobile ? (
        <AndroidDownloads ctrl={androidCtrl} />
      ) : (
        <>
          {header}

          {desktop ? (
            <div className="flex-1 min-h-0 flex flex-col w-full max-w-[1280px] mx-auto px-4 pt-3 pb-4">
              {renderOverview()}
              {renderTabs()}
              {filter === "files" ? (
                <div className="flex-1 min-h-0 scroll-y pr-1 -mr-1 pb-2 max-w-[860px] w-full">{renderDiskView()}</div>
              ) : (
                <div className="flex-1 min-h-0 flex gap-4">
                  <div className="w-[400px] xl:w-[440px] shrink-0 min-h-0 scroll-y pr-1 -mr-1 pb-2">
                    {renderTaskList()}
                  </div>
                  <div className="flex-1 min-w-0 min-h-0 scroll-y rounded-(--r-lg) bg-s1 elev-1">
                    {renderTaskDetail()}
                  </div>
                </div>
              )}
            </div>
          ) : (
            <div className="flex-1 min-h-0 scroll-y px-4 pt-3 pb-10">
              {renderOverview()}
              {renderTabs()}
              {filter === "files" ? renderDiskView() : renderTaskList()}
            </div>
          )}

          {selectMode && renderBatchBar()}
        </>
      )}

      {/* 确认弹窗：移除记录 / 删除本地文件等危险操作统一二次确认 */}
      {confirmModal}

      {/* 桌面下载设置弹窗（安卓端在 AndroidDownloads 内用底部弹层实现） */}
      {!isMobile && settingsModal}

      {/* 可更新剧集选择：桌面居中弹窗 / 移动端底部弹层，默认全选可取消 */}
      {isMobile ? (
        <Sheet open={updateSheetOpen} onClose={closeUpdateSheet}>
          <div style={{ height: "min(72vh, 520px)" }}>{renderUpdatePanel()}</div>
        </Sheet>
      ) : (
        <Modal open={updateSheetOpen} onClose={closeUpdateSheet} width={430}>
          <div style={{ height: "min(520px, calc(100vh - 96px))" }}>{renderUpdatePanel()}</div>
        </Modal>
      )}
    </div>
  );
}
