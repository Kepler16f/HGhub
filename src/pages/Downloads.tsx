import { useEffect, useMemo, useRef, useState } from "react";
import { useStore } from "../store";
import { Empty } from "../components/ui";
import { hostOf } from "../api";
import {
  pauseTask, refreshDownloadTasks, removeTask, resumeTask, retryEpisode, setConcurrency, taskDoneCount, taskFailedEpisodes,
  taskPercent, useDownloadConcurrency, useDownloadTasks,
  type DownloadEpisodeStatus, type DownloadTask, type DownloadTaskStatus,
} from "../downloadStore";
import { IBack, ICheck, IChevronDown, IChevronUp, IDownload, IPauseF, IPlayF, IRefresh, ITrash } from "../icons";

const STATUS_META: Record<DownloadTaskStatus, { label: string; cls: string }> = {
  queued: { label: "排队中", cls: "text-cyan bg-cyan/10" },
  downloading: { label: "下载中", cls: "text-primary bg-primary/12" },
  paused: { label: "已暂停", cls: "text-mut bg-s3" },
  done: { label: "已完成", cls: "text-mint bg-mint/10" },
  error: { label: "有失败", cls: "text-danger bg-danger/10" },
};

const STATUS_ORDER: Record<DownloadTaskStatus, number> = {
  downloading: 0,
  queued: 1,
  error: 2,
  paused: 3,
  done: 4,
};

const EPISODE_META: Record<DownloadEpisodeStatus, { label: string; cls: string }> = {
  pending: { label: "等待中", cls: "text-dim" },
  downloading: { label: "下载中", cls: "text-primary" },
  done: { label: "已完成", cls: "text-mint" },
  failed: { label: "失败", cls: "text-danger" },
};

/* 下载管理：查看队列进度、逐集展开、暂停/继续、单集重试、移除记录。
   入口：我的 → 下载管理 */
