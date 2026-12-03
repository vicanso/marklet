# Phase 7: Knowledge Base Connections, Hybrid Retrieval & Citation Verification

## 1. Goal & Linked ADRs

Implement `kind: knowledge` **Connections** with local incremental indexing, CJK-capable hybrid retrieval (BM25 + optional vector fusion), file-backed `upsert`/`delete` document writes, engine-verified **Citations** (`citations: required | optional`), and a `"Data Q&A assistant"` (`"数据答疑助手"`) starter wizard.

- Prerequisites: Phase 5 (Connections, Sources) and Phase 6 (`meta.empty`)
- Linked ADRs / Docs: [ADR-0009](../adr/0009-connections-brokered-capability-layer.md), [CONTEXT.md](../../CONTEXT.md), [DESIGN.md](../../DESIGN.md)

---

## 2. Current Behavior

- **Reserved `knowledge` kind only**: Phase 5 reserves `kind: knowledge` in `config/connections.yaml`, with no document ingestion, text chunking, BM25/vector index, or search/write **Connection Tools**.
- **No embedding model distinction**: `ModelConfigEntry` (`crates/marklet-core/src/config/models.rs`) assumes all configured models are chat-completion models and has no `kind: chat | embedding` field or embedding request adapter (`crates/marklet-core/src/llm/`).
- **No Citation verification**: `StepDefinition` has no `citations:` setting; LLM outputs are unverified for `[S<n>]` **Source** attribution (`steps.<id>.meta.citations` does not exist).
- **No Q&A wizard**: `BUILTIN_WORKFLOW_TEMPLATES` (`src/lib/workflowTemplates.ts`) and `starter.rs` (`crates/marklet-core/src/store/starter.rs`) provide no guided data/knowledge Q&A generator.

---

## 3. Target Syntax

Embedding model entry (`config/models.yaml`):
```yaml
default: qwen-plus
models:
  qwen-plus:
    kind: chat                     # chat (default) | embedding
    provider: openai_compatible
    api_key: "env:DASHSCOPE_API_KEY"
    model_id: "qwen-plus"
  embed-small:
    kind: embedding
    provider: openai_compatible
    api_key: "env:DASHSCOPE_API_KEY"
    model_id: "text-embedding-v3"
```

Knowledge Base Connection (`config/connections.yaml`):
```yaml
connections:
  - name: docs
    kind: knowledge
    description: "Product policies, FAQ, and runbooks"
    access: read                   # read (default) | read_write (enables upsert/delete)
    require_approval_writes: true
    sources:
      - path: ./knowledge
        include: ["**/*.md", "**/*.markdown", "**/*.txt", "**/*.pdf"]
    ingest_dir: ./knowledge/_ingested   # defaults to <first source path>/_ingested
    embedding_model: embed-small        # optional; omit for BM25-only
    chunk:
      max_chars: 1200
      overlap_chars: 150
```

Workflow step with verified **Citations** (`examples/data-qa-workspace/workflows/policy_qa.md`):
```yaml
steps:
  - id: answer
    type: llm
    tools: [docs.search]
    citations: required            # required | optional (omitted = off)
    retry:
      max_attempts: 2
      backoff: "0s"
    on_error: fallback
```

---

## 4. Semantics

### 4.1 Embedding Models (`config/models.yaml`)

1. `ModelConfigEntry` and `ModelConfig` add `#[serde(default)] pub kind: ModelKind` (`Chat` default, or `Embedding`).
2. `models.default` must reference a `chat` model (referencing an `embedding` model as workspace default emits `INVALID_DEFAULT_MODEL_KIND` Error). Likewise, an `llm` step's `model:` referencing an `embedding` model emits `INVALID_STEP_MODEL_KIND` (Error).
3. `llm` provider layer adds an embedding call path supporting configured HTTP providers plus deterministic mock vectors in `Mock` provider tests.

### 4.2 Knowledge Base Configuration & Indexing

1. **Configuration validation**:
   - `sources` must be non-empty, with each entry having a valid workspace-relative/local directory path and valid include globs (`INVALID_KNOWLEDGE_SOURCE` Error).
   - `ingest_dir` defaults to `<first_source_path>/_ingested` and must stay inside or alongside workspace paths cleanly (`INVALID_KNOWLEDGE_SOURCE`).
   - `embedding_model`, if set, must exist in `models.yaml` and have `kind: embedding` (otherwise `UNKNOWN_EMBEDDING_MODEL` Error).
   - `chunk`: `max_chars` (default `1200`, bounds `200..=8000`) and `overlap_chars` (default `150`, must be `< max_chars`; invalid → `INVALID_KNOWLEDGE_SOURCE`).
