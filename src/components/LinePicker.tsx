import { useEffect, useState } from "react";
import { api, hostOf, isMobile, type LineItem, type LineProbe, type LineState } from "../api";
import { probeAll, probeOne, refreshMirrors, refreshMirrorsAndProbe, useLineStore } from "../lineStore";
import { useStore } from "../store";
import { Modal, Sheet } from "./ui";
import { ICheck, IClose, IRefresh, ISettings } from "../icons";

/* 单条线路：左侧点一下即切换，右侧单独检测。
 * 测速结果逐条回来（后端每测完一条推一次事件），所以这里的「…」是真实的行级进度。 */
function Row({ item, current, probe, busy, disabled, onPick, onProbe }: {
  item: LineItem; current: boolean; probe?: LineProbe; busy: boolean; disabled: boolean;
  onPick: (url: string) => void; onProbe: (url: string) => void;
}) {
  return (
    <div className={`flex items-center gap-2 px-3.5 py-2.5 ${current ? "bg-s3/70" : ""}`}>
      <button onClick={() => onPick(item.url)} disabled={disabled} className="flex-1 min-w-0 text-left pressable disabled:opacity-60">
        <div className="flex items-center gap-1.5 text-[12.5px] text-on">
          <span className="truncate">{item.name || item.host || hostOf(item.url)}</span>
          {current && <ICheck size={13} className="text-mint shrink-0" />}
        </div>
        <div className="text-[10.5px] text-mut truncate mt-0.5">{item.url}</div>
      </button>
      <span
        title={probe ? (probe.error || (probe.status ? `HTTP ${probe.status}` : "")) : ""}
        className={`text-[10.5px] tabular-nums shrink-0 ${busy ? "text-dim" : probe ? (probe.ok ? "text-mint" : "text-danger") : "text-dim"}`}>
        {busy ? "…" : probe ? (probe.ok
          ? `${probe.ms}ms${probe.kbps ? ` · ${probe.kbps}KB/s` : ""}`
          : probe.status ? `HTTP ${probe.status}` : "失败")
          : "—"}
      </span>
      <button onClick={() => onProbe(item.url)} disabled={busy || disabled}
        className="shrink-0 h-7 px-2.5 rounded-(--r-sm) bg-s4 text-[11px] text-on/80 pressable disabled:opacity-50">检测</button>
    </div>
  );
}

/* 线路选择：桌面居中弹窗，移动端底部抽屉。
 * 镜像列表与测速结果来自 lineStore（启动时后台预热），打开即用，不必现场等。 */
