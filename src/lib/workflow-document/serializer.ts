import type {
  ParsedWorkflow,
  StepDefinition,
  TriggerConfig,
  WorkflowTokenBudget,
} from "../../store/types";
import {
  isIntervalExpression,
  isMultiRuleSchedule,
  normalizeScheduleNetworkList,
  scheduleApiToModel,
  type WorkflowScheduleModel,
} from "./schedule";
import type { ErroredFrontmatterField, WorkflowDocument } from "./schemaAndVars";
import {
  formatYamlScalar,
  serializeStringMapYaml,
  serializeYamlKeyValue,
} from "./yamlFormat";

const TOP_LEVEL_KEY_RE = /^(?:[A-Za-z0-9_.][A-Za-z0-9_.-]*|"[^"]+"|'[^']+')\s*:/;

/**
 * Extract raw top-level YAML blocks from workflow frontmatter for fields whose
 * typed values were nulled by domain validation errors (`timeout`, `schedule`,
 * `token_budget`, `conversation`), so Visual edits never silently wipe them.
 */
function extractFrontmatterTopLevelBlock(
  rawMarkdown: string,
  targetKey: ErroredFrontmatterField,
): string | null {
  const lines = rawMarkdown.replace(/\r\n/g, "\n").replace(/\r/g, "\n").split("\n");
  if (lines[0]?.trim() !== "---") return null;
  const fmEndIdx = lines.findIndex((l, idx) => idx > 0 && l.trim() === "---");
  if (fmEndIdx === -1) return null;

  const fmLines = lines.slice(1, fmEndIdx);
  const targetRe = new RegExp(`^(?:["']?)${targetKey}(?:["']?)\\s*:(.*)$`);

  for (let i = 0; i < fmLines.length; i += 1) {
    const line = fmLines[i];
    if (line.startsWith(" ") || line.startsWith("\t")) continue;
    const match = targetRe.exec(line);
    if (!match) continue;

    let end = i + 1;
    while (end < fmLines.length) {
      const cur = fmLines[end];
      if (!cur.startsWith(" ") && !cur.startsWith("\t")) {
        const trimmed = cur.trim();
        if (trimmed !== "" && !trimmed.startsWith("#") && TOP_LEVEL_KEY_RE.test(cur)) {
          break;
        }
      }
      end += 1;
    }

    while (end > i + 1) {
      const tail = fmLines[end - 1];
      const trimmed = tail.trim();
      if (
        trimmed === "" ||
        (!tail.startsWith(" ") && !tail.startsWith("\t") && trimmed.startsWith("#"))
      ) {
        end -= 1;
      } else {
        break;
      }
    }

    const blockLines = fmLines.slice(i, end);
    const inlineVal = match[1].trim();
    const isExplicitNullScalar =
      blockLines.length === 1 &&
      (inlineVal === "" ||
        inlineVal.startsWith("#") ||
        inlineVal === "null" ||
        inlineVal === "~");
    if (isExplicitNullScalar) return null;

    return blockLines.join("\n");
  }

  return null;
}

/** Fallback parser for `## <step_id>` sections from raw Markdown body. */
export function extractPromptsFromMarkdown(rawMarkdown: string): Record<string, string> {
  const normalized = rawMarkdown.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const lines = normalized.split("\n");
  let bodyStart = 0;
  if (lines[0]?.trim() === "---") {
    const endIdx = lines.findIndex((l, idx) => idx > 0 && l.trim() === "---");
    if (endIdx !== -1) bodyStart = endIdx + 1;
  }

  const prompts: Record<string, string> = {};
  const headingRe = /^##\s+([A-Za-z0-9_.-]+)\s*$/;
  let currentId: string | null = null;
  let buf: string[] = [];

  for (let i = bodyStart; i < lines.length; i += 1) {
    const line = lines[i];
    const match = headingRe.exec(line);
    if (match) {
      if (currentId !== null) {
        prompts[currentId] = buf.join("\n").trim();
      }
      currentId = match[1];
      buf = [];
    } else if (currentId !== null) {
      buf.push(line);
    }
  }
  if (currentId !== null) {
    prompts[currentId] = buf.join("\n").trim();
  }
  return prompts;
}