export default function Downloads({ onBack, wide }: { onBack: () => void; wide: boolean }) {
  const { toast, push } = useStore();
  const tasks = useDownloadTasks();
  const concurrency = useDownloadConcurrency();
  const [pending, setPending] = useState<string | null>(null);
  /* 展开的任务 id 集合：首次加载时自动展开下载中 / 有失败的任务 */
  const [expanded, setExpanded] = useState<Set<number>>(new Set());
  const seeded = useRef(false);

  useEffect(() => {
    void refreshDownloadTasks();
  }, []);

  /* 同时下载任务数：调大后后端立刻补 worker，调小只是不再接新任务 */
  const changeConcurrency = (n: number) => {
    if (n === concurrency || pending) return;
    setPending("concurrency");
    setConcurrency(n)
      .then((value) => toast(`同时下载任务数已设为 ${value}`, "ok"))
      .catch((e) => toast((e as Error).message || "设置失败", "info"))
      .finally(() => setPending(null));
  };

  useEffect(() => {
    if (seeded.current || !tasks.length) return;
    seeded.current = true;
    setExpanded(new Set(tasks.filter((t) => t.status === "downloading" || t.status === "error").map((t) => t.id)));
  }, [tasks]);

  const ordered = useMemo(
    () => [...tasks].sort((a, b) => (STATUS_ORDER[a.status] - STATUS_ORDER[b.status]) || (b.updated_at - a.updated_at)),
    [tasks],
  );
  const active = tasks.filter((t) => t.status === "downloading" || t.status === "queued").length;
  const runningCount = tasks.filter((t) => t.status === "downloading").length;
  const finished = tasks.filter((t) => t.status === "done").length;

  const toggleExpanded = (id: number) => setExpanded((prev) => {
    const next = new Set(prev);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    return next;
  });

  /** 该任务已下载完成的集数（升序） */
  const doneEpisodes = (task: DownloadTask) =>
    task.episodes.filter((e) => e.status === "done").map((e) => e.ep).sort((a, b) => a - b);

  /** 播放已下载剧集：走播放页的本地缓存播放（不再请求在线地址，不消耗流量）。
   *  ep 不传时从最早下载完成的一集开始。 */
  const playTask = (task: DownloadTask, ep?: number) => {
    const doneEps = doneEpisodes(task);
    const startEp = ep && doneEps.includes(ep) ? ep : doneEps[0];
    if (!startEp) {
      toast("该任务还没有下载完成的集数", "info");
      return;
    }
    push({
      kind: "feed",
      videoIds: [task.video_id],
      index: 0,
      title: task.title || `视频 ${task.video_id}`,
      startEp,
      // 详情接口不可用（离线）时用任务标题兜底展示
      fallbackTitle: task.title || undefined,
    });
  };

  const run = async (key: string, action: () => Promise<void>, failMsg: string) => {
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

  const act = (task: DownloadTask) => {
    if (task.status === "downloading" || task.status === "queued") {
      return (
        <button disabled={!!pending}
          onClick={() => run(`pause:${task.id}`, () => pauseTask(task.id), "暂停失败")}
          className="inline-flex items-center gap-1 h-8 px-3 rounded-(--r-ctl) bg-s3 text-[11.5px] text-on/85 pressable disabled:opacity-50">
          <IPauseF size={11} />{task.status === "queued" ? "取消排队" : "暂停"}
        </button>
      );
    }
    if (task.status === "paused" || task.status === "error") {
      const failed = taskFailedEpisodes(task).length;
      return (
        <button disabled={!!pending}
          onClick={() => run(`resume:${task.id}`, () => resumeTask(task.id), "继续下载失败")}
          className="inline-flex items-center gap-1 h-8 px-3 rounded-(--r-ctl) bg-primary text-[11.5px] font-semibold text-on-primary pressable disabled:opacity-50">
          {task.status === "error" ? <IRefresh size={12} /> : <IPlayF size={11} />}
          {task.status === "error" && failed ? `重试 ${failed} 集` : "继续下载"}
        </button>
      );
    }
    return null;
  };

  return (
    <div className="absolute inset-0 bg-bg flex flex-col">
      <div className="shrink-0 relative overflow-hidden bg-s1" style={{ paddingTop: "var(--sat, 0px)" }}>
        <div className="absolute inset-0 pointer-events-none" style={{ background: "radial-gradient(90% 120% at 100% 0%, var(--p-pc) 0%, transparent 60%)", opacity: 0.32 }} />
        <div className="relative px-3 pt-2 pb-4">
          <button onClick={onBack} aria-label="返回" className="w-10 h-10 rounded-full flex items-center justify-center text-on hover:bg-s3 pressable"><IBack size={20} /></button>
          <div className="px-2 mt-1 flex items-end justify-between">
            <div>
              <div className="flex items-center gap-2">
                <span className="w-9 h-9 rounded-(--r-sm) bg-pc text-on-pc flex items-center justify-center"><IDownload size={20} /></span>
                <span className="text-[24px] font-bold tracking-wide text-on">下载管理</span>
              </div>
              <div className="text-[11px] text-mut mt-1">
                {tasks.length ? `共 ${tasks.length} 个任务 · ${active} 个进行中 · ${finished} 个已完成` : "离线缓存的剧集会显示在这里"}
              </div>
            </div>
            <button aria-label="刷新任务" onClick={() => run("refresh", refreshDownloadTasks, "刷新失败")}
              className="w-9 h-9 rounded-full bg-s3 flex items-center justify-center text-mut pressable disabled:opacity-50" disabled={pending === "refresh"}>
              <IRefresh size={16} />
            </button>
          </div>
        </div>
      </div>

      <div className="flex-1 scroll-y px-4 pt-3 pb-10">
        <div className={wide ? "max-w-[720px] mx-auto" : ""}>
          {/* 同时下载任务数：默认 3，最大 5；多任务并行下载不同剧集 */}
          <div className="rounded-(--r-md) bg-s2 px-3.5 py-2.5 mb-3 flex items-center gap-2">
            <div className="min-w-0">
              <div className="text-[12px] text-on">同时下载任务</div>
              <div className="text-[10px] text-mut mt-0.5">默认 3 · 最大 5{runningCount > 1 ? ` · 当前 ${runningCount} 个并行` : ""}</div>
            </div>
            <div className="ml-auto flex items-center gap-1">
              {[1, 2, 3, 4, 5].map((n) => (
                <button key={n} onClick={() => changeConcurrency(n)} disabled={pending === "concurrency"}
                  aria-pressed={n === concurrency} aria-label={`同时下载 ${n} 个任务`}
                  className={`w-7 h-7 rounded-full text-[11px] font-semibold tabular-nums pressable disabled:opacity-50 ${
                    n === concurrency ? "bg-primary text-on-primary" : "bg-s3 text-on/70"
                  }`}>
                  {n}
                </button>
              ))}
            </div>
          </div>

          {ordered.length ? ordered.map((task) => {
            const done = taskDoneCount(task);
            const total = task.episodes.length;
            const failed = taskFailedEpisodes(task);
            const retries = task.episodes.reduce((sum, e) => sum + (e.attempts || 0), 0);
            const pct = taskPercent(task);
            const meta = STATUS_META[task.status] || STATUS_META.paused;
            const downloading = task.status === "downloading";
            const open = expanded.has(task.id);
            const episodes = [...task.episodes].sort((a, b) => a.ep - b.ep);
            return (
              <div key={task.id} className="rounded-(--r-md) bg-s2 p-3.5 mb-3">
                <div className="flex items-center gap-2.5">
                  <span className={`w-8 h-8 rounded-full bg-s3 flex items-center justify-center ${downloading ? "text-primary" : "text-mut"}`}>
                    {downloading ? <span className="w-4 h-4 spinner" /> : <IDownload size={15} />}
                  </span>
                  <button onClick={() => toggleExpanded(task.id)} aria-expanded={open}
                    className="flex-1 min-w-0 text-left pressable">
                    <div className="text-[13px] font-semibold text-on truncate">{task.title || `视频 ${task.video_id}`}</div>
                    <div className="text-[10.5px] text-mut mt-0.5 truncate">
                      {done}/{total} 集 · {pct}%{failed.length ? ` · ${failed.length} 集失败` : ""}
                    </div>
                  </button>
                  <span className={`shrink-0 px-2 py-0.5 rounded-full text-[10px] font-semibold ${meta.cls}`}>{meta.label}</span>
                  <button aria-label={open ? "收起集数" : "展开集数"} aria-expanded={open} onClick={() => toggleExpanded(task.id)}
                    className="shrink-0 w-7 h-7 rounded-full bg-s3 flex items-center justify-center text-mut pressable">
                    {open ? <IChevronUp size={13} /> : <IChevronDown size={13} />}
                  </button>
                </div>

                <div className="h-1.5 rounded-full bg-s3 mt-3 overflow-hidden">
                  <div className="h-full rounded-full bg-primary transition-all duration-300" style={{ width: `${pct}%` }} />
                </div>

                <div className="mt-2 text-[10.5px] text-dim leading-relaxed">
                  {downloading && (
                    <div className="text-primary">
                      正在下载 第 {task.current_ep} 集
                      {task.segment_total > 0 ? ` · 分片 ${task.segment}/${task.segment_total}` : ""}
                    </div>
                  )}
                  {downloading && task.error && (
                    <div className="text-danger/90 mt-0.5 break-all">{task.error}</div>
                  )}
                  {failed.length > 0 && (
                    <div className="text-danger/90 mt-0.5 break-all">
                      失败：第 {failed.join("、")} 集{retries > 0 ? `（累计重试 ${retries} 次）` : ""}
                    </div>
                  )}
                  {task.error && task.status === "error" && (
                    <div className="text-danger/90 mt-0.5 break-all">{task.error}</div>
                  )}
                  {task.line && (
                    <div className="mt-0.5 truncate" title={task.line}>
                      线路 {hostOf(task.line)}
                      {downloading ? " · 切线路后会自动按新线路重新取地址" : ""}
                    </div>
                  )}
                  <div className="mt-0.5 break-all">保存到 {task.folder}</div>
                </div>

                <div className="flex items-center flex-wrap gap-2 mt-3">
                  {done > 0 && (
                    <button disabled={!!pending} onClick={() => playTask(task)}
                      className="inline-flex items-center gap-1 h-8 px-3 rounded-(--r-ctl) bg-primary text-[11.5px] font-semibold text-on-primary pressable disabled:opacity-50">
                      <IPlayF size={11} />播放缓存
                    </button>
                  )}
                  {act(task)}
                  <button disabled={!!pending} onClick={() => toggleExpanded(task.id)}
                    className="inline-flex items-center gap-1 h-8 px-3 rounded-(--r-ctl) bg-s3 text-[11.5px] text-primary pressable disabled:opacity-50">
                    {open ? <IChevronUp size={12} /> : <IChevronDown size={12} />}
                    {open ? "收起集数" : `展开集数（${total}）`}
                  </button>
                  <button disabled={!!pending}
                    onClick={() => run(`remove:${task.id}`, () => removeTask(task.id).then(() => toast("已移除下载记录（本地文件保留）", "info")), "移除失败")}
                    className="inline-flex items-center gap-1 h-8 px-3 rounded-(--r-ctl) bg-s3 text-[11.5px] text-mut pressable disabled:opacity-50">
                    <ITrash size={12} />移除记录
                  </button>
                </div>

                {open && (
                  <div className="mt-3">
                    <div className="flex items-center justify-between px-1 pb-1.5 text-[10px] text-dim">
                      <span>共 {total} 集 · 按集数顺序下载</span>
                      <span>{done} 集已完成{failed.length ? ` · ${failed.length} 集失败` : ""}</span>
                    </div>
                    <div className="rounded-(--r-sm) bg-s3/40 divide-y divide-s3 max-h-[320px] scroll-y">
                      {episodes.map((e) => {
                        const em = EPISODE_META[e.status] || EPISODE_META.pending;
                        return (
                          <div key={e.ep} className="flex items-center gap-2 px-2.5 py-2">
                            <span className="w-[52px] shrink-0 text-[11.5px] font-semibold text-on/85 tabular-nums">第{e.ep}集</span>
                            <span className={`w-[42px] shrink-0 text-[10px] font-semibold ${em.cls}`}>{em.label}</span>
                            <div className="flex-1 min-w-0 text-[10px] leading-tight">
                              {e.status === "downloading" ? (
                                <span className="text-primary tabular-nums">
                                  {e.segments_total > 0 ? `分片 ${e.segments}/${e.segments_total}` : "正在获取播放列表…"}
                                </span>
                              ) : e.status === "failed" ? (
                                <span className="text-danger/85 block truncate" title={e.error}>
                                  {e.error || "下载失败"}{e.attempts > 0 ? ` · 已重试 ${e.attempts} 次` : ""}
                                </span>
                              ) : e.status === "done" ? (
                                <span className="text-mint/90">已保存到本地</span>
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
                              <div className="shrink-0 flex items-center gap-1.5">
                                <button onClick={() => playTask(task, e.ep)} aria-label={`播放第${e.ep}集`}
                                  className="inline-flex items-center gap-1 h-7 px-2.5 rounded-(--r-ctl) bg-s3 text-[10.5px] text-primary pressable">
                                  <IPlayF size={11} />播放
                                </button>
                                <ICheck size={13} className="text-mint/80" />
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>
            );
          }) : (
            <Empty icon={<IDownload size={24} />} title="还没有下载任务"
              sub="在播放页点「下载」，选择集数后即可离线缓存；进度和失败信息都会显示在这里" />
          )}
          {ordered.length > 0 && (
            <div className="text-center text-[10px] text-dim mt-4">
              点剧集卡片可展开查看每一集状态；已完成的集可直接播放缓存，失败的集可单独重试。下载目录可在 设置 → 下载 中修改。
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
