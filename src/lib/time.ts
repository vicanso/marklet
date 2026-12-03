import { L } from "./i18n";

/** Relative time formatting matching Noop's quiet tabular timestamps. */
export function since(iso?: string | null): string {
  if (!iso) return "";
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return "";
  const diffSec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (diffSec < 60) return L("just now", "刚刚");
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return L(`${mins} min`, `${mins} 分钟`);
  const hours = Math.floor(mins / 60);
  if (hours < 24) return L(`${hours} h`, `${hours} 小时`);
  const d = new Date(ms);
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${mm}-${dd}`;
}

/** Date group header: "Today"/"今天", "Yesterday"/"昨天", or YYYY-MM-DD. */
export function dayLabel(iso?: string | null): string {
  if (!iso) return L("Earlier", "更早");
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return L("Earlier", "更早");
  const d = new Date(ms);
  const now = new Date();
  const sameDay = (a: Date, b: Date) =>
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate();

  if (sameDay(d, now)) return L("Today", "今天");
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (sameDay(d, yesterday)) return L("Yesterday", "昨天");

  const yyyy = d.getFullYear();
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  return `${yyyy}-${mm}-${dd}`;
}

/** Compact step/run latency formatter (`820ms`, `2.3s`, `1m 04s`). */
export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return "0ms";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const totalSec = ms / 1000;
  if (totalSec < 60) return `${totalSec.toFixed(1)}s`;
  const mins = Math.floor(totalSec / 60);
  const secs = Math.floor(totalSec % 60);
  return `${mins}m ${String(secs).padStart(2, "0")}s`;
}

/** Local wall-clock time formatter (`HH:MM` or `HH:MM:SS`). */
export function formatLocalClock(iso?: string | null, withSeconds = false): string {
  if (!iso) return "";
  const ms = Date.parse(iso);
  if (Number.isFinite(ms)) {
    const d = new Date(ms);
    const hh = String(d.getHours()).padStart(2, "0");
    const mi = String(d.getMinutes()).padStart(2, "0");
    if (!withSeconds) return `${hh}:${mi}`;
    const ss = String(d.getSeconds()).padStart(2, "0");
    return `${hh}:${mi}:${ss}`;
  }
  const idx = iso.indexOf("T");
  if (idx === -1) return iso;
  return iso.slice(idx + 1, idx + (withSeconds ? 9 : 6));
}

/** Format upcoming schedule trigger time relative to now, or localized fallback. */
export function formatUpcoming(iso?: string | null, enabled = true): string {
  if (!enabled) return L("Paused", "已暂停");
  if (!iso) return L("Off", "未启用");
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return iso;
  const diffSec = Math.round((ms - Date.now()) / 1000);
  if (diffSec <= 0) return L("Due now", "即将触发");
  if (diffSec < 60) return L(`in ${diffSec}s`, `${diffSec} 秒后`);
  const mins = Math.floor(diffSec / 60);
  if (mins < 60) return L(`in ${mins}m`, `${mins} 分钟后`);
  const hours = Math.floor(mins / 60);
  if (hours < 24) return L(`in ${hours}h ${mins % 60}m`, `${hours} 小时 ${mins % 60} 分钟后`);
  const d = new Date(ms);
  const mm = String(d.getMonth() + 1).padStart(2, "0");
  const dd = String(d.getDate()).padStart(2, "0");
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return `${mm}-${dd} ${hh}:${mi}`;
}
