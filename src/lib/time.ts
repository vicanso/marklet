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
