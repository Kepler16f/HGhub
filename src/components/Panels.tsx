import { useEffect, useMemo, useRef, useState } from "react";
import { api, fmt, cover as imageCover } from "../api";
import { handleArticleClick, sanitizeHtml } from "../html";
import type { Comment, CommentPage, Episode } from "../types";
import { useStore } from "../store";
import { Avatar, Empty } from "./ui";
import { startDownload, useDownloadTasks } from "../downloadStore";
import { IClose, IHeart, IDownload, ISendF } from "../icons";

/* ================= 选集 ================= */
export function EpisodesPanel({ videoId, episodes, current, onPick, onClose, bare = false, title = "", onDownload }: {
  videoId: number; episodes: Episode[]; current: number; onPick: (ep: number) => void; onClose: () => void;
  /** 嵌在双栏抽屉里时，隐藏自带的标题栏与底注 */
  bare?: boolean;
  title?: string;
  /** 由父组件打开下载选集面板；未传时回退为直接下载整部剧 */
  onDownload?: () => void;
}) {
  const [asc, setAsc] = useState(true);
  const tasks = useDownloadTasks();
  /* 本剧已在下载队列（下载中/排队中）时隐藏入口，避免重复触发 */
  const busy = tasks.some((t) => (t.video_id === videoId || (!!title && t.title === title))
    && (t.status === "downloading" || t.status === "queued"));
  const { toast, epProgressOf } = useStore();
  const list = asc ? episodes : [...episodes].reverse();
  /** 该集已观看百分比（0~100）：按真实播放秒数 / 该集总时长计算；
   *  没有时长记录（没播过或从未拿到时长）时返回 0，不显示进度条 */
  const watchedPct = (ep: number) => {
    const p = epProgressOf(videoId, ep);
    if (!p || p.t <= 0 || p.dur <= 0) return 0;
    return Math.min(100, Math.max(0, (p.t / p.dur) * 100));
  };
  /* 下载入口：优先交给父组件（可选择集数），否则保持旧行为整部下载 */
  const download = () => {
    if (onDownload) { onDownload(); return; }
    startDownload(videoId, title)
      .then((queued) => toast(queued ? `已加入下载队列「${title}」` : "所选集数均已下载", queued ? "ok" : "info"))
      .catch((e) => toast((e as Error).message || "下载失败", "info"));
  };
  return (
    <div className="flex flex-col h-full">
      {bare ? (
        <div className="shrink-0 flex items-center gap-2 px-4 pb-2">
          <span className="text-[10.5px] text-mut">共 {episodes.length} 集</span>
          <button onClick={() => setAsc((v) => !v)} className="ml-auto text-[11px] text-primary pressable">{asc ? "倒序" : "正序"}</button>
          {!busy && title && (
            <button onClick={download} className="flex items-center gap-1 text-[11px] text-primary pressable">
              <IDownload size={13} /> 下载本剧
            </button>
          )}
        </div>
      ) : (
        <div className="shrink-0 flex items-center gap-2 px-4 h-12">
          <span className="text-[13.5px] font-bold text-on">选集</span>
          <span className="text-[10.5px] text-mut">共 {episodes.length} 集</span>
          <button onClick={() => setAsc((v) => !v)} className="ml-auto text-[11px] text-primary pressable">{asc ? "倒序" : "正序"}</button>
          {!busy && title && (
            <button onClick={download} className="flex items-center gap-1 text-[11px] text-primary pressable">
              <IDownload size={13} /> 下载本剧
            </button>
          )}
          <button onClick={onClose} aria-label="关闭" className="w-7 h-7 rounded-full bg-s3 flex items-center justify-center text-mut pressable">
            <IClose size={13} />
          </button>
        </div>
      )}
      <div className="flex-1 scroll-y px-4 pb-4">
        <div className="grid grid-cols-4 gap-2">
          {list.map((e) => {
            const pct = watchedPct(e.ep_num);
            const on = e.ep_num === current;
            return (
              <button key={e.ep_num} onClick={() => onPick(e.ep_num)}
                aria-label={pct > 1 ? `第${e.ep_num}集，已看${Math.round(pct)}%` : `第${e.ep_num}集`}
                title={pct > 1 ? `已看 ${Math.round(pct)}%` : undefined}
                className={`relative overflow-hidden h-10 rounded-(--r-sm) text-[12px] font-semibold pressable ${on ? "bg-primary text-on-primary" : "bg-s3 text-on/80"}`}>
                <span className="relative z-10">{e.ep_num}</span>
                {/* 单集真实播放进度：底部细进度条，颜色跟随按钮文字色，深浅色主题都清晰 */}
                {pct > 1 && (
                  <span className="absolute inset-x-1 bottom-[3px] h-[2.5px] rounded-full overflow-hidden" style={{ background: "rgba(0,0,0,.22)" }}>
                    <span className="block h-full rounded-full bg-current" style={{ width: `${pct}%` }} />
                  </span>
                )}
              </button>
            );
          })}
        </div>
        {!episodes.length && <div className="text-center text-[11.5px] text-dim py-8">暂无剧集</div>}
      </div>
      {!bare && <div className="shrink-0 px-4 py-2.5 text-[10.5px] text-dim bg-s2/60">剧集 ID {videoId} · 点选即切换播放</div>}
    </div>
  );
}

