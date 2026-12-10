import { currentLang, type Lang } from "./i18n";

const ALL_DAYS_MASK = 0b0111_1111;
const WEEKDAYS_MASK = 0b0011_1110;
const WEEKENDS_MASK = 0b0100_0001;
const MON_FIRST_ORDER = [1, 2, 3, 4, 5, 6, 0] as const;

const ZH_DAY_NAMES = ["日", "一", "二", "三", "四", "五", "六"] as const;
const ZH_SINGLE_DAY = ["每周日", "每周一", "每周二", "每周三", "每周四", "每周五", "每周六"] as const;
const EN_SHORT_DAY = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"] as const;

const INTERVAL_RE = /^(?:every\s+)?(\d+)\s*([smhd])$/i;
const ALPHA_DAYS_TOKEN_RE = /^[a-z]+(?:[-,][a-z]+)*$/i;
const WINDOW_TOKEN_RE = /^\d{2}:\d{2}-\d{2}:\d{2}$/;

type IntervalUnit = "s" | "m" | "h" | "d";

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

function parseWeekdayToken(tok: string): number | null {
  switch (tok.trim().toLowerCase()) {
    case "sun":
    case "sunday":
    case "0":
    case "7":
      return 0;
    case "mon":
    case "monday":
    case "1":
      return 1;
    case "tue":
    case "tuesday":
    case "2":
      return 2;
    case "wed":
    case "wednesday":
    case "3":
      return 3;
    case "thu":
    case "thursday":
    case "4":
      return 4;
    case "fri":
    case "friday":
    case "5":
      return 5;
    case "sat":
    case "saturday":
    case "6":
      return 6;
    default:
      return null;
  }
}

/**
 * Parses `days` array tokens (e.g. `["mon-fri"]`, `["mon", "wed"]`) into a 7-bit mask
 * where bit 0 is Sunday and bit 6 is Saturday. Returns `null` if any token is invalid.
 */
function parseDayTokensToMask(tokens: readonly string[]): number | null {
  let mask = 0;
  let sawSegment = false;

  for (const rawEntry of tokens) {
    for (const rawSeg of rawEntry.split(",")) {
      const seg = rawSeg.trim().toLowerCase();
      if (!seg) continue;
      sawSegment = true;
      const dashIdx = seg.indexOf("-");
      if (dashIdx >= 0) {
        const startStr = seg.slice(0, dashIdx).trim();
        const endStr = seg.slice(dashIdx + 1).trim();
        if (!startStr || !endStr || endStr.includes("-")) return null;
        const start = parseWeekdayToken(startStr);
        const end = parseWeekdayToken(endStr);
        if (start === null || end === null) return null;
        let d = start;
        for (let guard = 0; guard < 7; guard++) {
          mask |= 1 << d;
          if (d === end) break;
          d = (d + 1) % 7;
        }
      } else {
        const day = parseWeekdayToken(seg);
        if (day === null) return null;
        mask |= 1 << day;
      }
    }
  }

  return sawSegment ? mask : ALL_DAYS_MASK;
}

function parseFixedInt(raw: string, min: number, max: number): number | null {
  const s = raw.trim();
  if (!/^\d+$/.test(s)) return null;
  const val = Number(s);
  return Number.isSafeInteger(val) && val >= min && val <= max ? val : null;
}

function parseStepInt(raw: string): number | null {
  const m = raw.trim().match(/^\*\/(\d+)$/);
  if (!m) return null;
  const step = Number(m[1]);
  return Number.isSafeInteger(step) && step >= 1 ? step : null;
}

function parseCronDowMask(field: string): number | null {
  let mask = 0;
  for (const rawItem of field.split(",")) {
    const item = rawItem.trim();
    if (!item) return null;
    const slashIdx = item.indexOf("/");
    const rangePart = (slashIdx >= 0 ? item.slice(0, slashIdx) : item).trim();
    const stepPart = slashIdx >= 0 ? item.slice(slashIdx + 1).trim() : null;
    if (stepPart !== null && stepPart.includes("/")) return null;

    let step = 1;
    if (stepPart !== null) {
      if (!/^\d+$/.test(stepPart)) return null;
      step = Number(stepPart);
      if (!Number.isSafeInteger(step) || step <= 0) return null;
    }

    let start: number;
    let end: number;
    if (rangePart === "*") {
      start = 0;
      end = 7;
    } else if (rangePart.includes("-")) {
      const dashIdx = rangePart.indexOf("-");
      const sStr = rangePart.slice(0, dashIdx).trim();
      const eStr = rangePart.slice(dashIdx + 1).trim();
      if (!sStr || !eStr || eStr.includes("-")) return null;
      const sVal = parseFixedInt(sStr, 0, 7);
      const eVal = parseFixedInt(eStr, 0, 7);
      if (sVal === null || eVal === null || sVal > eVal) return null;
      start = sVal;
      end = eVal;
    } else {
      const val = parseFixedInt(rangePart, 0, 7);
      if (val === null) return null;
      start = val;
      end = val;
    }

    for (let c = start; c <= end; c++) {
      if ((c - start) % step === 0) {
        mask |= 1 << (c % 7);
      }
    }
  }
  return mask === 0 ? null : mask;
}

