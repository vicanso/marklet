# ADR-0007: Merge Scheduled Jobs into Workflows; Add Event Triggers

## Status
Accepted (2026-12-02)

## Context
Maintaining standalone **Scheduled Jobs** in `config/schedules.yaml` alongside scheduled **Workflows** duplicated run history, traces, UI, and schedule evaluation, while users faced ambiguity over which to use once `model` became optional. Meanwhile, event-driven automation could only be approximated by polling **Schedules**.

## Decision
1. **Remove Scheduled Jobs**: Eliminate the Scheduled Job concept. A scheduled script is a single-`tool`-step **Workflow** with a **Schedule**. The UI keeps a `"New scheduled script"` quick-create flow that generates both the **Workflow** and tool definition; existing `jobs:` entries in `config/schedules.yaml` are auto-migrated on workspace load (backup kept as `config/schedules.yaml.bak`, also available as `marklet migrate-jobs`), and `marklet check` warns while `jobs:` remains.
2. **Keep Managed Services Separate**: **Managed Services** stay in `config/schedules.yaml` because they are long-running supervised processes rather than run-to-completion executions.
3. **Add Event Triggers (`triggers:`)**: **Workflows** gain `triggers:` supporting `webhook` (daemon endpoint `/hooks/<workflow>`, secret required, request body mapped onto `input_schema`) and `file_watch` (glob path + debounce, supplying `{path, event}` input). **Trigger** (event-driven) and **Schedule** (time-driven) are separate concepts converging on the same run entry, where inputs validate against `input_schema` and skipped or failed events are recorded in traces. The daemon binds locally only; external network exposure (tunnels) stays outside Marklet.
4. **Optional Workflow `model`**: `models.yaml` adds a workspace `default` model (resolved as step → workflow → workspace default), making `model` optional in **Workflow** frontmatter so tool-only **Workflows** need no model configuration.

## Alternatives Considered
- **Keep Scheduled Jobs separate and document when to use each**: Rejected because maintaining two execution models fragments run history, **Token Budgets**, UI surfaces, and **Triggers**.

## Consequences
- Every run flows through a single **Workflow** record, trace, **Token Budget**, and **Approval Gate** pipeline; ADR-0003 is partially superseded where it references Scheduled Jobs.
- Implementation spec: [docs/specs/phase-1-ease-of-use.md](../specs/phase-1-ease-of-use.md) (default model) and [docs/specs/phase-3-triggers-and-human-input.md](../specs/phase-3-triggers-and-human-input.md)
