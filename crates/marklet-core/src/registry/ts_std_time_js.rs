pub const STD_TIME_JS: &str = r#"
function unwrapRes(rawJson) {
  const res = JSON.parse(rawJson);
  if (!res || !res.ok) {
    throw new Error((res && res.error) || "marklet:std/time operation failed");
  }
  return res.data;
}

export class Zoned {
  constructor(data) {
    this._d = data;
  }

  toString() {
    return this._d.str;
  }

  toISO() {
    return this._d.iso;
  }

  toJSON() {
    return this._d.str;
  }

  get epochMs() {
    return this._d.epochMs;
  }

  get year() {
    return this._d.year;
  }

  get month() {
    return this._d.month;
  }

  get day() {
    return this._d.day;
  }

  get hour() {
    return this._d.hour;
  }

  get minute() {
    return this._d.minute;
  }

  get second() {
    return this._d.second;
  }

  get weekday() {
    return this._d.weekday;
  }

  get timezone() {
    return this._d.timezone;
  }

  add(spanOrIso) {
    return new Zoned(
      unwrapRes(globalThis.__marklet_std_time_arith(this._d.str, false, JSON.stringify(spanOrIso)))
    );
  }

  subtract(spanOrIso) {
    return new Zoned(
      unwrapRes(globalThis.__marklet_std_time_arith(this._d.str, true, JSON.stringify(spanOrIso)))
    );
  }

  startOf(unit) {
    return new Zoned(unwrapRes(globalThis.__marklet_std_time_start_of(this._d.str, String(unit))));
  }

  format(strftimeFmt) {
    return unwrapRes(globalThis.__marklet_std_time_format(this._d.str, String(strftimeFmt)));
  }

  withTimezone(tz) {
    return new Zoned(unwrapRes(globalThis.__marklet_std_time_with_tz(this._d.str, String(tz))));
  }

  until(other, largest) {
    const otherStr = other instanceof Zoned ? other._d.str : String(other);
    const largestUnit =
      typeof largest === "string"
        ? largest
        : largest && typeof largest === "object" && typeof largest.largestUnit === "string"
          ? largest.largestUnit
          : null;
    const raw = unwrapRes(globalThis.__marklet_std_time_until(this._d.str, otherStr, largestUnit));
    return {
      years: raw.years,
      months: raw.months,
      weeks: raw.weeks,
      days: raw.days,
      hours: raw.hours,
      minutes: raw.minutes,
      seconds: raw.seconds,
      milliseconds: raw.milliseconds,
      totalMs: raw.totalMs,
      toString() {
        return raw.str;
      },
    };
  }

  compare(other) {
    const otherMs = other instanceof Zoned ? other.epochMs : parse(String(other)).epochMs;
    if (this.epochMs < otherMs) return -1;
    if (this.epochMs > otherMs) return 1;
    return 0;
  }

  static compare(a, b) {
    return a.compare(b);
  }
}

export function now(tz) {
  return new Zoned(unwrapRes(globalThis.__marklet_std_time_now(tz === undefined ? null : String(tz))));
}

export function parse(text, tz) {
  return new Zoned(
    unwrapRes(globalThis.__marklet_std_time_parse(String(text), tz === undefined ? null : String(tz)))
  );
}

export function range(keyword, opts) {
  const o = opts && typeof opts === "object" ? opts : {};
  const payload = {
    tz: o.tz === undefined ? null : String(o.tz),
    weekStart: o.weekStart === undefined ? null : String(o.weekStart),
    nowStr: o.now instanceof Zoned ? o.now.toString() : typeof o.now === "string" ? o.now : null,
  };
  const data = unwrapRes(globalThis.__marklet_std_time_range(String(keyword), JSON.stringify(payload)));
  return {
    start: new Zoned(data.start),
    end: new Zoned(data.end),
    label: data.label,
  };
}
"#;