function formatDayMask(mask: number, isZh: boolean): string | null {
  if (mask === 0 || mask === ALL_DAYS_MASK) return null;
  if (mask === WEEKDAYS_MASK) return isZh ? "工作日" : "Mon-Fri";
  if (mask === WEEKENDS_MASK) return isZh ? "周末" : "Sat-Sun";

  const ordered = MON_FIRST_ORDER.filter((d) => (mask & (1 << d)) !== 0);
  if (ordered.length === 1) {
    const d = ordered[0];
    return isZh ? ZH_SINGLE_DAY[d] : EN_SHORT_DAY[d];
  }

  if (ordered.length >= 3) {
    const firstIdx = MON_FIRST_ORDER.indexOf(ordered[0]);
    const lastIdx = MON_FIRST_ORDER.indexOf(ordered[ordered.length - 1]);
    if (lastIdx - firstIdx === ordered.length - 1) {
      const first = ordered[0];
      const last = ordered[ordered.length - 1];
      return isZh
        ? `周${ZH_DAY_NAMES[first]}至周${ZH_DAY_NAMES[last]}`
        : `${EN_SHORT_DAY[first]}-${EN_SHORT_DAY[last]}`;
    }
  }

  return isZh
    ? `周${ordered.map((d) => ZH_DAY_NAMES[d]).join("、")}`
    : ordered.map((d) => EN_SHORT_DAY[d]).join(",");
}

function parseInterval(raw: string): { n: number; unit: IntervalUnit } | null {
  const m = raw.trim().match(INTERVAL_RE);
  if (!m) return null;
  const n = Number(m[1]);
  if (!Number.isSafeInteger(n) || n <= 0) return null;
  return { n, unit: m[2].toLowerCase() as IntervalUnit };
}

function formatInterval(
  n: number,
  unit: IntervalUnit,
  compact: boolean,
  isZh: boolean,
): string {
  switch (unit) {
    case "s":
      return isZh ? `每${n}秒` : `${compact ? "" : "every "}${n}s`;
    case "m":
      return isZh ? `每${n}分` : `${compact ? "" : "every "}${n}m`;
    case "h":
      if (n === 1) {
        return isZh ? "每小时" : compact ? "1h" : "every 1h";
      }
      return isZh ? `每${n}小时` : `${compact ? "" : "every "}${n}h`;
    case "d":
      if (n === 1) {
        return isZh ? "每天" : compact ? "1d" : "Daily";
      }
      return isZh ? `每${n}天` : `${compact ? "" : "every "}${n}d`;
  }
}

interface FormattedCronParts {
  dayLabel: string | null;
  body: string;
  defaultDaily: boolean;
}

function formatCronParts(
  raw: string,
  overrideDaysMask: number | null,
  hasWindow: boolean,
  isZh: boolean,
): FormattedCronParts | null {
  const parts = raw.trim().split(/\s+/);
  if (parts.length !== 5) return null;
  const [minF, hourF, domF, monF, dowF] = parts;

  const dowMask = parseCronDowMask(dowF);
  if (dowMask === null) return null;
  const effectiveMask = overrideDaysMask !== null ? dowMask & overrideDaysMask : dowMask;
  if (effectiveMask === 0) return null;

  const dayLabel = formatDayMask(effectiveMask, isZh);
  const compactInterval = Boolean(dayLabel) || hasWindow;

  if (domF === "*" && monF === "*") {
    const min = parseFixedInt(minF, 0, 59);
    const hour = parseFixedInt(hourF, 0, 23);
    if (min !== null && hour !== null) {
      return {
        dayLabel,
        body: `${pad2(hour)}:${pad2(min)}`,
        defaultDaily: true,
      };
    }

    if (min !== null && hourF.includes(",")) {
      const hourTokens = hourF.split(",");
      if (hourTokens.length >= 2 && hourTokens.length <= 3) {
        const hours = hourTokens.map((t) => parseFixedInt(t, 0, 23));
        if (hours.every((h): h is number => h !== null)) {
          return {
            dayLabel,
            body: hours.map((h) => `${pad2(h)}:${pad2(min)}`).join("/"),
            defaultDaily: true,
          };
        }
      }
    }

    const minStep = parseStepInt(minF);
    if (minStep !== null && hourF === "*") {
      return {
        dayLabel,
        body: formatInterval(minStep, "m", compactInterval, isZh),
        defaultDaily: false,
      };
    }

    if (minStep !== null) {
      const rangeMatch = hourF.trim().match(/^(\d+)-(\d+)$/);
      if (rangeMatch) {
        const h1 = parseFixedInt(rangeMatch[1], 0, 23);
        const h2 = parseFixedInt(rangeMatch[2], 0, 23);
        if (h1 !== null && h2 !== null && h1 <= h2) {
          return {
            dayLabel,
            body: `${pad2(h1)}:00-${pad2(h2)}:59 ${formatInterval(minStep, "m", true, isZh)}`,
            defaultDaily: false,
          };
        }
      }
    }

    if (min !== null && hourF === "*") {
      const body =
        min === 0
          ? isZh
            ? "每小时"
            : "Hourly"
          : isZh
            ? `每小时 :${pad2(min)}`
            : `Hourly :${pad2(min)}`;
      return {
        dayLabel,
        body,
        defaultDaily: false,
      };
    }

    const hourStep = parseStepInt(hourF);
    if (min !== null && hourStep !== null) {
      const minSuffix = min === 0 ? "" : ` :${pad2(min)}`;
      return {
        dayLabel,
        body: `${formatInterval(hourStep, "h", compactInterval, isZh)}${minSuffix}`,
        defaultDaily: false,
      };
    }
  }

  const dom = parseFixedInt(domF, 1, 31);
  if (dom !== null && monF === "*" && effectiveMask === ALL_DAYS_MASK) {
    const min = parseFixedInt(minF, 0, 59);
    const hour = parseFixedInt(hourF, 0, 23);
    if (min !== null && hour !== null) {
      return {
        dayLabel: null,
        body: isZh
          ? `每月${dom}日 ${pad2(hour)}:${pad2(min)}`
          : `Day ${dom} ${pad2(hour)}:${pad2(min)}`,
        defaultDaily: false,
      };
    }
  }

  return null;
}

