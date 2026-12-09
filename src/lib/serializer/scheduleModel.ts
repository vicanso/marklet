export interface ScheduleRuleModel {
  mode: "interval" | "cron";
  expression: string;
  days: string[];
  window: string;
  input?: Record<string, unknown>;
}

export interface WorkflowScheduleModel {
  enabled: boolean;
  catchUp?: boolean;
  mode: "interval" | "cron";
  expression: string;
  input?: Record<string, unknown>;
  rules?: ScheduleRuleModel[];
  network?: string[];
}

export type ScheduleApiSpec =
  | string
  | {
      enabled?: boolean;
      catch_up?: boolean;
      every?: string;
      cron?: string;
      input?: Record<string, unknown>;
      network?: string | string[];
      rules?: Array<{
        days?: string[];
        window?: string;
        every?: string;
        cron?: string;
        input?: Record<string, unknown>;
      }>;
    };

const INTERVAL_RE = /^(?:every\s+)?\d+\s*[smhd]$/i;

export function isIntervalExpression(expr: string): boolean {
  return INTERVAL_RE.test(expr.trim());
}

function isPlainObject(v: unknown): v is Record<string, unknown> {
  return Boolean(v) && typeof v === "object" && !Array.isArray(v);
}

export function normalizeScheduleNetworkList(raw: unknown): string[] | undefined {
  const list = Array.isArray(raw)
    ? raw.filter((v): v is string => typeof v === "string")
    : typeof raw === "string"
      ? [raw]
      : [];
  const deduped = Array.from(new Set(list.map((s) => s.trim()).filter(Boolean)));
  return deduped.length > 0 ? deduped : undefined;
}

/** Whether a schedule model uses multiple rules or per-rule day/window/input constraints. */
export function isMultiRuleSchedule(model: WorkflowScheduleModel | null | undefined): boolean {
  if (!model) return false;
  const rules = model.rules ?? [];
  if (rules.length > 1) return true;
  if (rules.length === 1) {
    const r = rules[0];
    return (
      (Array.isArray(r.days) && r.days.some((d) => d.trim().length > 0)) ||
      Boolean(r.window && r.window.trim()) ||
      Boolean(r.input && Object.keys(r.input).length > 0)
    );
  }
  return false;
}

/** Hydrate a string or structured schedule (`WorkflowSchedule` / `ScheduledJobConfig.schedule`) into `WorkflowScheduleModel`. */
export function scheduleApiToModel(raw: unknown, enabledFallback = true): WorkflowScheduleModel {
  if (typeof raw === "string") {
    const expr = raw.trim() || "every 5m";
    const mode: "interval" | "cron" = isIntervalExpression(expr) ? "interval" : "cron";
    return {
      enabled: enabledFallback,
      mode,
      expression: expr,
    };
  }

  if (isPlainObject(raw)) {
    const enabled = typeof raw.enabled === "boolean" ? raw.enabled : enabledFallback;
    const catchUp = raw.catch_up === true ? true : undefined;
    const network = normalizeScheduleNetworkList(raw.network ?? raw.networks);
    const baseInput =
      isPlainObject(raw.input) && Object.keys(raw.input).length > 0
        ? (JSON.parse(JSON.stringify(raw.input)) as Record<string, unknown>)
        : undefined;

    if (Array.isArray(raw.rules) && raw.rules.length > 0) {
      const rules: ScheduleRuleModel[] = raw.rules
        .filter((item): item is Record<string, unknown> => isPlainObject(item))
        .map((r) => {
          const everyStr = typeof r.every === "string" ? r.every.trim() : "";
          const cronStr = typeof r.cron === "string" ? r.cron.trim() : "";
          const exprStr = typeof r.expression === "string" ? r.expression.trim() : "";
          const expr = everyStr || cronStr || exprStr || "every 5m";
          const mode: "interval" | "cron" = cronStr
            ? "cron"
            : everyStr
              ? "interval"
              : isIntervalExpression(expr)
                ? "interval"
                : "cron";
          const days = Array.isArray(r.days)
            ? r.days
                .filter((d): d is string => typeof d === "string")
                .map((d) => d.trim())
                .filter(Boolean)
            : [];
          const windowStr = typeof r.window === "string" ? r.window.trim() : "";
          const ruleInput =
            isPlainObject(r.input) && Object.keys(r.input).length > 0
              ? (JSON.parse(JSON.stringify(r.input)) as Record<string, unknown>)
              : undefined;
          return {
            mode,
            expression: expr,
            days,
            window: windowStr,
            input: ruleInput,
          };
        });

      if (rules.length > 0) {
        const primary = rules[0];
        const multi =
          rules.length > 1 ||
          primary.days.length > 0 ||
          Boolean(primary.window) ||
          Boolean(primary.input);
        return {
          enabled,
          catchUp,
          mode: primary.mode,
          expression: primary.expression,
          input: baseInput,
          network,
          rules: multi ? rules : undefined,
        };
      }
    }

    const everyStr = typeof raw.every === "string" ? raw.every.trim() : "";
    const cronStr = typeof raw.cron === "string" ? raw.cron.trim() : "";
    const exprStr = typeof raw.expression === "string" ? raw.expression.trim() : "";
    const expr = everyStr || cronStr || exprStr || "every 5m";
    const mode: "interval" | "cron" = cronStr
      ? "cron"
      : everyStr
        ? "interval"
        : isIntervalExpression(expr)
          ? "interval"
          : "cron";
    return {
      enabled,
      catchUp,
      mode,
      expression: expr,
      input: baseInput,
      network,
    };
  }

  return {
    enabled: enabledFallback,
    mode: "interval",
    expression: "every 5m",
  };
}

