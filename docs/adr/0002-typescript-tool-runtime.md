# ADR-0002: Dual-Layer TypeScript Tool Runtime

## Status
Accepted (2026-12-02)

## Context
Marklet's Studio UI runs on NSH (compiled into QuickJS bytecode at build time without filesystem or subprocess access), while workflow orchestration and tool execution run in Rust (`marklet-core`) identically across `marklet-cli`, `marklet-daemon`, and `marklet-native`. Users need ergonomic TypeScript tooling for both zero-IO data transforms and host CLI/filesystem integrations without breaking tri-runtime parity.

## Decision
1. **Unified Modeling in `tools.yaml`**: Add `ToolType::Ts` (`type: ts`) with `runtime: sandbox | host` (default `sandbox`), mutually exclusive `script` (`.ts` file path) or `code` (inline source), and optional `env:` mappings (`host` only). All `ts` tools inherit JSON Schema parameter validation, `Approval Gate`, `timeout_ms`, `max_output_chars`, and LLM tool calling.
2. **Uniform Authoring Contract**: Both runtimes execute `export default async function (input, ctx)`, passing schema-validated JSON `input` directly and treating the returned value as structured output (`output_json`). Logs go to `stderr` / `ctx.log` without polluting structured return JSON.
3. **Hybrid Execution**:
   - **Sandbox Runtime (`runtime: sandbox`)**: Strips TypeScript syntax in-process (`ts_strip.rs`), rejects non-type external `import`s, and executes inside embedded `quickjs-jit` (`0.14.2`, matching NSH's QuickJS version) with a 64 MiB memory cap, hard deadline interrupt handler, zero FS/network/process APIs, and built-in `ctx.hash("sha1" | "sha256", text)` + `ctx.log(...)`.
   - **Host Runtime (`runtime: host`)**: Auto-detects `bun` first, then `node` (`>= 22.6`), overridable via `MARKLET_TS_RUNTIME`, using a temporary ESM bootstrapper (`boot.mjs`) that writes `{ input, ctx }` via stdin and parses `__MARKLET_TS_RESULT__:` from stdout. Clears inherited env down to safe OS basics plus `env:` templates resolved via `SecretResolver`, redacting outputs via `SecretRedactor`.

## Alternatives Considered
- **Reuse NSH UI QuickJS engine**: Rejected because UI bytecode does not expose host OS APIs and would couple `marklet-core` CLI/daemon to GUI lifecycle.
- **Separate `.md` inline script step (`type: script`)**: Rejected to avoid diverging validation/LLM tool-calling semantics when `tools.yaml` already provides schemas and `Approval Gate`.
- **CLI argv/stdout-only contract for `host`**: Rejected so scripts can switch between `sandbox` and `host` cleanly with zero CLI parsing boilerplate.

## Consequences
- Pure data transforms run in milliseconds with zero external runtime dependency.
- Host scripts work seamlessly on both `bun` and modern `node` when using standard `node:*` APIs and `fetch`.
- `sandbox` type stripping covers standard erasable TypeScript syntax (`import type`, `interface`, `type`, generics, parameter/variable/return annotations, `as`, `satisfies`, `export default`) and explicitly tells users when syntax or `import` requires `runtime: host`.