/* ================= 下载剧集选择 ================= */
export function DownloadPanel({ title, episodes, done, onClose, onConfirm }: {
  title: string;
  /** 全部集数 */
  episodes: number[];
  /** 已下载完成的集数（置灰、不可选） */
  done: number[];
  onClose: () => void;
  onConfirm: (eps: number[]) => void;
}) {
  const doneSet = useMemo(() => new Set(done), [done]);
  /* 可下载集数：排除已下载的，避免重复下载 */
  const available = useMemo(() => episodes.filter((e) => !doneSet.has(e)), [episodes, doneSet]);
  const [selected, setSelected] = useState<Set<number>>(() => new Set(available));
  /* 面板打开或数据刷新时默认全选全部可下载集数 */
  useEffect(() => { setSelected(new Set(available)); }, [available]);
  const allSelected = available.length > 0 && available.every((e) => selected.has(e));

  const toggle = (ep: number) => setSelected((prev) => {
    const next = new Set(prev);
    if (next.has(ep)) next.delete(ep); else next.add(ep);
    return next;
  });

  return (
    <div className="flex flex-col h-full">
      <div className="shrink-0 flex items-center gap-2 px-4 h-12">
        <span className="text-[13.5px] font-bold text-on">下载剧集</span>
        <span className="text-[10.5px] text-mut truncate">{title}</span>
        <button onClick={onClose} aria-label="关闭" className="ml-auto w-7 h-7 rounded-full bg-s3 flex items-center justify-center text-mut pressable">
          <IClose size={13} />
        </button>
      </div>

      <div className="shrink-0 flex items-center gap-2 px-4 pb-2">
        <span className="text-[10.5px] text-mut">
          已选 {selected.size} 集{done.length > 0 ? ` · 已下载 ${done.length} 集` : ""}
        </span>
        <button onClick={() => setSelected(allSelected ? new Set() : new Set(available))}
          disabled={!available.length}
          className="ml-auto text-[11px] text-primary pressable disabled:text-dim">
          {allSelected ? "取消全选" : "全选"}
        </button>
      </div>

      <div className="flex-1 scroll-y px-4 pb-3">
        <div className="grid grid-cols-4 gap-2">
          {episodes.map((e) => {
            const downloaded = doneSet.has(e);
            const on = selected.has(e);
            return (
              <div key={e} className="flex flex-col items-center gap-0.5">
                <button disabled={downloaded} onClick={() => toggle(e)}
                  className={`w-full h-9 rounded-(--r-sm) text-[12px] font-semibold pressable ${downloaded ? "bg-s3/40 text-dim" : on ? "bg-primary text-on-primary" : "bg-s3 text-on/80"}`}>
                  {e}
                </button>
                {downloaded && <span className="text-[8.5px] leading-none text-dim">已下载</span>}
              </div>
            );
          })}
        </div>
        {!episodes.length && <div className="text-center text-[11.5px] text-dim py-8">暂无剧集</div>}
        {!!episodes.length && !available.length && (
          <div className="text-center text-[11px] text-dim pt-4">全部集数已下载</div>
        )}
      </div>

      <div className="shrink-0 px-4 pt-2 pb-4">
        <button disabled={!selected.size} onClick={() => onConfirm([...selected].sort((a, b) => a - b))}
          className={`w-full h-10 rounded-(--r-ctl) text-[12.5px] font-semibold pressable ${selected.size ? "bg-primary text-on-primary" : "bg-s3 text-dim"}`}>
          {selected.size ? `开始下载（${selected.size} 集）` : "请选择集数"}
        </button>
      </div>
    </div>
  );
}