/**
 * Convert `WorkflowScheduleModel` into canonical `WorkflowScheduleInput` JSON
 * accepted by `POST /api/v1/schedules/preview` and `ScheduledJobConfig.schedule`.
 */
export function scheduleModelToApiSpec(
  model: WorkflowScheduleModel,
  opts?: { includeEnabled?: boolean; includeInput?: boolean },
): ScheduleApiSpec {
  const includeEnabled = opts?.includeEnabled ?? true;
  const includeInput = opts?.includeInput ?? true;
  const hasBaseInput =
    includeInput && Boolean(model.input && Object.keys(model.input).length > 0);
  const networks = normalizeScheduleNetworkList(model.network);
  const networkVal = networks
    ? networks.length === 1
      ? networks[0]
      : networks
    : undefined;

  if (isMultiRuleSchedule(model)) {
    const apiRules = (model.rules ?? []).map((r) => {
      const expr = r.expression.trim();
      const isInterval = r.mode === "interval" || isIntervalExpression(expr);
      const days = r.days.map((d) => d.trim()).filter(Boolean);
      const win = r.window.trim();
      const ruleObj: {
        days?: string[];
        window?: string;
        every?: string;
        cron?: string;
        input?: Record<string, unknown>;
      } = {};
      if (days.length > 0) ruleObj.days = days;
      if (win) ruleObj.window = win;
      if (isInterval) {
        ruleObj.every = expr;
      } else {
        ruleObj.cron = expr;
      }
      if (includeInput && r.input && Object.keys(r.input).length > 0) {
        ruleObj.input = r.input;
      }
      return ruleObj;
    });

    const out: {
      enabled?: boolean;
      catch_up?: boolean;
      input?: Record<string, unknown>;
      network?: string | string[];
      rules: typeof apiRules;
    } = { rules: apiRules };
    if (includeEnabled) out.enabled = model.enabled;
    if (model.catchUp) out.catch_up = true;
    if (networkVal !== undefined) out.network = networkVal;
    if (hasBaseInput && model.input) out.input = model.input;
    return out;
  }

  const expr = (model.expression || model.rules?.[0]?.expression || "").trim();
  if (
    (!includeEnabled || model.enabled) &&
    !model.catchUp &&
    !hasBaseInput &&
    networkVal === undefined
  ) {
    return expr;
  }

  const isInterval = model.mode === "interval" || isIntervalExpression(expr);
  const out: {
    enabled?: boolean;
    catch_up?: boolean;
    every?: string;
    cron?: string;
    input?: Record<string, unknown>;
    network?: string | string[];
  } = {};
  if (isInterval) {
    out.every = expr;
  } else {
    out.cron = expr;
  }
  if (includeEnabled) out.enabled = model.enabled;
  if (model.catchUp) out.catch_up = true;
  if (networkVal !== undefined) out.network = networkVal;
  if (hasBaseInput && model.input) out.input = model.input;
  return out;
}