2. **Storage & Incremental Indexing**:
   - Index artifacts live under `<marklet_home>/indexes/<workspace_id>/<connection_name>/`, keeping workspace repositories clean.
   - Track per-file `sha256` content hash. Only new, modified (hash changed), or deleted files are re-chunked/re-embedded/removed on reindex.
   - **Triggers for indexing**: workspace load in daemon, file-watcher events on `sources[].path` (`2s` debounce), manual UI/API `"Reindex"`, and immediately after `upsert` / `delete`.
   - Supported document types: `.md` / `.markdown` (parse YAML frontmatter `title`, `doc_id`, `source_url`, `updated_at` if present), `.txt`, and `.pdf` (text extraction via Rust PDF extractor). Files whose text extraction fails are skipped without crashing indexing and listed in `index_status.failures`.
   - `IndexStatus`: `{ state: "idle" | "indexing" | "error", doc_count, chunk_count, last_indexed_at, failures: [{ path, error }] }`.
3. **Hybrid Retrieval**:
   - **BM25**: Always enabled and **must tokenize CJK text properly** (at minimum CJK character bigram tokenization alongside ASCII word tokens, so Chinese queries match Chinese documents reliably without whitespace).
   - **Vector recall**: Enabled automatically when `embedding_model` is configured; scores chunks via cosine similarity over stored embedding vectors.
   - **Fusion**: When both BM25 and vector recall run, combine top candidates (`max(top_k * 4, 20)` from each leg) via Reciprocal Rank Fusion (`score = sum(1.0 / (60 + rank))` with `k = 60`).
4. **File-Backed Writes (Single Source of Truth)**:
   - Available only when `access: read_write` (otherwise `connection_read_only`).
   - `<c>.upsert { doc_id, title, content, source_url? }` sanitizes `doc_id` (`^[a-zA-Z0-9_-]{1,96}$`), writes `<ingest_dir>/<doc_id>.md` with YAML frontmatter (`doc_id`, `title`, `source_url`, `updated_at`), and synchronously updates the index before returning `{ doc_id, path, chunks_indexed }`.
   - `<c>.delete { doc_id }` deletes `<ingest_dir>/<doc_id>.md` and removes its chunks from the index.
   - Both write operations default to `require_approval = connection.require_approval_writes` (`true`) and count as side-effecting in Phase 4 tests.

### 4.3 Connection Tools & TS `KnowledgeConn`

1. **`<c>.search { query, top_k?, path_prefix? }`**:
   - `top_k` defaults to `5`, clamped to `1..=20`.
   - Returns `{ hits: [{ source_id, doc_id, path, title, chunk_id, score, updated_at, snippet }], total_hits }`.
   - Registers **one `Source` per returned hit** (`kind: "knowledge"`, `connection`, `doc_id`, `path`, `chunk_id`, `title`, `snippet`, `score`, `updated_at`, `retrieved_at`).
   - Returning `0` hits sets `steps.<id>.meta.empty = true` per Phase 6 §4.5 rules.
2. **`<c>.upsert` & `<c>.delete`**: Registered only when `access: read_write`.
3. **TypeScript Sandbox `KnowledgeConn`**:
   ```ts
   export interface KnowledgeConn {
     search(
       query: string,
       opts?: { topK?: number; pathPrefix?: string },
     ): Promise<{ hits: Array<{ sourceId: string; docId: string; path: string; title: string; chunkId: string; score: number; updatedAt: string; snippet: string }> }>;
     upsert(doc: { docId: string; title: string; content: string; sourceUrl?: string }): Promise<{ docId: string; path: string; chunksIndexed: number }>;
     delete(docId: string): Promise<{ deleted: boolean }>;
   }
   ```

### 4.4 Verified Citations (`citations: required | optional`)

1. `StepDefinition` adds `citations: Option<CitationMode>` (`required | optional`; valid only on `type: llm`, disallowed on all other step types via `STEP_FIELD_NOT_ALLOWED`).
2. Static warning: setting `citations: required` on an `llm` step that has zero source-producing tools in `tools:` (nor upstream source-producing steps in the workflow) emits Warning `CITATIONS_WITHOUT_SOURCES`.
3. **Prompt Augmentation**: Whenever `citations` is `required` or `optional`, the runner appends a deterministic system instruction informing the LLM of available `[S<n>]` citation marker format (e.g., cite supporting claims inline using `[S1]`, `[S2]` matching retrieved `source_id` values).
4. **Marker Extraction & Verification**:
   - Extract all `[S<digits>]` markers from the step output: for plain text, scan `output_text`; for `output_schema` JSON outputs, recursively scan every JSON string field value.
   - Verify each cited ID exists in the **current root run's** recorded **Sources** (`sources` produced by this step, prior steps, or child sub-workflows in the same root run).
   - Rules:
     - `citations: required` with zero `[S<n>]` markers → step error `citation_missing: step \`{id}\` requires at least one [S<n>] source citation`.
     - `citations: required` or `optional` referencing an unknown ID → step error `citation_unknown_source: cited source \`{id}\` was not retrieved in this run`.
   - Both errors are step-level failures, cleanly routable via `retry` and `on_error`.
