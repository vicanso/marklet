# Phase 1: Ease of Use, Progressive Disclosure & Lightweight Tools

## 1. Goal & Linked ADRs

Eliminate newcomer friction so a minimal working **Workflow** or tool requires almost zero boilerplate while keeping advanced capabilities one click away under **Progressive Disclosure**, and add schema inference and output validation for tools.

- Linked ADRs / Docs: [ADR-0007 §4](../adr/0007-merge-scheduled-jobs-into-workflows.md), [DESIGN.md §6](../../DESIGN.md#6-progressive-disclosure)

---

## 2. Current Behavior

- **No workspace default model**: `ModelsYamlFile` (`crates/marklet-core/src/config/models.rs:87-90`) only stores `models: BTreeMap<String, ModelConfigEntry>`. `WorkflowFrontmatter.model` (`crates/marklet-core/src/config/workflow.rs:77`) is required `String`, and `validate_workflow_with_context` (`L589-L598`) always rejects an unregistered `wf.model` with `UNKNOWN_MODEL` even when no `llm` step exists.
- **No single-prompt Workflow**: `parse_workflow_markdown` (`workflow.rs:407-432`) only collects lines under `## <step_id>` headings, and `validate_workflow_with_context` (`L611-L619`) fails with `EMPTY_STEPS` whenever `steps` is empty.
- **Flat inspector/dialog forms**: `WorkflowStepInspector.tsx`, `WorkflowSettingsCard.tsx`, and `ToolEditorDialog.tsx` show all fields flatly. `src/ui/index.tsx` exports `Section` (`L345`) but has no `AdvancedSection` primitive.
- **Branch fallthrough friction**: `BRANCH_FALLTHROUGH_RISK` (`workflow.rs:1009-L1067`) requires `terminal: true` or `next` on the end of a branch chain, which belongs to the Advanced tier in `DESIGN.md §6`, with no Basic `"Then"` picker or UI quick-fix.
- **Heavyweight tool parameters & missing tool `output_schema`**: Omitting `parameters` in `tools.yaml` falls back to `default_parameters_schema()` (`crates/marklet-core/src/config/tools.rs:131-137`, empty properties + `additionalProperties: false`), rejecting all arguments. Neither `ToolConfig` (`tools.rs:33-70`) nor `McpDiscoveredTool` (`crates/marklet-core/src/registry/mcp.rs:30-37, 329-356`) reads or validates `output_schema` / MCP `outputSchema`.

---

## 3. Target Syntax

Workspace `config/models.yaml` with `default`:
```yaml
default: qwen-plus
models:
  qwen-plus:
    provider: openai_compatible
    base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1"
    api_key: "env:DASHSCOPE_API_KEY"
    model_id: "qwen-plus"
```

Single-prompt Workflow (`workflows/quick_note.md`):
```markdown
---
name: quick_note
description: Summarize pasted notes
---

Summarize the following text into three bullet points:
{{input.notes}}
```

Lightweight tool (`config/tools.yaml`) with inferred `parameters` (`{{repo?}}` optional) and `output_schema`:
```yaml
tools:
  - name: git_log
    type: bash
    description: "Inspect recent commits"
    command: "git"
    args: ["log", "-n", "{{limit}}", "{{repo?}}"]
    output_schema:
      type: object
      properties:
        commits: { type: array }
      required: ["commits"]
```

---

## 4. Semantics

### 4.1 Workspace Default Model

1. `ModelsYamlFile` adds optional top-level `default: Option<String>`.
2. `WorkflowFrontmatter.model` changes from `String` to `Option<String>`.
3. Effective model resolution for an `llm` step: `step.model` → `workflow.model` → `models_file.default`.
4. Tool-only workflows (no `llm` steps) require no model at all and skip model resolution checks unless a workflow/step explicitly names a non-existent model.
5. Static checks:
   - If `models.yaml` declares `default: X` and `X` is not a key in `models`, emit `UNKNOWN_DEFAULT_MODEL` (Error).
   - If any `llm` step cannot resolve a model through `step → workflow → default`, emit `NO_MODEL_RESOLVED` (Error) on that step (and/or workflow).

### 4.2 Single-Prompt Workflow

1. YAML frontmatter (`--- ... ---`) remains required (`MISSING_FRONTMATTER` and `UNCLOSED_FRONTMATTER` still apply), and requires only `name`.
2. During parsing (`parse_workflow_markdown`): if `fm.steps` is empty **AND** the body contains zero `## <id>` headings **AND** the trimmed Markdown body is non-empty, synthesize one step:
   - `{ id: "main", step_type: StepType::Llm, terminal: true, ...defaults }`
   - Populate `prompts["main"]` with the trimmed Markdown body.
   - Mark `ParsedWorkflow.is_single_prompt = true` (derived/non-serialized metadata flag).
3. If `fm.steps` is empty AND the body either contains `##` headings or is empty/whitespace-only, retain `EMPTY_STEPS` (Error).
4. Input inference (`infer_input_fields`): when `input_schema` is absent, continues to scan placeholders via `extract_input_fields_from_str`, automatically surfacing `{{input.notes}}` in forms/dialogs for single-prompt Workflows.
5. **Convert to multi-step** (UI / serializer action): materializes `steps: [{ id: main, type: llm, terminal: true }]` in frontmatter and wraps the body under `## main`, yielding a standard multi-step Markdown file with identical execution semantics.

### 4.3 Progressive Disclosure (`AdvancedSection`)

1. Add `AdvancedSection` in `src/ui/` (all feature components import exclusively from `src/ui/` per `DESIGN.md §3`):
   - Props: `title?: string`, `configuredCount: number`, `defaultExpanded?: boolean`, `testID?: string`, `children: JSX.Element`.
   - Header displays `"Advanced · {N} configured"` / `"高级 · 已配置 {N} 项"` when `configuredCount > 0`, or `"Advanced"` / `"高级"` when `0`.
2. **Open-state lifecycle**:
   - Initial state when selecting a step, workflow, or tool = `configuredCount > 0`.
   - Manual expand/collapse toggles persist for the duration the same entity remains selected (switching to another step/tool resets to that entity's `configuredCount > 0`).
3. **Default-detection helpers**: add pure helpers in `src/components/workflow-builder/helpers.ts` — one per surface (`countStepAdvancedConfig`, `countWorkflowAdvancedConfig`, `countToolAdvancedConfig`) — returning the exact count of non-default fields in that surface's Advanced tier.
4. **Tier placement**: strictly follow the tier table in [DESIGN.md §6](../../DESIGN.md#6-progressive-disclosure). Safety-critical options (`require_approval`) stay in Basic and are never included inside `AdvancedSection`.

### 4.4 Branch Case `"Then"` Control & Quick Fixes

1. In `WorkflowStepInspector.tsx` for `type: branch`, every case row in the Basic tier renders a `"Then"` selector (`"End run"` vs `"Continue to <step>"`).
2. **Chain resolution algorithm** (mirroring `BRANCH_FALLTHROUGH_RISK` at `workflow.rs:1013-L1066`): starting at the case's target step id, follow linear `cursor + 1` fallthrough until reaching a step that already has `terminal: true`, `next`, `type: branch`, `type: end`, or the end of `steps`.
   - Selecting `"End run"` sets `terminal: true` and removes `next` on that chain-ending step.
   - Selecting `"Continue to <X>"` sets `next: X` and removes `terminal` on that chain-ending step.
3. **Shared-chain warning**: if two or more branch cases resolve to the same chain-ending step, show a subtle inline note next to `"Then"` stating that updating `"Then"` updates the shared tail step for all referencing cases.
4. **Diagnostic Quick Fixes** (UI-side, keyed by `WorkflowDiagnostic.code`):
   - `BRANCH_FALLTHROUGH_RISK`: button `"Set terminal on <step>"` or dropdown `"Set next…"` right on the diagnostic banner.
   - `NO_MODEL_RESOLVED`: button `"Open model settings"` navigating to `Settings > Models`.

### 4.5 Tool Parameter Inference

1. When a tool in `config/tools.yaml` omits `parameters` (i.e., YAML key absent, distinct from explicitly setting `parameters: { type: object }`):
   - For `type: bash`: scan `args` strings for `{{name}}` and `{{name?}}`.
   - For `type: http`: scan `url`, all values in `headers`, and all string leaves recursively inside `body` for `{{name}}` and `{{name?}}`.
   - Synthesize JSON Schema `{ "type": "object", "properties": { "<name>": { "type": "string" } ... }, "required": [<non-optional names>], "additionalProperties": false }`. Note: if the same placeholder appears both with and without `?`, treat it as required.
   - For `type: ts`: omitting `parameters` defaults to `{ "type": "object" }` (accepts arbitrary JSON object).
2. When `parameters` **is** explicitly provided: use it verbatim with **no merging** against inferred placeholders. Validate placeholders against declared top-level `properties`; any `{{name}}` missing from `parameters.properties` emits static warning `PLACEHOLDER_NOT_IN_PARAMETERS`.

### 4.6 Tool `output_schema` & MCP `outputSchema` Import

1. `ToolConfig` adds optional `output_schema: Option<Value>`, validated with `jsonschema::validator_for`.
2. `McpDiscoveredTool` reads optional `"outputSchema"` from MCP `tools/list` responses and attaches it to `UnifiedToolInfo.output_schema`. If a user configures an explicit override or local tool `output_schema`, the explicit value wins.
3. **Runtime validation**:
   - **In a `tool` step**: if `output_schema` is present, parse tool output as JSON and validate against `output_schema`. Failure is a retryable step-level failure with code `tool_output_schema_violation` (subject to `retry` and `on_error`).
   - **Inside an `llm` tool-calling loop**: validation failure returns `"ERROR: tool_output_schema_violation: <details>"` as the `role: "tool"` content so the LLM can self-correct or adapt, consistent with existing tool error handling.
4. **Static field checking**: templates referencing `steps.<tool_step>.output.<field>` validate `<field>` against the tool's `output_schema.properties` (for Case Map `tool` steps, check every candidate tool that declares `output_schema`). Missing fields emit warning `UNKNOWN_TOOL_OUTPUT_FIELD`.

---

## 5. Static Validation

| Code | Severity | Condition | Message |
| --- | --- | --- | --- |
| `UNKNOWN_DEFAULT_MODEL` | Error | `models.yaml` `default` names a key absent from `models` | `Workspace default model \`{name}\` is not registered in models.yaml` |
| `NO_MODEL_RESOLVED` | Error | An `llm` step has no `step.model`, no `workflow.model`, and no workspace `default` | `Step \`{id}\` requires a model; set step/workflow \`model\` or workspace default in models.yaml` |
| `EMPTY_STEPS` | Error | `steps` is empty AND (body has `##` headings OR body is blank) | `Workflow must declare at least one step in \`steps\`` |
| `PLACEHOLDER_NOT_IN_PARAMETERS` | Warning | `bash`/`http` tool with explicit `parameters` uses `{{name}}` missing from `parameters.properties` | `Tool \`{tool}\` placeholder \`{name}\` is not declared in explicit \`parameters.properties\`` |
| `INVALID_TOOL_OUTPUT_SCHEMA` | Error | Tool `output_schema` is not a valid JSON Schema | `Tool \`{tool}\` has invalid \`output_schema\`: {err}` |
| `UNKNOWN_TOOL_OUTPUT_FIELD` | Warning | `steps.<tool_step>.output.<field>` is absent from tool's `output_schema.properties` | `Referenced field \`{field}\` is not declared in tool \`{tool}\` output_schema` |

*(Existing `UNKNOWN_MODEL` still fires when `workflow.model` IS specified and absent from `models.yaml`.)*

---

## 6. Runtime & Trace Changes

- `execute_workflow_run` resolves effective `llm` step model as `step.model -> workflow.model -> workspace_default_model` and records it in `StepExecutionRecord.model`.
- Single-prompt Workflows execute identically to an explicit 1-step `llm` workflow (`step_id = "main"`).
- `execute_single_tool` validates JSON output against `UnifiedToolInfo.output_schema` when present, returning `tool_output_schema_violation: ...` on mismatch.

---

## 7. API / CLI Changes

- `GET/PUT /api/v1/workspaces/{id}/models` includes top-level `default: string | null`. Add `POST /api/v1/workspaces/{id}/models/{name}/default` (or include `default` in `PUT` models config) to set the workspace default model.
- `GET /api/v1/workspaces/{id}/tools` (`UnifiedToolInfo`) exposes `output_schema` and inferred `parameters` so the UI displays inferred schemas without duplicating inference logic.
- `marklet check` validates `models.yaml` `default`, tool schemas/placeholders, and single-prompt workflows.

---

## 8. UI Changes

| Surface | Element | Tier | Details |
| --- | --- | --- | --- |
| `SettingsPage.tsx` (Models tab) | `"Set as default"` action & `"Default"` badge | Basic | Updates `models.yaml` `default` |
| `WorkflowsPage.tsx` / `WorkflowVisualBuilder.tsx` | Single-prompt editor view + `"Convert to multi-step"` button | Basic | Minimal name + description + prompt view when `is_single_prompt` |
| `WorkflowSettingsCard.tsx` | `name`, `description`, `input_schema` | **Basic** | Always visible |
| `WorkflowSettingsCard.tsx` | `model`, `output_schema`, `timeout`, `max_*` limits, `token_budget`, `schedule` | **Advanced** | Inside `AdvancedSection` |
| `WorkflowStepInspector.tsx` (`tool`) | `tool`, `args` | **Basic** | Always visible |
| `WorkflowStepInspector.tsx` (`tool`) | Case Map, `foreach`, `checkpoint_key`, `retry`, `timeout`, `on_error` | **Advanced** | Inside `AdvancedSection` |
| `WorkflowStepInspector.tsx` (`llm`) | Prompt body, `output_schema` | **Basic** | Always visible |
| `WorkflowStepInspector.tsx` (`llm`) | `model`, `temperature`, `tools` allow-list, `foreach`, `retry`, `timeout`, `on_error` | **Advanced** | Inside `AdvancedSection` |
| `WorkflowStepInspector.tsx` (`workflow`) | `workflow`, `args` | **Basic** | Always visible |
| `WorkflowStepInspector.tsx` (`workflow`) | Case Map, `foreach`, `checkpoint_key`, `retry`, `timeout`, `on_error` | **Advanced** | Inside `AdvancedSection` |
| `WorkflowStepInspector.tsx` (`branch`) | `on`, `cases`, per-case `"Then"` selector | **Basic** | Always visible; `"Then"` edits chain tail |
| `WorkflowStepInspector.tsx` (Shared) | `id` | **Basic** | Always visible |
| `WorkflowStepInspector.tsx` (Shared) | `next`, `terminal`, `set_state`, `append_context`, `max_visits` / `on_limit` | **Advanced** | Inside `AdvancedSection` |
| `ToolEditorDialog.tsx` | `type`, `name`, `description`, command/URL/script, `require_approval` | **Basic** | `require_approval` never hidden |
| `ToolEditorDialog.tsx` | `timeout_ms`, `max_output_chars`, `cwd`, `env`, full `parameters` schema, `output_schema` | **Advanced** | Shows inferred `parameters` preview when empty |

---

## 9. Migration

- Fully backward-compatible: existing `Workflows` with explicit `model` and `steps` and tools with explicit `parameters` continue working unchanged.
- `WorkflowFrontmatter` deserializes `model: Option<String>`; `src/lib/workflowSerializer.ts` omits `model:` line when empty/unset and preserves single-prompt body-only format when `is_single_prompt`.

---

## 10. Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| Workspace default model resolution & codes | `crates/marklet-core/tests/engine_tests.rs` | (1) `default: mock-smart`, workflow omits `model`; (2) `default: missing`; (3) no default + no workflow model on `llm` vs tool-only workflow | (1) Runs using `mock-smart`; (2) `UNKNOWN_DEFAULT_MODEL`; (3) `NO_MODEL_RESOLVED` on `llm`, tool-only passes |
| Single-prompt workflow execution & conversion | `engine_tests.rs` + `App.test.tsx` | Body-only `.md` with `{{input.topic}}` and only `name` in frontmatter | Executes as step `main`; input field `topic` inferred; `"Convert to multi-step"` emits `steps: [main]` + `## main` |
| `AdvancedSection` auto-expand & count | `App.test.tsx` | Select step with non-default `retry`, then step with all defaults | First step auto-opens `"Advanced · 1 configured"`; second starts collapsed; toggle state persists while same step stays selected |
| Branch `"Then"` writes chain tail | `App.test.tsx` | Branch case targeting step `handle_a` without `terminal` | Selecting `"End run"` sets `terminal: true` on `handle_a`; selecting `"Continue to done"` sets `next: done` |
| Tool parameter inference & optional `?` | `engine_tests.rs` | `bash` args `["--id", "{{id}}", "{{tag?}}"]` without `parameters`; plus explicit `parameters` missing `{{extra}}` | Inferred schema has `required: ["id"]` and optional `tag`; explicit case emits `PLACEHOLDER_NOT_IN_PARAMETERS` |
| Tool `output_schema` in step vs `llm` loop | `engine_tests.rs` | Tool returns `{bad: 1}` failing schema `{required: ["ok"]}` | In `tool` step: fails with `tool_output_schema_violation:` (retried / `on_error`); in `llm` loop: model receives `ERROR: tool_output_schema_violation` |
| MCP `outputSchema` import | `engine_tests.rs` | Connect to built-in `marklet mcp-demo` (or mock MCP response) returning `outputSchema` | `UnifiedToolInfo.output_schema` populated automatically; explicit override wins |

---

## 11. Files to Touch

- `crates/marklet-core/src/config/models.rs`
- `crates/marklet-core/src/config/workflow.rs`
- `crates/marklet-core/src/config/tools.rs`
- `crates/marklet-core/src/registry/mod.rs`
- `crates/marklet-core/src/registry/mcp.rs`
- `crates/marklet-core/src/engine/runner.rs`
- `crates/marklet-core/tests/engine_tests.rs`
- `crates/marklet-daemon/src/routes.rs`
- `src/ui/index.tsx` (or new `src/ui/disclosure.tsx` re-exported from `src/ui/index.tsx`)
- `src/store/types.ts`, `src/store/appStore.ts`
- `src/lib/workflowSerializer.ts`, `src/lib/i18n.ts`
- `src/components/workflow-builder/helpers.ts`
- `src/components/workflow-builder/WorkflowStepInspector.tsx`
- `src/components/workflow-builder/WorkflowSettingsCard.tsx`
- `src/components/ToolEditorDialog.tsx`
- `src/pages/WorkflowsPage.tsx`, `src/pages/SettingsPage.tsx`
- `App.test.tsx`

---

## 12. Out of Scope

- Workflows callable as `llm` tools (`workflows:` field — Phase 2).
- `triggers:` in `WorkflowSettingsCard` (Phase 3).
- `type: input` Human Input Step tier UI (Phase 3).

---

## 13. Implementer's Choice

- Exact styling/animation curve of `AdvancedSection` inside `src/ui/`, as long as it follows `DESIGN.md §1–5` tokens and `motion.ts` reduced-motion rules.
- Whether `ToolConfig.parameters` stores `Option<Value>` internally alongside a computed `effective_parameters()` method so serialization omits `parameters:` when it was inferred rather than authored.