/** Convert daemon `ParsedWorkflow` (+ optional raw markdown fallback) into a `WorkflowDocument`. */
export function fromParsedWorkflow(
  parsed: ParsedWorkflow,
  rawMarkdown?: string,
): WorkflowDocument {
  const prompts: Record<string, string> = {};
  if (parsed.prompts && typeof parsed.prompts === "object") {
    for (const [stepId, section] of Object.entries(parsed.prompts)) {
      if (section && typeof section.template === "string") {
        prompts[stepId] = section.template;
      }
    }
  } else if (rawMarkdown) {
    Object.assign(prompts, extractPromptsFromMarkdown(rawMarkdown));
  }

  let schedule: WorkflowScheduleModel | null = null;
  if (
    parsed.schedule &&
    (parsed.schedule.expression ||
      (Array.isArray(parsed.schedule.rules) && parsed.schedule.rules.length > 0))
  ) {
    schedule = scheduleApiToModel(parsed.schedule, parsed.schedule.enabled !== false);
  }

  let tokenBudget: WorkflowTokenBudget | null = null;
  if (parsed.token_budget) {
    tokenBudget = {
      enabled: parsed.token_budget.enabled !== false,
      window: (parsed.token_budget.window || "1h").trim() || "1h",
      max_tokens:
        typeof parsed.token_budget.max_tokens === "number" && parsed.token_budget.max_tokens > 0
          ? parsed.token_budget.max_tokens
          : null,
      max_run_tokens:
        typeof parsed.token_budget.max_run_tokens === "number" &&
        parsed.token_budget.max_run_tokens > 0
          ? parsed.token_budget.max_run_tokens
          : null,
    };
  }

  const inputSchema =
    parsed.input_schema &&
    typeof parsed.input_schema === "object" &&
    !Array.isArray(parsed.input_schema)
      ? (JSON.parse(JSON.stringify(parsed.input_schema)) as Record<string, unknown>)
      : null;

  const outputSchema =
    parsed.output_schema &&
    typeof parsed.output_schema === "object" &&
    !Array.isArray(parsed.output_schema)
      ? (JSON.parse(JSON.stringify(parsed.output_schema)) as Record<string, unknown>)
      : null;

  const steps: StepDefinition[] = (parsed.steps ?? []).map((st) => {
    const isAction = st.type !== "branch" && st.type !== "end";
    return {
      id: st.id,
      ...(st.title && st.title.trim() ? { title: st.title } : {}),
      type: st.type,
      tool: st.tool ?? undefined,
      workflow: st.workflow ?? undefined,
      actor:
        st.type === "workflow" && st.actor && (st.actor.id || st.actor.display_name)
          ? {
              id: st.actor.id ?? "",
              ...(st.actor.display_name ? { display_name: st.actor.display_name } : {}),
            }
          : undefined,
      conversation:
        st.type === "workflow" && st.conversation?.key?.trim()
          ? { key: st.conversation.key.trim() }
          : undefined,
      foreach: isAction ? (st.foreach ?? undefined) : undefined,
      item_var: isAction ? (st.item_var ?? undefined) : undefined,
      concurrency:
        isAction && typeof st.concurrency === "number" ? st.concurrency : undefined,
      parallel: isAction ? (st.parallel ?? undefined) : undefined,
      checkpoint_key: isAction ? (st.checkpoint_key ?? undefined) : undefined,
      retry: isAction && st.retry ? JSON.parse(JSON.stringify(st.retry)) : undefined,
      timeout: isAction ? (st.timeout ?? undefined) : undefined,
      on_error: isAction ? (st.on_error ?? undefined) : undefined,
      args: st.args ? (JSON.parse(JSON.stringify(st.args)) as Record<string, unknown>) : undefined,
      model: st.model ?? undefined,
      temperature: typeof st.temperature === "number" ? st.temperature : undefined,
      citations:
        st.type === "llm" && (st.citations === "required" || st.citations === "optional")
          ? st.citations
          : undefined,
      tools: Array.isArray(st.tools) ? [...st.tools] : undefined,
      workflows: Array.isArray(st.workflows) && st.workflows.length > 0 ? [...st.workflows] : undefined,
      images:
        st.type === "llm" && Array.isArray(st.images) && st.images.length > 0
          ? [...st.images]
          : st.type === "llm" &&
              parsed.is_single_prompt &&
              Array.isArray(parsed.frontmatter_images) &&
              parsed.frontmatter_images.length > 0
            ? [...parsed.frontmatter_images]
            : undefined,
      output_schema:
        st.output_schema !== undefined && st.output_schema !== null
          ? JSON.parse(JSON.stringify(st.output_schema))
          : undefined,
      form_schema:
        st.type === "input" && st.form_schema !== undefined && st.form_schema !== null
          ? JSON.parse(JSON.stringify(st.form_schema))
          : undefined,
      on: st.on ?? undefined,
      cases: st.cases ? { ...st.cases } : undefined,
      rules:
        st.type === "branch" && Array.isArray(st.rules) && st.rules.length > 0
          ? st.rules.map((r) => ({ when: String(r.when ?? ""), to: String(r.to ?? "") }))
          : undefined,
      default: st.type === "branch" ? (st.default ?? undefined) : undefined,
      transform: isAction ? (st.transform ?? undefined) : undefined,
      next: isAction ? (st.next ?? undefined) : undefined,
      max_visits: typeof st.max_visits === "number" ? st.max_visits : undefined,
      on_limit: st.on_limit ?? undefined,
      set_state: st.set_state
        ? (JSON.parse(JSON.stringify(st.set_state)) as Record<string, unknown>)
        : undefined,
      terminal: isAction ? Boolean(st.terminal) : false,
      append_context: isAction ? Boolean(st.append_context) : false,
    };
  });

  const sourceMarkdown = rawMarkdown ?? parsed.raw_markdown ?? "";
  const preservedBlocks: Partial<Record<ErroredFrontmatterField, string>> = {};
  if (sourceMarkdown) {
    if (!(parsed.timeout && parsed.timeout.trim())) {
      const rawTimeout = extractFrontmatterTopLevelBlock(sourceMarkdown, "timeout");
      if (rawTimeout) preservedBlocks.timeout = rawTimeout;
    }
    if (!schedule) {
      const rawSchedule = extractFrontmatterTopLevelBlock(sourceMarkdown, "schedule");
      if (rawSchedule) preservedBlocks.schedule = rawSchedule;
    }
    if (!tokenBudget) {
      const rawBudget = extractFrontmatterTopLevelBlock(sourceMarkdown, "token_budget");
      if (rawBudget) preservedBlocks.token_budget = rawBudget;
    }
    if (!parsed.conversation) {
      const rawConv = extractFrontmatterTopLevelBlock(sourceMarkdown, "conversation");
      if (rawConv) preservedBlocks.conversation = rawConv;
    }
  }

  return {
    name: parsed.name ?? "",
    ...(parsed.title && parsed.title.trim() ? { title: parsed.title } : {}),
    description: parsed.description ?? "",
    model: parsed.model ?? "",
    ...(parsed.published ? { published: true } : {}),
    is_single_prompt: Boolean(parsed.is_single_prompt),
    max_tool_steps: typeof parsed.max_tool_steps === "number" ? parsed.max_tool_steps : 5,
    max_workflow_steps:
      typeof parsed.max_workflow_steps === "number" ? parsed.max_workflow_steps : 50,
    max_depth: typeof parsed.max_depth === "number" ? parsed.max_depth : undefined,
    max_context_chars:
      typeof parsed.max_context_chars === "number" ? parsed.max_context_chars : undefined,
    timeout: parsed.timeout ?? undefined,
    schedule,
    token_budget: tokenBudget,
    triggers: Array.isArray(parsed.triggers)
      ? (JSON.parse(JSON.stringify(parsed.triggers)) as TriggerConfig[])
      : [],
    allowed_actors: Array.isArray(parsed.allowed_actors) ? [...parsed.allowed_actors] : [],
    conversation: parsed.conversation
      ? {
          max_turns: parsed.conversation.max_turns ?? 10,
          ttl: parsed.conversation.ttl ?? "24h",
          max_chars: parsed.conversation.max_chars ?? 8000,
          ...(typeof parsed.conversation.compact === "boolean"
            ? { compact: parsed.conversation.compact }
            : {}),
        }
      : null,
    input_schema: inputSchema,
    output_schema: outputSchema,
    ...(Object.keys(preservedBlocks).length > 0
      ? { preserved_frontmatter_blocks: preservedBlocks }
      : {}),
    steps,
    prompts,
  };
}