5. **Trace & Template Exposure**:
   - Store resolved citations on `StepExecutionRecord` (`citations: Vec<CitationRecord>`) and `steps.<id>.meta.citations` (`[{ id: "S1", source: { ... } }]`).

---

## 5. Static Validation

| Code | Severity | Condition | Message |
| --- | --- | --- | --- |
| `UNKNOWN_EMBEDDING_MODEL` | Error | `knowledge` connection `embedding_model` is missing from `models.yaml` or has `kind != embedding` | `Knowledge connection \`{conn}\` references unknown or non-embedding model \`{model}\`` |
| `INVALID_KNOWLEDGE_SOURCE` | Error | `knowledge` connection has empty `sources`, bad directory/glob, or invalid `chunk` bounds | `Knowledge connection \`{conn}\` source configuration is invalid: {reason}` |
| `INVALID_DEFAULT_MODEL_KIND` | Error | `models.yaml` `default` points to an `embedding` model | `Workspace default model \`{model}\` must have \`kind: chat\`, not \`embedding\`` |
| `INVALID_STEP_MODEL_KIND` | Error | Workflow or `llm` step specifies an `embedding` model | `Workflow/step model \`{model}\` must have \`kind: chat\`, not \`embedding\`` |
| `CITATIONS_WITHOUT_SOURCES` | Warning | `llm` step declares `citations: required` with no source-producing tools or upstream source-producing steps | `Step \`{step}\` sets \`citations: required\` but neither declares source-producing tools nor follows a source-producing step` |
| `STEP_FIELD_NOT_ALLOWED` | Error | Reused from Phase 0: `citations` set on a non-`llm` step | `Field \`citations\` is not allowed on \`type: {step_type}\` steps` |

---

## 6. Runtime & Trace Changes

- **`StepExecutionRecord`** (`crates/marklet-core/src/engine/events.rs`) & **`run_steps` table**: add `citations` (`citations_json` column via `ensure_column`) storing validated `{ id, source }` pairs plus any invalid marker flags for UI display.
- **`SourceRecord`**: add `knowledge` variant `{ doc_id, path, chunk_id, title, snippet, score, updated_at }`.
- **`RunContext.step_meta`**: populate `steps.<id>.meta.citations` and extend `meta.empty` to cover `<c>.search` zero-hit calls.
- **Runtime error codes**: `citation_missing`, `citation_unknown_source`, `invalid_doc_id`.

---

## 7. API / CLI Changes

- **Daemon HTTP API** (`crates/marklet-daemon/src/routes.rs`):
  - `GET /api/v1/workspaces/{id}/connections/{name}/index-status`
  - `POST /api/v1/workspaces/{id}/connections/{name}/reindex`
  - `POST /api/v1/workspaces/{id}/connections/{name}/search-preview` (body `{ query, top_k? }`)
  - `POST /api/v1/workspaces/{id}/connections/{name}/documents` (upsert document into `read_write` knowledge connection)
  - `DELETE /api/v1/workspaces/{id}/connections/{name}/documents/{doc_id}`
- **CLI** (`crates/marklet-cli/src/main.rs`):
  - Add `marklet index [--connection <name>] [--workspace <path>]` to trigger/inspect indexing offline or via daemon.

---

## 8. UI Changes

| Surface | Element | Tier | Details |
| --- | --- | --- | --- |
| `ToolsMcpPage.tsx` / `ConnectionEditorDialog.tsx` | Knowledge status, `"Reindex"`, & Try-Search box | **Basic** | Display `doc_count`, `chunk_count`, `last_indexed_at`, extraction `failures`, `"Reindex"` button, and live search preview showing matched snippets & scores |
| `LlmStepSection.tsx` | `citations` selector (`off` / `optional` / `required`) | **Advanced** | Included inside `AdvancedSection` (counts toward `"N configured"` badge) |
| `RunExecutionView.tsx` | Interactive `[S1]` Citation chips | **Basic** | Render `[S<n>]` badges inline/below output linking to a Source drawer/popover (snippet, doc path, SQL, or file); highlight invalid/missing citations in red (`colors.danger`) |
| `WorkflowDialogs.tsx` & `workflowTemplates.ts` | `"Data Q&A assistant"` (`"数据答疑助手"`) wizard | **Basic** | Guided modal step: pick connection(s) → select SQL tables and/or Knowledge Base → generate runnable Workflow (`builtin.now` + `<c>.describe` → `<c>.query` → `builtin.render_table`, and/or `<c>.search`, with `citations: required`, `allowed_actors` placeholder, and `branch` on `meta.empty` → fallback); also registered as starter template |

