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

const EN_MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

function formatMonthDayClock(d: Date): string {
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");
  return L(
    `${EN_MONTHS[d.getMonth()]} ${d.getDate()}, ${hh}:${mi}`,
    `${d.getMonth() + 1}月${d.getDate()}日 ${hh}:${mi}`,
  );
}

export interface DeadlineCountdown {
  /** Full line for Run detail cards, e.g. `5 hours left · expires Dec 10, 09:00`. */
  text: string;
  /** Compact remaining label for Needs me Accordion headers, e.g. `5h left` / `还剩 5 小时`. */
  shortRemaining: string;
  /** True during the final hour (or when already past deadline), signalling danger color. */
  isFinalHour: boolean;
  isExpired: boolean;
}

/** Format remaining and absolute expiry time for pending Approval Gate / Human Input Step cards. */
export function formatDeadlineCountdown(
  expiresAtIso?: string | null,
  nowMs: number = Date.now(),
): DeadlineCountdown | null {
  if (!expiresAtIso) return null;
  const expMs = Date.parse(expiresAtIso);
  if (!Number.isFinite(expMs)) return null;

  const diffMs = expMs - nowMs;
  const absStr = formatMonthDayClock(new Date(expMs));

  if (diffMs <= 0) {
    return {
      text: L(`Expired · ${absStr}`, `已过期 · ${absStr}`),
      shortRemaining: L("Expired", "已过期"),
      isFinalHour: true,
      isExpired: true,
    };
  }

  const totalMins = Math.ceil(diffMs / 60_000);
  const isFinalHour = diffMs <= 3_600_000;

  let remainingLong: string;
  let shortRemaining: string;
  if (totalMins < 60) {
    remainingLong =
      totalMins <= 1
        ? L("< 1 min left", "剩余不足 1 分钟")
        : L(`${totalMins} min left`, `还剩 ${totalMins} 分钟`);
    shortRemaining =
      totalMins <= 1 ? L("< 1m left", "< 1 分钟") : L(`${totalMins}m left`, `还剩 ${totalMins} 分钟`);
  } else if (totalMins < 24 * 60) {
    const hours = Math.floor(totalMins / 60);
    const remMins = totalMins % 60;
    remainingLong =
      hours === 1 && remMins === 0
        ? L("1 hour left", "还剩 1 小时")
        : remMins > 0 && hours < 6
          ? L(`${hours}h ${remMins}m left`, `还剩 ${hours} 小时 ${remMins} 分钟`)
          : L(`${hours} hours left`, `还剩 ${hours} 小时`);
    shortRemaining = L(`${hours}h left`, `还剩 ${hours} 小时`);
  } else {
    const days = Math.floor(totalMins / (24 * 60));
    const remHours = Math.floor((totalMins % (24 * 60)) / 60);
    remainingLong =
      days === 1 && remHours === 0
        ? L("1 day left", "还剩 1 天")
        : remHours > 0
          ? L(`${days}d ${remHours}h left`, `还剩 ${days} 天 ${remHours} 小时`)
          : L(`${days} days left`, `还剩 ${days} 天`);
    shortRemaining = L(`${days}d left`, `还剩 ${days} 天`);
  }

  return {
    text: L(`${remainingLong} · expires ${absStr}`, `${remainingLong} · ${absStr} 过期`),
    shortRemaining,
    isFinalHour,
    isExpired: false,
  };
}

/** Human-readable baseline label for Overview "Since last visit" summary line. */
export function formatVisitBaselineLabel(iso?: string | null, nowMs: number = Date.now()): string {
  if (!iso) return L("Last 24 hours", "近 24 小时");
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return L("Last 24 hours", "近 24 小时");
  const d = new Date(ms);
  const now = new Date(nowMs);
  const sameDay = (a: Date, b: Date) =>
    a.getFullYear() === b.getFullYear() &&
    a.getMonth() === b.getMonth() &&
    a.getDate() === b.getDate();
  const hh = String(d.getHours()).padStart(2, "0");
  const mi = String(d.getMinutes()).padStart(2, "0");

  if (sameDay(d, now)) {
    return L(`Since today ${hh}:${mi}`, `自今天 ${hh}:${mi} 以来`);
  }
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (sameDay(d, yesterday)) {
    return L(`Since yesterday ${hh}:${mi}`, `自昨天 ${hh}:${mi} 以来`);
  }
  return L(`Since ${formatMonthDayClock(d)}`, `自 ${formatMonthDayClock(d)} 以来`);
}