function serializeInlineOrListYaml(fieldName: string, items: string[] | undefined): string[] {
  if (!Array.isArray(items) || items.length === 0) return [];
  const inline = `[${items.map((x) => JSON.stringify(x)).join(", ")}]`;
  if (inline.length <= 72) {
    return [`    ${fieldName}: ${inline}`];
  }
  return [`    ${fieldName}:`, ...items.map((x) => `      - ${formatYamlScalar(x)}`)];
}

function appendScheduleNetworkLines(lines: string[], networks: string[] | undefined) {
  const clean = normalizeScheduleNetworkList(networks);
  if (!clean) return;
  if (clean.length === 1) {
    lines.push(`  network: ${formatYamlScalar(clean[0])}`);
  } else {
    lines.push("  network:");
    for (const net of clean) {
      lines.push(`    - ${formatYamlScalar(net)}`);
    }
  }
}

function serializeScheduleFrontmatter(schedule: WorkflowScheduleModel): string[] {
  const lines: string[] = [];
  const hasBaseInput = schedule.input !== undefined && Object.keys(schedule.input).length > 0;
  const hasNetworks = Boolean(normalizeScheduleNetworkList(schedule.network));
  const hasCatchUp = schedule.catchUp === true;

  if (isMultiRuleSchedule(schedule)) {
    const validRules = (schedule.rules ?? []).filter((r) => r.expression.trim().length > 0);
    if (validRules.length === 0) return lines;
    lines.push("schedule:");
    lines.push(`  enabled: ${schedule.enabled ? "true" : "false"}`);
    if (hasCatchUp) {
      lines.push("  catch_up: true");
    }
    appendScheduleNetworkLines(lines, schedule.network);
    if (hasBaseInput && schedule.input) {
      lines.push(...serializeYamlKeyValue("  ", 2, "input", schedule.input));
    }
    lines.push("  rules:");
    for (const rule of validRules) {
      const days = rule.days.map((d) => d.trim()).filter(Boolean);
      const win = rule.window.trim();
      const expr = rule.expression.trim();
      const isInterval = rule.mode === "interval" || isIntervalExpression(expr);
      const ruleEntries: Array<[string, unknown]> = [];
      if (days.length > 0) ruleEntries.push(["days", days]);
      if (win) ruleEntries.push(["window", win]);
      ruleEntries.push([isInterval ? "every" : "cron", expr]);
      if (rule.input && Object.keys(rule.input).length > 0) {
        ruleEntries.push(["input", rule.input]);
      }
      ruleEntries.forEach(([k, v], entryIdx) => {
        const prefix = entryIdx === 0 ? "    - " : "      ";
        if (k === "window" || k === "every" || k === "cron") {
          lines.push(`${prefix}${k}: ${JSON.stringify(String(v))}`);
        } else {
          lines.push(...serializeYamlKeyValue(prefix, 6, k, v));
        }
      });
    }
    return lines;
  }

  if (!schedule.expression.trim()) return lines;
  const expr = schedule.expression.trim();
  if (schedule.enabled && !hasBaseInput && !hasNetworks && !hasCatchUp) {
    lines.push(`schedule: ${JSON.stringify(expr)}`);
    return lines;
  }

  lines.push("schedule:");
  const isInterval = schedule.mode === "interval" || isIntervalExpression(expr);
  lines.push(isInterval ? `  every: ${JSON.stringify(expr)}` : `  cron: ${JSON.stringify(expr)}`);
  lines.push(`  enabled: ${schedule.enabled ? "true" : "false"}`);
  if (hasCatchUp) {
    lines.push("  catch_up: true");
  }
  appendScheduleNetworkLines(lines, schedule.network);
  if (hasBaseInput && schedule.input) {
    lines.push(...serializeYamlKeyValue("  ", 2, "input", schedule.input));
  }
  return lines;
}

