import { useEffect, useMemo, useState } from "react";
import { useStore } from "../store";
import { Empty } from "../components/ui";
import {
  pauseTask, refreshDownloadTasks, removeTask, resumeTask, taskDoneCount, taskFailedEpisodes, taskPercent,
  useDownloadTasks, type DownloadTask, type DownloadTaskStatus,
} from "../downloadStore";
import { IBack, IDownload, IPauseF, IPlayF, IRefresh, ITrash } from "../icons";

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

/* 下载管理：查看队列进度、暂停/继续、重试失败集数、移除记录。
   入口：我的 → 下载管理 */
export default function Downloads({ onBack, wide }: { onBack: () => void; wide: boolean }) {
  const { toast } = useStore();
  const tasks = useDownloadTasks();
  const [pending, setPending] = useState<string | null>(null);

  useEffect(() => {
    void refreshDownloadTasks();
  }, []);

  const ordered = useMemo(
    () => [...tasks].sort((a, b) => (STATUS_ORDER[a.status] - STATUS_ORDER[b.status]) || (b.updated_at - a.updated_at)),
    [tasks],
  );
  const active = tasks.filter((t) => t.status === "downloading" || t.status === "queued").length;
  const finished = tasks.filter((t) => t.status === "done").length;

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
          {ordered.length ? ordered.map((task) => {
            const done = taskDoneCount(task);
            const total = task.episodes.length;
            const failed = taskFailedEpisodes(task);
            const pct = taskPercent(task);
            const meta = STATUS_META[task.status] || STATUS_META.paused;
            const downloading = task.status === "downloading";
            return (
              <div key={task.id} className="rounded-(--r-md) bg-s2 p-3.5 mb-3">
                <div className="flex items-center gap-2.5">
                  <span className={`w-8 h-8 rounded-full bg-s3 flex items-center justify-center ${downloading ? "text-primary" : "text-mut"}`}>
                    {downloading ? <span className="w-4 h-4 spinner" /> : <IDownload size={15} />}
                  </span>
                  <div className="flex-1 min-w-0">
                    <div className="text-[13px] font-semibold text-on truncate">{task.title || `视频 ${task.video_id}`}</div>
                    <div className="text-[10.5px] text-mut mt-0.5 truncate">
                      {done}/{total} 集 · {pct}%{failed.length ? ` · ${failed.length} 集失败` : ""}
                    </div>
                  </div>
                  <span className={`shrink-0 px-2 py-0.5 rounded-full text-[10px] font-semibold ${meta.cls}`}>{meta.label}</span>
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
                  {failed.length > 0 && (
                    <div className="text-danger/90 mt-0.5 break-all">失败：第 {failed.join("、")} 集</div>
                  )}
                  {task.error && task.status === "error" && (
                    <div className="text-danger/90 mt-0.5 break-all">{task.error}</div>
                  )}
                  <div className="mt-0.5 break-all">保存到 {task.folder}</div>
                </div>

                <div className="flex items-center gap-2 mt-3">
                  {act(task)}
                  <button disabled={!!pending}
                    onClick={() => run(`remove:${task.id}`, () => removeTask(task.id).then(() => toast("已移除下载记录（本地文件保留）", "info")), "移除失败")}
                    className="inline-flex items-center gap-1 h-8 px-3 rounded-(--r-ctl) bg-s3 text-[11.5px] text-mut pressable disabled:opacity-50">
                    <ITrash size={12} />移除记录
                  </button>
                </div>
              </div>
            );
          }) : (
            <Empty icon={<IDownload size={24} />} title="还没有下载任务"
              sub="在播放页点「下载」，选择集数后即可离线缓存；进度和失败信息都会显示在这里" />
          )}
          {ordered.length > 0 && (
            <div className="text-center text-[10px] text-dim mt-4">
              下载目录可在 设置 → 下载 中修改；「移除记录」不会删除已下载的文件
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