export default function LinePicker({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { toast, setUser, bumpLineVersion } = useStore();
  const [state, setState] = useState<LineState | null>(null);
  const [switching, setSwitching] = useState("");
  /* 镜像线路 + 测速结果：store 里已按延迟实时排序 */
  const { items: mirrors, probes, testing, loaded, loadingMirrors, mirrorErr } = useLineStore();

  const readState = () => {
    api.lineState().then(setState).catch((e) => toast((e as Error).message || "读取线路失败", "info"));
  };

  /* 预热失败 / 旧宿主：第一次打开时补拉一次（loaded 保证失败后不会反复重试） */
  useEffect(() => {
    if (!open) return;
    readState();
    if (!loaded && !loadingMirrors) void refreshMirrors();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  const pick = async (url: string) => {
    if (switching || state?.base === url) return;
    setSwitching(url);
    try {
      const next = await api.lineSet(url);
      if (next !== state?.base) {
        setUser(null);
        bumpLineVersion();
      }
      setState((s) => (s ? { ...s, base: next } : s));
      toast(`线路已切换到 ${hostOf(next)}，跨站点需重新登录`, "ok");
    } catch (e) {
      toast((e as Error).message || "切换失败", "info");
    } finally {
      setSwitching("");
    }
  };

  const fixed = state?.fixed || [];
  const fixedBusy = fixed.some((it) => testing[it.url]);
  const mirrorBusy = mirrors.some((it) => testing[it.url]);
  const tested = mirrors.filter((it) => !!probes[it.url]).length;

  const body = (
    <div className="flex flex-col min-h-0" style={{ maxHeight: isMobile ? "74vh" : "min(72vh, 620px)" }}>
      <div className="shrink-0 flex items-center gap-2 px-4 pt-3 pb-2">
        <span className="w-8 h-8 rounded-full bg-s3 flex items-center justify-center text-primary"><ISettings size={16} /></span>
        <div className="flex-1 min-w-0">
          <div className="text-[14px] font-bold text-on leading-tight">线路</div>
          <div className="text-[10.5px] text-mut mt-0.5 truncate">当前：{state ? hostOf(state.base) : "读取中…"}</div>
        </div>
        <button onClick={onClose} aria-label="关闭" className="w-8 h-8 rounded-full bg-s3/80 flex items-center justify-center text-mut pressable"><IClose size={16} /></button>
      </div>

      <div className="flex-1 scroll-y px-3 pb-4">
        <div className="flex items-center gap-2 px-1 mt-1 mb-1.5">
          <span className="text-[10.5px] font-semibold text-dim tracking-wide">固定线路</span>
          <span className="text-[10px] text-dim">需代理 / 非大陆网络</span>
          <button onClick={() => { void probeAll(fixed.map((it) => it.url)); }} disabled={fixedBusy || !fixed.length}
            className="ml-auto text-[10.5px] text-primary pressable disabled:opacity-50">
            {fixedBusy ? "检测中…" : "全部检测"}
          </button>
        </div>
        <div className="rounded-(--r-md) bg-s2 divide-y divide-s3 overflow-hidden">
          {fixed.map((it) => (
            <Row key={it.url} item={it} current={state?.base === it.url} probe={probes[it.url]}
              busy={!!testing[it.url]} disabled={!!switching} onPick={pick} onProbe={(u) => { void probeOne(u); }} />
          ))}
          {!fixed.length && <div className="px-3.5 py-3 text-[11px] text-mut">读取中…</div>}
        </div>

        <div className="flex items-center gap-2 px-1 mt-4 mb-1.5">
          <span className="text-[10.5px] font-semibold text-dim tracking-wide">镜像线路</span>
          <span className="text-[10px] text-dim">一般可直连 · 仅游客浏览</span>
          <button onClick={() => { void probeAll(mirrors.map((it) => it.url)); }} disabled={mirrorBusy || !mirrors.length}
            className="inline-flex items-center gap-1 text-[10.5px] text-primary pressable disabled:opacity-50">
            {mirrorBusy ? "测速中…" : `全部检测${mirrors.length ? `（${mirrors.length}）` : ""}`}
          </button>
          <button onClick={() => { void refreshMirrorsAndProbe(); }} disabled={loadingMirrors}
            className="ml-auto inline-flex items-center gap-1 text-[10.5px] text-primary pressable disabled:opacity-50">
            <IRefresh size={12} />{loadingMirrors ? "获取中…" : "刷新"}
          </button>
        </div>
        <div className="rounded-(--r-md) bg-s2 divide-y divide-s3 overflow-hidden">
          {loadingMirrors && !mirrors.length && <div className="flex justify-center py-6"><div className="w-6 h-6 spinner" /></div>}
          {!loadingMirrors && mirrorErr && !mirrors.length && (
            <div className="px-3.5 py-3">
              <div className="text-[11.5px] text-danger">镜像线路获取失败</div>
              <div className="text-[10.5px] text-mut mt-1 break-all">{mirrorErr}</div>
            </div>
          )}
          {!loadingMirrors && !mirrorErr && loaded && mirrors.length === 0 && (
            <div className="px-3.5 py-3 text-[11px] text-mut">地址发布页里没有可用的镜像地址</div>
          )}
          {mirrors.map((it) => (
            <Row key={it.url} item={it} current={state?.base === it.url} probe={probes[it.url]}
              busy={!!testing[it.url]} disabled={!!switching} onPick={pick} onProbe={(u) => { void probeOne(u); }} />
          ))}
        </div>

        {(mirrorBusy || tested > 0) && (
          <div className="px-1 mt-1.5 text-[10px] text-dim tabular-nums">
            {mirrorBusy
              ? `测速中 ${tested}/${mirrors.length} · 已测结果按延迟实时排序`
              : `已测 ${tested}/${mirrors.length} · 按延迟排序（速度作同延迟参考）`}
          </div>
        )}
        {!loadingMirrors && mirrorErr && mirrors.length > 0 && (
          <div className="px-1 mt-1.5 text-[10px] text-danger/80 break-all">刷新失败：{mirrorErr}（显示上次结果）</div>
        )}

        <div className="text-[10px] text-dim leading-relaxed px-1 mt-4">
          启动后会自动刷新镜像地址并测速，每测完一条立即显示延迟与速度并重排。切换后立即生效，请求链路与数据模型不变；不做自动切换，只有点「检测」时才探测一次。
        </div>
      </div>
    </div>
  );

  return isMobile
    ? <Sheet open={open} onClose={onClose}>{body}</Sheet>
    : <Modal open={open} onClose={onClose} width={460}>{body}</Modal>;
}