---

## 9. Migration

- Existing `models.yaml` files omit `kind` and default cleanly to `kind: chat`.
- Existing workflows without `citations` run unchanged with citation checking off.

---

## 10. Acceptance Tests

| Test | Location | Setup | Expected |
| --- | --- | --- | --- |
| Chinese BM25 search without embedding model | `crates/marklet-core/tests/engine_tests.rs` | `knowledge` connection over Chinese Markdown docs, no `embedding_model`, query `"退款几天到账"` | Returns matching Chinese doc chunk with positive BM25 score and `Source` |
| Hybrid BM25 + mocked embedding RRF fusion | `crates/marklet-core/tests/engine_tests.rs` | `knowledge` connection with mocked `embedding` model returning distinct semantic rank order | Combined hits re-ranked via RRF (`k=60`) |
| Incremental reindex via sha256 | `crates/marklet-core/tests/engine_tests.rs` | Index 3 files, modify 1, reindex | Only the changed file's hash/chunks are re-processed |
| File-backed `upsert` & `delete` | `crates/marklet-core/tests/engine_tests.rs` | Call `docs.upsert` on `read_write` connection → search → `docs.delete` → search | Creates `<ingest_dir>/<doc_id>.md`, immediately searchable, removed after delete |
| Citation `required` / `optional` verification | `crates/marklet-core/tests/engine_tests.rs` | Output missing `[S1]`, output citing `[S99]`, and valid `[S1]` (plus structured JSON output) | Missing → `citation_missing`; unknown → `citation_unknown_source`; valid populates `meta.citations` |
| `meta.empty` on zero knowledge hits | `crates/marklet-core/tests/engine_tests.rs` | `<c>.search` returns 0 hits in `llm` step followed by `branch` | `meta.empty == true` triggers fallback route |
| Data Q&A wizard & `policy_qa` validation | `App.test.tsx` + `crates/marklet-cli/tests/cli_tests.rs` | Generate workflow via wizard; run `marklet check` on `examples/data-qa-workspace` | Wizard output passes static checks; `policy_qa` validates cleanly |

---

## 11. Files to Touch

- `Cargo.toml` & `crates/marklet-core/Cargo.toml` (BM25 / PDF text extraction crates, e.g., `tantivy` or custom BM25 + `pdf-extract` / `lopdf`)
- `crates/marklet-core/src/config/`: `models.rs`, `connections.rs`, `workflow/types.rs`, `workflow/validate_steps.rs`
- `crates/marklet-core/src/llm/`: `mod.rs`, `genai_adapter.rs`, `mock.rs` (embedding request API)
- New `crates/marklet-core/src/registry/connections/knowledge.rs`
- `crates/marklet-core/src/engine/`: `events.rs`, `runner/llm_exec.rs`, `runner/llm_tools.rs`, `runner/action_dispatch.rs`
- `crates/marklet-core/src/store/turso/runs_and_steps.rs`, `starter.rs`
- `crates/marklet-daemon/src/routes.rs`, `routes/registry_and_secrets.rs`, `triggers_and_scheduler.rs`
- `crates/marklet-cli/src/main.rs`, `commands.rs`
- `src/store/types.ts`, `src/lib/workflowTemplates.ts`, `src/lib/workflowSerializer.ts`
- `src/components/ConnectionEditorDialog.tsx`, `src/components/workflow-builder/inspector/LlmStepSection.tsx`, `src/components/RunExecutionView.tsx`, `src/pages/workflows/WorkflowDialogs.tsx`
- `examples/data-qa-workspace/` (`knowledge/*.md` Chinese docs, `workflows/policy_qa.md`)
- `App.test.tsx`, `crates/marklet-core/tests/engine_tests.rs`, `crates/marklet-daemon/tests/daemon_tests.rs`

---

## 12. Out of Scope

- OCR over scanned image-only PDFs or remote SaaS Knowledge Base sync connectors (authors sync remote docs via scheduled workflows calling `<c>.upsert`).
- Automatic query rewriting / HyDE / cross-encoder reranking.

---

## 13. Implementer's Choice

- Internal full-text index implementation (`tantivy` with CJK tokenizer vs embedded SQLite/Turso bigram inverted index), provided CJK queries match accurately, indexes persist under `<marklet_home>/indexes/`, and RRF (`k = 60`) fuses BM25 + vector ranks.
- Choice of Rust PDF text-extraction crate, provided corrupt/unreadable PDFs report gracefully into `index_status.failures`.