function serializeStepYaml(step: StepDefinition): string[] {
  const lines: string[] = [`  - id: ${formatYamlScalar(step.id)}`];
  if (step.title && step.title.trim()) {
    lines.push(`    title: ${formatYamlScalar(step.title.trim())}`);
  }
  lines.push(`    type: ${step.type}`);
  const isAction = step.type !== "branch" && step.type !== "end";

  if (step.type === "tool") {
    if (step.tool && step.tool.trim()) {
      lines.push(`    tool: ${formatYamlScalar(step.tool.trim())}`);
    } else {
      if (step.on !== undefined && step.on !== null && step.on.trim()) {
        lines.push(`    on: ${JSON.stringify(step.on)}`);
      }
      if (step.cases && Object.keys(step.cases).length > 0) {
        lines.push(...serializeStringMapYaml("cases", step.cases));
      }
    }
    const args = step.args ?? {};
    lines.push(
      ...(Object.keys(args).length === 0
        ? ["    args: {}"]
        : serializeYamlKeyValue("    ", 4, "args", args)),
    );
  } else if (step.type === "llm") {
    if (step.model && step.model.trim()) {
      lines.push(`    model: ${formatYamlScalar(step.model.trim())}`);
    }
    if (typeof step.temperature === "number" && Number.isFinite(step.temperature)) {
      lines.push(`    temperature: ${step.temperature}`);
    }
    lines.push(...serializeInlineOrListYaml("tools", step.tools));
    lines.push(...serializeInlineOrListYaml("workflows", step.workflows));
    lines.push(...serializeInlineOrListYaml("images", step.images));
    if (step.citations === "required" || step.citations === "optional") {
      lines.push(`    citations: ${step.citations}`);
    }
    if (step.output_schema && typeof step.output_schema === "object") {
      lines.push(...serializeYamlKeyValue("    ", 4, "output_schema", step.output_schema));
    }
  } else if (step.type === "branch") {
    if (Array.isArray(step.rules) && step.rules.length > 0) {
      lines.push("    rules:");
      for (const rule of step.rules) {
        lines.push(`      - when: ${JSON.stringify(String(rule.when ?? ""))}`);
        lines.push(`        to: ${formatYamlScalar(String(rule.to ?? "").trim())}`);
      }
      if (step.default && step.default.trim()) {
        lines.push(`    default: ${formatYamlScalar(step.default.trim())}`);
      }
    } else {
      if (step.on !== undefined && step.on !== null) {
        lines.push(`    on: ${JSON.stringify(step.on)}`);
      }
      lines.push(...serializeStringMapYaml("cases", step.cases));
    }
  } else if (step.type === "workflow") {
    if (step.workflow && step.workflow.trim()) {
      lines.push(`    workflow: ${formatYamlScalar(step.workflow.trim())}`);
    } else {
      if (step.on !== undefined && step.on !== null && step.on.trim()) {
        lines.push(`    on: ${JSON.stringify(step.on)}`);
      }
      if (step.cases && Object.keys(step.cases).length > 0) {
        lines.push(...serializeStringMapYaml("cases", step.cases));
      }
    }
    if (step.actor && (step.actor.id?.trim() || step.actor.display_name?.trim())) {
      lines.push("    actor:");
      lines.push(`      id: ${formatYamlScalar((step.actor.id ?? "").trim())}`);
      if (step.actor.display_name && step.actor.display_name.trim()) {
        lines.push(`      display_name: ${formatYamlScalar(step.actor.display_name.trim())}`);
      }
    }
    if (step.type === "workflow" && step.conversation?.key?.trim()) {
      lines.push("    conversation:");
      lines.push(`      key: ${formatYamlScalar(step.conversation.key.trim())}`);
    }
    const args = step.args ?? {};
    if (Object.keys(args).length > 0) {
      lines.push(...serializeYamlKeyValue("    ", 4, "args", args));
    }
  } else if (step.type === "input") {
    if (step.form_schema && typeof step.form_schema === "object") {
      lines.push(...serializeYamlKeyValue("    ", 4, "form_schema", step.form_schema));
    }
  }

  if (isAction) {
    if (step.type !== "input") {
      if (step.foreach && step.foreach.trim()) {
        lines.push(`    foreach: ${JSON.stringify(step.foreach.trim())}`);
      }
      if (step.item_var && step.item_var.trim() && step.item_var.trim() !== "item") {
        lines.push(`    item_var: ${formatYamlScalar(step.item_var.trim())}`);
      }
      if (
        typeof step.concurrency === "number" &&
        Number.isFinite(step.concurrency) &&
        step.concurrency !== 1
      ) {
        lines.push(`    concurrency: ${Math.round(step.concurrency)}`);
      }
      if (step.parallel && step.parallel.trim()) {
        lines.push(`    parallel: ${formatYamlScalar(step.parallel.trim())}`);
      }
      if (step.checkpoint_key && step.checkpoint_key.trim()) {
        lines.push(`    checkpoint_key: ${JSON.stringify(step.checkpoint_key.trim())}`);
      }
      if (typeof step.retry === "number") {
        lines.push(`    retry: ${Math.round(step.retry)}`);
      } else if (step.retry && typeof step.retry === "object") {
        lines.push("    retry:");
        lines.push(`      max_attempts: ${Math.round(step.retry.max_attempts)}`);
        if (
          step.retry.backoff &&
          step.retry.backoff.trim() &&
          step.retry.backoff.trim() !== "1s"
        ) {
          lines.push(`      backoff: ${formatYamlScalar(step.retry.backoff.trim())}`);
        }
      }
    }
    if (step.timeout && step.timeout.trim()) {
      lines.push(`    timeout: ${formatYamlScalar(step.timeout.trim())}`);
    }
    if (step.on_error && step.on_error.trim()) {
      lines.push(`    on_error: ${formatYamlScalar(step.on_error.trim())}`);
    }
  }

  if (typeof step.max_visits === "number" && step.max_visits >= 1) {
    lines.push(`    max_visits: ${Math.round(step.max_visits)}`);
  }
  if (step.on_limit && step.on_limit.trim()) {
    lines.push(`    on_limit: ${formatYamlScalar(step.on_limit.trim())}`);
  }
  if (step.set_state && Object.keys(step.set_state).length > 0) {
    lines.push(...serializeYamlKeyValue("    ", 4, "set_state", step.set_state));
  }
  if (isAction && step.transform && step.transform.trim()) {
    lines.push(...serializeYamlKeyValue("    ", 4, "transform", step.transform));
  }

  if (isAction) {
    if (step.append_context) lines.push("    append_context: true");
    if (step.terminal) lines.push("    terminal: true");
    if (step.next && step.next.trim()) {
      lines.push(`    next: ${formatYamlScalar(step.next.trim())}`);
    }
  }
  return lines;
}