/* ================= 评论 ================= */
export function CommentsPanel({ videoId, ep, total, kind = "video", onClose }: {
  videoId: number; ep: number; total: number; kind?: "video" | "post"; onClose: () => void;
}) {
  const { user, setLoginOpen, toast } = useStore();
  const [items, setItems] = useState<Comment[]>([]);
  const [page, setPage] = useState(0);
  const [pages, setPages] = useState(1);
  const [loading, setLoading] = useState(false);
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);

  const load = async (p: number) => {
    setLoading(true);
    try {
      const res: CommentPage | null = kind === "post"
        ? await api.postComments(videoId, p, 20)
        : await api.comments(videoId, ep, p, 20);
      setItems((prev) => {
        const base = p === 1 ? [] : prev;
        const seen = new Set(base.map((x) => x.id));
        return [...base, ...(res?.items || []).filter((x) => !seen.has(x.id))];
      });
      setPage(p);
      setPages(res?.pagination?.pages || 1);
    } catch {
      if (p === 1) setItems([]);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => { load(1); /* eslint-disable-next-line */ }, [videoId, ep, kind]);

  const send = async () => {
    const t = text.trim();
    if (!t) return;
    if (!user) { setLoginOpen(true); return; }
    setSending(true);
    try {
      await api.commentSend(videoId, ep, t);
      setText("");
      toast("评论已提交，审核通过后展示", "ok");
      load(1);
    } catch (e) {
      toast((e as Error).message || "评论失败", "info");
    } finally {
      setSending(false);
    }
  };

  return (
    <div className="flex flex-col h-full">
      <div className="shrink-0 flex items-center gap-2 px-4 h-12">
        <span className="text-[13.5px] font-bold text-on">评论</span>
        <span className="text-[10.5px] text-mut">{fmt(total)} · 第 {ep} 集</span>
        <button onClick={onClose} aria-label="关闭" className="ml-auto w-7 h-7 rounded-full bg-s3 flex items-center justify-center text-mut pressable">
          <IClose size={13} />
        </button>
      </div>

      <div className="flex-1 scroll-y px-4">
        {items.length ? items.map((c) => (
          <div key={c.id} className="flex gap-2.5 py-3 border-b border-s3 last:border-0">
            <Avatar size={32} name={c.nickname} hue={(c.user_id * 37) % 360} />
            <div className="flex-1 min-w-0">
              <div className="flex items-center gap-1.5">
                <span className="text-[11.5px] font-semibold text-on/90">{c.nickname}</span>
                <span className="text-[10px] text-dim">{c.time}</span>
              </div>
              <p className="text-[12.5px] text-on/80 mt-1 leading-relaxed whitespace-pre-wrap">{c.text}</p>
              <div className="flex items-center gap-3 mt-1.5 text-[10.5px] text-dim">
                <span className="flex items-center gap-1"><IHeart size={11} />{c.like_count || 0}</span>
                {c.reply_count > 0 && <span>{c.reply_count} 条回复</span>}
              </div>
            </div>
          </div>
        )) : loading ? (
          <div className="flex justify-center py-10"><div className="w-7 h-7 spinner" /></div>
        ) : (
          <Empty icon={<IHeart size={22} />} title="还没有评论" sub="来抢第一个沙发" />
        )}
        {items.length > 0 && (
          <div className="flex justify-center py-4">
            {loading ? <div className="w-5 h-5 spinner" />
              : page < pages ? (
                <button onClick={() => load(page + 1)} className="px-4 h-8 rounded-(--r-ctl) bg-s3 text-[11.5px] text-on/80 pressable">查看更多</button>
              ) : <span className="text-[10.5px] text-dim">— 到底啦 —</span>}
          </div>
        )}
      </div>

      <form className="shrink-0 flex items-center gap-2 px-3 py-2.5 bg-s2/70" onSubmit={(e) => { e.preventDefault(); send(); }}>
        <Avatar size={30} name={user?.nickname || "我"} hue={322} />
        <input ref={inputRef} value={text} onChange={(e) => setText(e.target.value)}
          onFocus={() => { if (!user) setLoginOpen(true); }}
          placeholder={user ? "说点什么…" : "登录后参与评论"}
          className="flex-1 min-w-0 h-9 rounded-(--r-ctl) bg-s4 px-3.5 text-[12.5px] text-on placeholder-dim outline-none focus:bg-s3" />
        <button type="submit" disabled={!text.trim() || sending}
          className={`w-9 h-9 rounded-full flex items-center justify-center pressable ${text.trim() ? "brand-grad glow-neon" : "bg-s3 text-dim"}`}>
          {sending ? <span className="w-4 h-4 spinner" /> : <ISendF size={16} />}
        </button>
      </form>
    </div>
  );
}
/* ================= 图文正文（吃瓜） ================= */
export function ArticlePanel({ title, html, cover, hot, onClose }: {
  title: string; html: string; cover?: string; hot?: number; onClose: () => void;
}) {
  const { toast, strictSecurity } = useStore();
  const safeHtml = useMemo(() => sanitizeHtml(html), [html, strictSecurity]);
  const openSafeLink = (url: string) => {
    api.openUrl(url).catch(() => {
      navigator.clipboard?.writeText(url).then(() => toast("链接已复制", "ok")).catch(() => {});
    });
  };
  return (
    <div className="flex flex-col h-full">
      <div className="shrink-0 flex items-center gap-2 px-4 h-12">
        <span className="text-[13.5px] font-bold text-on">图文详情</span>
        {hot ? <span className="text-[10.5px] text-mut">{fmt(hot)} 热度</span> : null}
        <button onClick={onClose} aria-label="关闭" className="ml-auto w-7 h-7 rounded-full bg-s3 flex items-center justify-center text-mut pressable">
          <IClose size={13} />
        </button>
      </div>
      <div className="flex-1 scroll-y px-4 pb-6">
        {cover && <img src={imageCover(cover)} alt="" className="w-full rounded-(--r-md) mb-3 object-cover" />}
        <h2 className="text-[16px] font-bold text-on leading-snug">{title}</h2>
        <div className="article-body mt-3" onClick={(e) => handleArticleClick(e, openSafeLink)} dangerouslySetInnerHTML={{ __html: safeHtml }} />
        {!safeHtml && <p className="text-[12px] text-dim mt-4">这篇内容没有正文，可能只有图片或视频。</p>}
      </div>
    </div>
  );
}