/**
 * Formats a structured schedule rule (`days`, `window`, `expression`) into a unified
 * human-readable display string in the active or specified UI language.
 */
export function formatScheduleRuleLabel(
  rule: { days?: readonly string[]; window?: string | null; expression: string },
  lang?: Lang,
): string {
  const isZh = (lang ?? currentLang()) === "zh";
  const expr = rule.expression.trim();
  const rawDays = (rule.days ?? []).map((d) => d.trim()).filter(Boolean);
  const rawWindow = (rule.window ?? "").trim();

  const daysMask = rawDays.length > 0 ? parseDayTokensToMask(rawDays) : null;
  const fallbackDayLabel =
    daysMask !== null
      ? formatDayMask(daysMask, isZh)
      : rawDays.length > 0
        ? rawDays.join(",")
        : null;

  const interval = parseInterval(expr);
  if (interval) {
    const hasPrefix = Boolean(fallbackDayLabel) || Boolean(rawWindow);
    return [
      fallbackDayLabel,
      rawWindow || null,
      formatInterval(interval.n, interval.unit, hasPrefix, isZh),
    ]
      .filter(Boolean)
      .join(" ");
  }

  if (rawDays.length === 0 || daysMask !== null) {
    const cronParts = formatCronParts(expr, daysMask, Boolean(rawWindow), isZh);
    if (cronParts) {
      if (rawWindow) {
        return [cronParts.dayLabel, rawWindow, cronParts.body].filter(Boolean).join(" ");
      }
      if (cronParts.dayLabel) {
        return `${cronParts.dayLabel} ${cronParts.body}`;
      }
      if (cronParts.defaultDaily) {
        return `${isZh ? "每天" : "Daily"} ${cronParts.body}`;
      }
      return cronParts.body;
    }
  }

  return [fallbackDayLabel, rawWindow || null, expr || null].filter(Boolean).join(" ");
}

/**
 * Formats a backend schedule summary string (e.g. `30 17 * * 1-5`,
 * `mon-fri 08:30-19:30 5m`, or `mon-fri 08:00-18:00 every 10s; +1`) into a
 * unified bilingual display string. Falls back to the raw string when unrecognized.
 */
export function formatScheduleExpression(raw: string, lang?: Lang): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";

  const multiMatch = trimmed.match(/^(.*?);\s*\+(\d+)$/);
  const base = multiMatch ? multiMatch[1].trim() : trimmed;
  const plusSuffix = multiMatch ? ` +${multiMatch[2]}` : "";

  let rest = base;
  const days: string[] = [];
  let window = "";

  const firstSpace = rest.search(/\s/);
  if (firstSpace > 0) {
    const head = rest.slice(0, firstSpace);
    const tail = rest.slice(firstSpace).trim();
    if (
      tail &&
      head.toLowerCase() !== "every" &&
      ALPHA_DAYS_TOKEN_RE.test(head) &&
      parseDayTokensToMask([head]) !== null
    ) {
      days.push(head);
      rest = tail;
    }
  }

  const nextSpace = rest.search(/\s/);
  if (nextSpace > 0) {
    const head = rest.slice(0, nextSpace);
    const tail = rest.slice(nextSpace).trim();
    if (tail && WINDOW_TOKEN_RE.test(head)) {
      window = head;
      rest = tail;
    }
  }

  return `${formatScheduleRuleLabel({ days, window, expression: rest }, lang)}${plusSuffix}`;
}
