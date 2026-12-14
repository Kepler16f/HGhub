/* 线路（数据源）状态：启动后后台刷新镜像地址并自动测速，测速结果逐条回填。
 *
 * 为什么要单独做一个 store：
 * - 启动即预热：用户点开「线路」时列表和速度已经就绪，不用现场等；
 * - 实时反馈：后端每测完一条就推 `line://probe`，这里立刻更新并按延迟重排，
 *   而不是等整批跑完才一次性刷新（旧实现的体感就是「点了没反应」）。
 *
 * 注意：必须在应用启动时调用 initLineStore()（见 main.tsx），否则收不到逐条结果。 */
import { useSyncExternalStore } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, type LineItem, type LineProbe } from "./api";

/** 后端逐条测速结果事件 */
export const LINE_PROBE_EVENT = "line://probe";

type Snapshot = {
  /** 镜像线路：始终按测速结果排序（可用 → 未测 → 失败） */
  items: LineItem[];
  /** url → 最近一次测速结果 */
  probes: Record<string, LineProbe>;
  /** 正在测速的 url（逐行显示转圈） */
  testing: Record<string, true>;
  /** 镜像列表是否已尝试加载过（区分「还没拉」和「拉回来是空的」） */
  loaded: boolean;
  loadingMirrors: boolean;
  mirrorErr: string;
  source: string;
  updatedAt: number;
};

const EMPTY: Snapshot = {
  items: [],
  probes: {},
  testing: {},
  loaded: false,
  loadingMirrors: false,
  mirrorErr: "",
  source: "",
  updatedAt: 0,
};

let snapshot: Snapshot = EMPTY;
const listeners = new Set<() => void>();

function subscribe(fn: () => void) {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

const getSnapshot = () => snapshot;

function patch(next: Partial<Snapshot>) {
  snapshot = { ...snapshot, ...next };
  listeners.forEach((fn) => fn());
}

export function useLineStore(): Snapshot {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

/** 测速排序：可用的排最前（延迟升序，同延迟看速度），未测的居中，失败的最后。
 *  未测/失败组内保持原始顺序（Array.sort 稳定），避免列表反复乱跳。 */
export function sortByProbe(items: LineItem[], probes: Record<string, LineProbe>): LineItem[] {
  const rank = (item: LineItem) => {
    const probe = probes[item.url];
    if (!probe) return 1;
    return probe.ok ? 0 : 2;
  };
  return [...items].sort((a, b) => {
    const ra = rank(a);
    const rb = rank(b);
    if (ra !== rb) return ra - rb;
    if (ra !== 0) return 0;
    const pa = probes[a.url];
    const pb = probes[b.url];
    const ms = (pa?.ms ?? Number.POSITIVE_INFINITY) - (pb?.ms ?? Number.POSITIVE_INFINITY);
    if (ms !== 0) return ms;
    return (pb?.kbps ?? 0) - (pa?.kbps ?? 0);
  });
}

/** 应用一条测速结果（事件回调与接口返回值共用，重复调用是幂等的）。 */
function applyProbe(probe: LineProbe | null | undefined) {
  if (!probe || typeof probe.url !== "string" || !probe.url) return;
  const probes = { ...snapshot.probes, [probe.url]: probe };
  const testing = { ...snapshot.testing };
  delete testing[probe.url];
  patch({
    probes,
    testing,
    items: sortByProbe(snapshot.items, probes),
    updatedAt: Date.now(),
  });
}

/** 拉取镜像线路地址（保留已有测速结果，重新测速时再逐条覆盖）。 */
export async function refreshMirrors(): Promise<LineItem[]> {
  // 启动预热和弹窗打开可能同时触发，已在拉取时直接复用当前列表
  if (snapshot.loadingMirrors) return snapshot.items;
  patch({ loadingMirrors: true, mirrorErr: "" });
  try {
    const res = await api.lineMirrors();
    const items = res?.items || [];
    // 保留已有测速结果（固定线路的结果也在同一个 map 里，不能因为刷新镜像就清掉）
    patch({
      items: sortByProbe(items, snapshot.probes),
      source: res?.source || "",
      loadingMirrors: false,
      loaded: true,
    });
    return items;
  } catch (e) {
    // 刷新失败时保留上一次的列表（临时网络波动不该把可用线路清空）
    patch({
      loadingMirrors: false,
      loaded: true,
      mirrorErr: (e as Error).message || "镜像线路获取失败",
    });
    return snapshot.items;
  }
}

/** 批量测速：结果通过 `line://probe` 逐条回来，这里只负责标记「测速中」。 */
export async function probeAll(urls: string[]): Promise<void> {
  const list = Array.from(new Set(urls.filter(Boolean)));
  if (!list.length) return;
  const testing = { ...snapshot.testing };
  for (const url of list) testing[url] = true;
  patch({ testing });
  try {
    const res = await api.lineProbe(list);
    // 事件可能不可用（浏览器预览 / 旧宿主）：用返回值兜底补齐
    if (Array.isArray(res)) {
      for (const probe of res) applyProbe(probe);
    }
  } catch {
    // 整批失败（网络层异常）：仅清掉测速中状态，用户可再点一次
  } finally {
    const left = { ...snapshot.testing };
    for (const url of list) delete left[url];
    patch({ testing: left });
  }
}

/** 单条测速（列表右侧「检测」按钮）。 */
export async function probeOne(url: string): Promise<void> {
  if (!url) return;
  patch({ testing: { ...snapshot.testing, [url]: true } });
  try {
    const res = await api.lineProbe([url]);
    if (Array.isArray(res) && res[0]) applyProbe(res[0]);
  } catch {
    // 忽略：失败结果通常已经由事件回填
  } finally {
    const left = { ...snapshot.testing };
    delete left[url];
    patch({ testing: left });
  }
}

/* ── 启动预热 ───────────────────────────────────────────── */

let started = false;

/** 启动预热：后台刷新镜像地址 → 自动测速。
 *  失败静默（离线/旧宿主），用户仍可在「线路」里手动刷新与检测。 */
async function warmup(): Promise<void> {
  try {
    // 用户已经手动打开过「线路」并拉到列表时不必重复拉取
    if (!snapshot.loaded || !snapshot.items.length) await refreshMirrors();
    if (!snapshot.items.length) return;
    // 省流量模式只刷新地址，不自动跑测速（每条都要拉一次封面图）
    const conn = (navigator as Navigator & { connection?: { saveData?: boolean } }).connection;
    if (conn?.saveData) return;
    await probeAll(snapshot.items.map((item) => item.url));
  } catch {
    // 静默：预热失败不影响正常使用
  }
}

/** 启动时注册一次事件监听，并在首屏稳定后开始后台预热。 */
export function initLineStore(): void {
  if (started) return;
  started = true;
  void listen<LineProbe>(LINE_PROBE_EVENT, (event) => applyProbe(event.payload)).catch(() => {
    // 浏览器预览没有 Tauri 事件系统，忽略
  });
  window.setTimeout(() => {
    void warmup();
  }, 1500);
}

/** 手动刷新（「线路」弹窗里的刷新按钮）：拉新地址后自动重新测速。 */
export async function refreshMirrorsAndProbe(): Promise<void> {
  const items = await refreshMirrors();
  if (items.length) await probeAll(items.map((item) => item.url));
}