/** Losslessly serialize a `WorkflowDocument` into canonical Marklet Workflow Markdown. */
export function toWorkflowMarkdown(doc: WorkflowDocument): string {
  const fm: string[] = ["---"];

  fm.push(`name: ${formatYamlScalar(doc.name.trim() || "untitled_workflow")}`);

  if (doc.title && doc.title.trim()) {
    fm.push(`title: ${formatYamlScalar(doc.title.trim())}`);
  }

  if (doc.description.trim()) {
    fm.push(`description: ${formatYamlScalar(doc.description.trim())}`);
  }

  if (doc.model.trim()) {
    fm.push(`model: ${formatYamlScalar(doc.model.trim())}`);
  }
  if (doc.published) {
    fm.push("published: true");
  }

  const allowedActors = Array.isArray(doc.allowed_actors)
    ? doc.allowed_actors.map((a) => a.trim()).filter(Boolean)
    : [];
  if (allowedActors.length > 0) {
    fm.push(...serializeYamlKeyValue("", 0, "allowed_actors", allowedActors));
  }
  if (doc.conversation) {
    fm.push("conversation:");
    if (typeof doc.conversation.max_turns === "number") {
      fm.push(`  max_turns: ${Math.round(doc.conversation.max_turns)}`);
    }
    if (doc.conversation.ttl?.trim()) {
      fm.push(`  ttl: ${formatYamlScalar(doc.conversation.ttl.trim())}`);
    }
    if (typeof doc.conversation.max_chars === "number") {
      fm.push(`  max_chars: ${Math.round(doc.conversation.max_chars)}`);
    }
    if (doc.conversation.compact === false) {
      fm.push("  compact: false");
    }
  } else if (doc.preserved_frontmatter_blocks?.conversation) {
    fm.push(...doc.preserved_frontmatter_blocks.conversation.split("\n"));
  }

  const maxToolSteps = Math.max(1, Math.round(doc.max_tool_steps || 5));
  if (!doc.is_single_prompt || maxToolSteps !== 5) {
    fm.push(`max_tool_steps: ${maxToolSteps}`);
  }

  const maxWorkflowSteps = Math.max(1, Math.round(doc.max_workflow_steps || 50));
  if (maxWorkflowSteps !== 50) {
    fm.push(`max_workflow_steps: ${maxWorkflowSteps}`);
  }

  if (typeof doc.max_depth === "number" && doc.max_depth !== 6) {
    fm.push(`max_depth: ${Math.max(1, Math.round(doc.max_depth))}`);
  }
  if (typeof doc.max_context_chars === "number" && doc.max_context_chars !== 32000) {
    fm.push(`max_context_chars: ${Math.max(1000, Math.round(doc.max_context_chars))}`);
  }
  if (doc.timeout && doc.timeout.trim().length > 0) {
    fm.push(`timeout: ${formatYamlScalar(doc.timeout.trim())}`);
  } else if (doc.preserved_frontmatter_blocks?.timeout) {
    fm.push(...doc.preserved_frontmatter_blocks.timeout.split("\n"));
  }

  if (doc.schedule) {
    fm.push(...serializeScheduleFrontmatter(doc.schedule));
  } else if (doc.preserved_frontmatter_blocks?.schedule) {
    fm.push(...doc.preserved_frontmatter_blocks.schedule.split("\n"));
  }

  if (doc.token_budget) {
    const maxWin =
      typeof doc.token_budget.max_tokens === "number" && doc.token_budget.max_tokens > 0
        ? Math.round(doc.token_budget.max_tokens)
        : null;
    const maxRun =
      typeof doc.token_budget.max_run_tokens === "number" && doc.token_budget.max_run_tokens > 0
        ? Math.round(doc.token_budget.max_run_tokens)
        : null;
    if (maxWin !== null || maxRun !== null) {
      fm.push("token_budget:");
      fm.push(`  enabled: ${doc.token_budget.enabled !== false ? "true" : "false"}`);
      const winExpr = (doc.token_budget.window || "1h").trim() || "1h";
      fm.push(`  window: ${formatYamlScalar(winExpr)}`);
      if (maxWin !== null) fm.push(`  max_tokens: ${maxWin}`);
      if (maxRun !== null) fm.push(`  max_run_tokens: ${maxRun}`);
    } else if (doc.token_budget.enabled === false) {
      fm.push("token_budget:");
      fm.push("  enabled: false");
    }
  } else if (doc.preserved_frontmatter_blocks?.token_budget) {
    fm.push(...doc.preserved_frontmatter_blocks.token_budget.split("\n"));
  }

  if (Array.isArray(doc.triggers) && doc.triggers.length > 0) {
    const cleanedTriggers = doc.triggers.map((trig) => {
      const obj: Record<string, unknown> = { type: trig.type };
      if (trig.id && trig.id.trim()) obj.id = trig.id.trim();
      if (trig.enabled === false) obj.enabled = false;
      if (trig.type === "webhook" && trig.secret && trig.secret.trim()) {
        obj.secret = trig.secret.trim();
      }
      if (
        trig.type === "webhook" &&
        trig.actor &&
        (trig.actor.id?.trim() || trig.actor.display_name?.trim())
      ) {
        const actorObj: Record<string, unknown> = {
          id: (trig.actor.id ?? "").trim(),
        };
        if (trig.actor.display_name && trig.actor.display_name.trim()) {
          actorObj.display_name = trig.actor.display_name.trim();
        }
        obj.actor = actorObj;
      }
      if (trig.type === "webhook" && trig.conversation?.key?.trim()) {
        obj.conversation = { key: trig.conversation.key.trim() };
      }
      if (trig.type === "file_watch") {
        obj.paths = Array.isArray(trig.paths)
          ? trig.paths.map((p) => p.trim()).filter(Boolean)
          : [];
        if (Array.isArray(trig.events) && trig.events.length > 0) {
          obj.events = trig.events.map((e) => e.trim()).filter(Boolean);
        }
        if (trig.debounce && trig.debounce.trim()) {
          obj.debounce = trig.debounce.trim();
        }
      }
      if (trig.input && typeof trig.input === "object" && Object.keys(trig.input).length > 0) {
        obj.input = trig.input;
      }
      return obj;
    });
    fm.push(...serializeYamlKeyValue("", 0, "triggers", cleanedTriggers));
  }

  if (doc.input_schema && Object.keys(doc.input_schema).length > 0) {
    fm.push(...serializeYamlKeyValue("", 0, "input_schema", doc.input_schema));
  }
  if (doc.output_schema && Object.keys(doc.output_schema).length > 0) {
    fm.push(...serializeYamlKeyValue("", 0, "output_schema", doc.output_schema));
  }

  if (doc.is_single_prompt) {
    const singleImages = Array.isArray(doc.steps[0]?.images)
      ? doc.steps[0].images.map((x) => x.trim()).filter(Boolean)
      : [];
    if (singleImages.length > 0) {
      fm.push(...serializeYamlKeyValue("", 0, "images", singleImages));
    }
  } else {
    if (doc.steps.length === 0) {
      fm.push("steps: []");
    } else {
      fm.push("steps:");
      doc.steps.forEach((step, idx) => {
        if (idx > 0) fm.push("");
        fm.push(...serializeStepYaml(step));
      });
    }
  }

  fm.push("---");

  if (doc.is_single_prompt) {
    const rawBody = (doc.prompts.main ?? Object.values(doc.prompts)[0] ?? "").trim();
    if (!rawBody) return `${fm.join("\n")}\n`;
    return `${fm.join("\n")}\n\n${rawBody}\n`;
  }

  // Emit `## <step_id>` prompt sections in step order for all prompt-capable steps,
  // plus preserve any remaining non-empty prompt sections to keep serialization lossless.
  const bodyBlocks: string[] = [];
  const emitted = new Set<string>();

  for (const step of doc.steps) {
    if (step.type !== "llm" && step.type !== "end" && step.type !== "input") continue;
    const body = (doc.prompts[step.id] ?? "").trim();
    if ((step.type === "end" || step.type === "input") && !body) continue;
    emitted.add(step.id);
    bodyBlocks.push(`## ${step.id}\n${body}`);
  }

  for (const [stepId, body] of Object.entries(doc.prompts)) {
    if (emitted.has(stepId)) continue;
    if (body.trim()) {
      bodyBlocks.push(`## ${stepId}\n${body.trim()}`);
    }
  }

  if (bodyBlocks.length === 0) {
    return `${fm.join("\n")}\n`;
  }
  return `${fm.join("\n")}\n\n${bodyBlocks.join("\n\n")}\n`;
}

/** Materialize a single-prompt Workflow into standard multi-step `steps: [main]` + `## main` form. */
export function convertToMultiStepDoc(doc: WorkflowDocument): WorkflowDocument {
  const promptBody = doc.prompts.main ?? Object.values(doc.prompts)[0] ?? "";
  return {
    ...doc,
    is_single_prompt: false,
    steps:
      doc.steps.length > 0
        ? doc.steps
        : [{ id: "main", type: "llm", terminal: true }],
    prompts: {
      ...doc.prompts,
      main: promptBody,
    },
  };
}

function upsertFrontmatterScalar(
  rawMarkdown: string,
  key: string,
  value: string,
  insertAfterKey?: string,
): string {
  const lines = rawMarkdown.replace(/\r\n/g, "\n").split("\n");
  if (lines[0]?.trim() !== "---") return rawMarkdown;
  const endIdx = lines.findIndex((l, idx) => idx > 0 && l.trim() === "---");
  if (endIdx === -1) return rawMarkdown;

  const keyRe = new RegExp(`^${key}\\s*:`);
  const existingIdx = lines.findIndex((l, idx) => idx > 0 && idx < endIdx && keyRe.test(l));
  const nextLine = `${key}: ${formatYamlScalar(value)}`;
  if (existingIdx !== -1) {
    lines[existingIdx] = nextLine;
  } else {
    let insertAt = 1;
    if (insertAfterKey) {
      const afterRe = new RegExp(`^${insertAfterKey}\\s*:`);
      const afterIdx = lines.findIndex((l, idx) => idx > 0 && idx < endIdx && afterRe.test(l));
      insertAt = afterIdx !== -1 ? afterIdx + 1 : Math.min(2, endIdx);
    }
    lines.splice(insertAt, 0, nextLine);
  }
  return lines.join("\n");
}

/** Minimal fallback when `ParsedWorkflow` is null/unparseable: scalar `name`/`title`/`model` frontmatter override. */
export function applyScalarDraftIdentity(
  rawMarkdown: string,
  overrides: { name?: string; title?: string; model?: string },
): string {
  let out = rawMarkdown;
  if (overrides.name?.trim()) {
    out = upsertFrontmatterScalar(out, "name", overrides.name.trim());
  }
  if (overrides.title?.trim()) {
    out = upsertFrontmatterScalar(out, "title", overrides.title.trim(), "name");
  }
  if (overrides.model?.trim()) {
    out = upsertFrontmatterScalar(out, "model", overrides.model.trim(), "name");
  }
  return out;
}
