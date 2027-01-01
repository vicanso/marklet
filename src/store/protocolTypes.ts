import type { PreferencesFilePayload } from "../lib/preferences";

export type RunStatus =
  | "queued"
  | "running"
  | "waiting_approval"
  | "waiting_input"
  | "completed"
  | "failed"
  | "rejected"
  | "cancelled";
export type ApprovalStatus = "pending" | "approved" | "rejected" | "expired";
export type DiagnosticSeverity = "error" | "warning" | "info";

export interface TokenUsage {
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  cached_prompt_tokens?: number;
  reasoning_tokens?: number;
  estimated?: boolean;
}

export interface WorkspaceRecord {
  id: string;
  name: string;
  path: string;
  created_at: string;
}

export interface DaemonHealth {
  status: string;
  version: string;
  pid: number;
  uptime_secs: number;
  uptime_ms?: number;
  url?: string | null;
  workspaces_count: number;
  active_runs: number;
  pending_approvals: number;
  mcp_connected: number;
  mcp_total: number;
}

export interface DaemonBootstrapPayload {
  daemonUrl: string;
  markletHome?: string;
  env?: string;
  storageNamespace?: string;
  mode: "in_process" | "external";
  health: DaemonHealth;
  workspaces: WorkspaceRecord[];
  pendingApprovals: ApprovalRequestRecord[];
  pendingHumanInputs?: HumanInputRequestRecord[];
  preferences?: Partial<PreferencesFilePayload>;
  preferencesExists?: boolean;
  preferencesPath?: string;
}

export type ActorKind = "user" | "system";

export interface Actor {
  kind: ActorKind | string;
  id: string;
  display_name?: string | null;
  groups?: string[];
}

export interface ActorMappingConfig {
  id: string;
  display_name?: string | null;
}

export interface ActorsConfigDiagnostic {
  severity: DiagnosticSeverity;
  code: string;
  message: string;
  group?: string | null;
}

export interface ActorsConfig {
  groups: Record<string, string[]>;
}

export interface ActorsOverviewResponse {
  groups: Record<string, string[]>;
  raw_yaml: string;
  diagnostics: ActorsConfigDiagnostic[];
}

export interface ToolCallTrace {
  call_id: string;
  tool_name: string;
  arguments: unknown;
  original_args?: unknown;
  edited?: boolean;
  output_summary: string;
  status: string;
  latency_ms: number;
  require_approval: boolean;
  child_trace_id?: string | null;
  sources?: SourceRecord[];
  executed_sql?: string | null;
  limit_applied?: boolean | null;
  row_count?: number | null;
  result_preview?: unknown;
}

export interface BranchDecision {
  on_value: string;
  matched_case: string;
  target_step_id: string;
}

export interface ApprovalRequestRecord {
  approval_id: string;
  trace_id: string;
  session_id: string;
  workspace_id: string;
  workflow_name: string;
  step_id: string;
  tool_name: string;
  arguments: unknown;
  edited_args?: unknown;
  status: ApprovalStatus;
  reason?: string | null;
  decided_by?: string | null;
  created_at: string;
  decided_at?: string | null;
  expires_at: string;
  definition_changed?: boolean;
  workspace_name?: string | null;
  workflow_title?: string | null;
  actor?: Actor | null;
  origin?: RunOrigin | null;
}

export interface HumanInputRequestRecord {
  request_id: string;
  trace_id: string;
  session_id: string;
  workspace_id: string;
  workflow_name: string;
  step_id: string;
  form_schema: unknown;
  prompt?: string | null;
  expires_at: string;
  created_at: string;
  definition_changed?: boolean;
  workspace_name?: string | null;
  workflow_title?: string | null;
  actor?: Actor | null;
  origin?: RunOrigin | null;
}

export type CitationMode = "required" | "optional";

export interface CitationRecord {
  id: string;
  source: SourceRecord;
  valid: boolean;
}

export interface StepExecutionRecord {
  id: number;
  trace_id: string;
  step_index: number;
  step_id: string;
  step_type: string;
  status: RunStatus;
  model?: string | null;
  input_summary: string;
  output_text: string;
  output_json?: unknown;
  tool_calls: ToolCallTrace[];
  citations?: CitationRecord[];
  branch_decision?: BranchDecision | null;
  token_usage: TokenUsage;
  reasoning_text?: string | null;
  attempts?: number;
  latency_ms: number;
  error?: string | null;
  started_at: string;
  finished_at?: string | null;
  parallel_group?: string | null;
}

export interface RunOrigin {
  kind:
    | "manual"
    | "debug"
    | "schedule"
    | "webhook"
    | "file_watch"
    | "api"
    | "workflow_call"
    | "eval"
    | string;
  trigger_id?: string | null;
  catch_up?: boolean;
}

export interface RunRecoveryEvent {
  recovered_at: string;
  step_id: string;
  step_index: number;
  previous_status: string;
  reason: string;
}

export interface RunRecord {
  trace_id: string;
  session_id: string;
  workspace_id: string;
  workspace_name: string;
  workflow_name: string;
  source: string;
  origin?: RunOrigin | null;
  actor?: Actor | null;
  parent_trace_id?: string | null;
  conversation_key?: string | null;
  conversation_owner?: string | null;
  status: RunStatus;
  input_json: unknown;
  final_output?: string | null;
  error?: string | null;
  total_tokens: TokenUsage;
  latency_ms: number;
  started_at: string;
  finished_at?: string | null;
  recovery_events?: RunRecoveryEvent[];
}

export interface SessionSummary {
  session_id: string;
  latest_trace_id: string;
  workspace_id: string;
  workspace_name: string;
  workflow_name: string;
  source: string;
  origin?: RunOrigin | null;
  status: RunStatus;
  run_count: number;
  pending_approvals: number;
  input_preview: string;
  output_preview: string;
  total_tokens: TokenUsage;
  latency_ms: number;
  started_at: string;
  updated_at: string;
}

export interface SessionListQuery {
  workspaceId?: string;
  workflow?: string;
  status?: string;
  source?: string;
  origin?: string;
  includeDebug?: boolean;
  topLevel?: boolean;
  hideEmpty?: boolean;
  since?: string | null;
  catchUp?: boolean;
  q?: string;
  limit?: number;
}

export interface StartRunParams {
  workspaceId: string;
  workflowName: string;
  input: Record<string, unknown>;
  sessionId?: string;
  source?: string;
  origin?: RunOrigin;
  actor?: Actor;
  conversation?: { key: string };
}

export interface RunDetail {
  run: RunRecord;
  steps: StepExecutionRecord[];
  approvals: ApprovalRequestRecord[];
  pending_human_inputs?: HumanInputRequestRecord[];
  sibling_runs: RunRecord[];
  child_runs?: RunRecord[];
  definition_changed?: boolean;
}

export interface InferredInputField {
  name: string;
  title: string;
  field_type: string;
  required: boolean;
  description?: string | null;
  default_value?: unknown;
  enum_values: string[];
  format?: string | null;
  secret?: boolean;
}

export interface PromptSection {
  step_id: string;
  line: number;
  template: string;
}

export interface ScheduleRule {
  expression: string;
  every?: string | null;
  cron?: string | null;
  days?: string[];
  window?: string | null;
  input?: Record<string, unknown> | null;
}

export interface ScheduleFirePreview {
  fire_at: string;
  rule_index: number;
  rule_label: string;
}

export interface SchedulePreviewResult {
  ok: boolean;
  active_rule_index?: number | null;
  active_rule_label?: string | null;
  in_silent_window: boolean;
  upcoming_runs: ScheduleFirePreview[];
  error?: string;
}

export type ScheduleInputSpec =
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

export interface WorkflowSchedule {
  expression: string;
  enabled: boolean;
  catch_up?: boolean;
  input?: Record<string, unknown>;
  rules?: ScheduleRule[];
  network?: string[];
}

export interface WorkflowTokenBudget {
  enabled: boolean;
  window: string;
  window_secs?: number;
  max_tokens?: number | null;
  max_run_tokens?: number | null;
}

export interface TokenBudgetStatus {
  enabled: boolean;
  window: string;
  window_secs: number;
  used_tokens: number;
  max_tokens?: number | null;
  remaining_tokens?: number | null;
  max_run_tokens?: number | null;
  utilization_pct?: number | null;
  exceeded: boolean;
  resets_at?: string | null;
  inherited?: boolean;
}

export interface StepRetryPolicy {
  max_attempts: number;
  backoff?: string;
}

export interface BranchRule {
  when: string;
  to: string;
}

export interface StepDefinition {
  id: string;
  title?: string | null;
  type: "tool" | "llm" | "branch" | "workflow" | "input" | "end";
  tool?: string | null;
  workflow?: string | null;
  actor?: ActorMappingConfig | null;
  conversation?: ConversationKeyConfig | null;
  foreach?: string | null;
  item_var?: string | null;
  concurrency?: number | null;
  parallel?: string | null;
  checkpoint_key?: string | null;
  retry?: number | StepRetryPolicy | null;
  timeout?: string | null;
  on_error?: string | null;
  args?: Record<string, unknown>;
  model?: string | null;
  tools?: string[];
  workflows?: string[];
  images?: string[];
  output_schema?: unknown;
  form_schema?: unknown;
  on?: string | null;
  cases?: Record<string, string>;
  rules?: BranchRule[];
  default?: string | null;
  transform?: string | null;
  next?: string | null;
  max_visits?: number | null;
  on_limit?: string | null;
  set_state?: Record<string, unknown>;
  terminal?: boolean;
  append_context?: boolean;
  temperature?: number | null;
  citations?: CitationMode | null;
}

export interface ScheduleSummary {
  expression: string;
  enabled: boolean;
  catch_up?: boolean;
  network?: string[];
}

export interface TriggerConfig {
  type: "webhook" | "file_watch" | string;
  id?: string | null;
  enabled?: boolean;
  secret?: string | null;
  paths?: string[];
  events?: string[];
  debounce?: string | null;
  input?: Record<string, unknown>;
  actor?: ActorMappingConfig | null;
  conversation?: ConversationKeyConfig | null;
}

export interface ConversationKeyConfig {
  key: string;
}

export interface ConversationPolicy {
  max_turns?: number | null;
  ttl?: string | null;
  ttl_ms?: number | null;
  max_chars?: number | null;
  compact?: boolean | null;
}

export interface ConversationTurnView {
  turn_index?: number;
  run_id: string;
  actor: string;
  input: unknown;
  output: unknown;
  at: string;
}

export interface ConversationResponse {
  workspace_id: string;
  workflow: string;
  key: string;
  policy: {
    max_turns: number;
    ttl: string;
    ttl_ms: number;
    max_chars: number;
    compact?: boolean;
  };
  turns: ConversationTurnView[];
  last: ConversationTurnView | null;
  markdown: string;
  summary?: string | null;
}

export interface ParsedWorkflow {
  name: string;
  title?: string | null;
  description?: string | null;
  model?: string | null;
  published?: boolean;
  is_single_prompt?: boolean;
  max_tool_steps: number;
  max_workflow_steps: number;
  max_depth?: number;
  max_context_chars?: number;
  timeout?: string | null;
  timeout_secs?: number | null;
  schedule?: WorkflowSchedule | null;
  token_budget?: WorkflowTokenBudget | null;
  triggers?: TriggerConfig[];
  allowed_actors?: string[];
  conversation?: ConversationPolicy | null;
  conversation_error?: string | null;
  input_schema?: unknown;
  output_schema?: unknown;
  frontmatter_images?: string[];
  steps: StepDefinition[];
  prompts?: Record<string, PromptSection>;
  raw_markdown?: string;
  frontmatter_end_line?: number;
  step_lines?: Record<string, number>;
}

export type DiagnosticWireTarget =
  | { kind: "source" }
  | { kind: "workflow" }
  | { kind: "start" }
  | { kind: "output" }
  | { kind: "step"; step_id: string };

export type DiagnosticQuickFixWire =
  | { kind: "set_terminal"; step_id: string }
  | { kind: "remove_disallowed_fields"; step_id?: string | null }
  | { kind: "open_model_settings" }
  | { kind: "reconnect_mcp"; server_name: string };

export interface WorkflowDiagnostic {
  line: number;
  column: number;
  end_line: number;
  end_column: number;
  severity: DiagnosticSeverity;
  code: string;
  message: string;
  target?: DiagnosticWireTarget;
  field?: string | null;
  fix?: DiagnosticQuickFixWire | null;
}

export interface WorkflowAutorunState {
  workspace_id: string;
  workflow_name: string;
  consecutive_failures: number;
  suspended: boolean;
  suspended_at?: string | null;
  last_failure_trace_id?: string | null;
  last_failure_error?: string | null;
  last_failure_at?: string | null;
  updated_at: string;
}

export interface AutorunStreakTransition {
  consecutive_failures: number;
  suspended: boolean;
  newly_suspended: boolean;
}

export interface TriggerSkipEvent {
  id: number;
  workspace_id: string;
  workflow_name: string;
  origin_kind: string;
  trigger_id?: string | null;
  reason: string;
  detail?: string | null;
  created_at: string;
}

export interface WorkflowSummary {
  name: string;
  title?: string | null;
  file_name: string;
  description?: string | null;
  model?: string | null;
  step_count: number;
  error_count: number;
  warning_count: number;
  inputs: InferredInputField[];
  schedule?: ScheduleSummary | null;
  triggers?: TriggerConfig[];
  token_budget_status?: TokenBudgetStatus | null;
  autorun_state?: WorkflowAutorunState | null;
  callable_as_tool?: boolean;
  published?: boolean;
  published_mcp_eligible?: boolean;
}

export interface WorkflowDetail {
  name: string;
  title?: string | null;
  file_name: string;
  raw_markdown: string;
  parsed?: ParsedWorkflow | null;
  inputs: InferredInputField[];
  diagnostics: WorkflowDiagnostic[];
  token_budget_status?: TokenBudgetStatus | null;
  autorun_state?: WorkflowAutorunState | null;
}

export type TsRuntime = "sandbox" | "host";
export type ConnectionKind = "http" | "sql" | "files" | "knowledge";
export type ConnectionAccess = "read" | "read_write";
export type SqlDriver = "sqlite" | "postgres" | "mysql";
export type WeekStart = "monday" | "sunday";

export type UnifiedToolSource =
  | "bash"
  | "http"
  | "builtin"
  | { sql: { connection: string } }
  | { ts: { runtime: TsRuntime } }
  | { connection: { connection: string; kind: ConnectionKind } }
  | { mcp: { server: string } }
  | { a2a: { peer: string } }
  | { workflow: { workflow: string } | string };

export interface UnifiedToolInfo {
  name: string;
  display_name?: string | null;
  source: UnifiedToolSource;
  description: string;
  parameters: unknown;
  output_schema?: Record<string, unknown> | null;
  require_approval: boolean;
  side_effect: boolean;
  approval_timeout_ms?: number | null;
  timeout_ms: number;
  max_output_chars: number;
}

export interface McpServerStatus {
  name: string;
  transport: "stdio" | "streamable_http";
  state: "connected" | "connecting" | "error" | "disconnected";
  tools: string[];
  last_error?: string | null;
  connected_at?: string | null;
}

export type A2aPeerState = "connected" | "connecting" | "offline" | "error";

export interface A2aSkillSummary {
  id: string;
  name: string;
  description?: string | null;
  side_effect: boolean;
}

export interface A2aPeerStatus {
  name: string;
  agent_id?: string | null;
  url?: string | null;
  hub_url?: string | null;
  state: A2aPeerState;
  transport?: string | null;
  error?: string | null;
  tool_count: number;
  skills: A2aSkillSummary[];
  last_updated_ms: number;
}

export interface NodeIdentityInfo {
  agent_id: string;
  identity_agent_id: string;
  public_key: string;
  fingerprint: string;
  created_at: string;
  identity_dir: string;
  hub_enabled: boolean;
  hub_url?: string | null;
  hub_connected: boolean;
  lan_advertise: boolean;
  offline_task_ttl_secs: number;
  pki_fetched_at?: string | null;
  pki_agents_count: number;
  pki_active_count: number;
}

export interface ToolConfig {
  name: string;
  display_name?: string | null;
  type: "bash" | "http" | "ts" | "sql";
  description: string;
  command?: string | null;
  args?: string[];
  cwd?: string | null;
  runtime?: TsRuntime | null;
  script?: string | null;
  code?: string | null;
  env?: Record<string, string>;
  allowed_hosts?: string[];
  connections?: string[];
  connection?: string | null;
  url?: string | null;
  method?: string | null;
  headers?: Record<string, string>;
  body?: unknown;
  query?: string | null;
  timeout_ms: number;
  max_output_chars: number;
  require_approval: boolean;
  side_effect?: boolean;
  approval_timeout?: string | null;
  parameters?: Record<string, unknown> | null;
  output_schema?: Record<string, unknown> | null;
  source_file?: string | null;
}

export interface ToolsOverviewResponse {
  tools: UnifiedToolInfo[];
  mcp_servers: McpServerStatus[];
  a2a_peers?: A2aPeerStatus[];
  tool_configs?: ToolConfig[];
  mcp_server_configs?: McpServerConfig[];
  a2a_peer_configs?: A2aPeerConfig[];
  sandbox_allowed_hosts?: string[];
  tool_used_by?: Record<string, string[]>;
  mcp_used_by?: Record<string, string[]>;
  a2a_used_by?: Record<string, string[]>;
  raw_yaml: string;
  files?: string[];
}

export type AdhocColumnEntry =
  | string
  | {
      name: string;
      description?: string | null;
    };

export type AdhocColumnsConfig = "*" | AdhocColumnEntry[];

export interface AdhocTableConfig {
  description?: string | null;
  columns?: AdhocColumnsConfig | null;
}

export interface SqlAdhocConfig {
  enabled: boolean;
  tables?: Record<string, AdhocTableConfig>;
}

export interface IntrospectedColumn {
  name: string;
  type: string;
  description?: string | null;
  missing?: boolean;
}

export interface IntrospectedTable {
  name: string;
  description?: string | null;
  columns: IntrospectedColumn[];
}

export interface SqlIntrospectResponse {
  connection?: string;
  dialect: string;
  tables: IntrospectedTable[];
}

export interface KnowledgeSourceConfig {
  path: string;
  include?: string[];
}

export interface KnowledgeChunkConfig {
  max_chars: number;
  overlap_chars: number;
}

export interface KnowledgeIndexFailure {
  path: string;
  error: string;
}

export interface KnowledgeIndexStatus {
  state: "idle" | "indexing" | "error" | string;
  doc_count: number;
  chunk_count: number;
  last_indexed_at?: string | null;
  failures: KnowledgeIndexFailure[];
}

export interface KnowledgeSearchHit {
  source_id: string;
  doc_id: string;
  path: string;
  title: string;
  chunk_id: string;
  score: number;
  updated_at: string;
  snippet: string;
}

export interface KnowledgeSearchResult {
  hits: KnowledgeSearchHit[];
  total_hits: number;
}

export interface KnowledgeUpsertInput {
  doc_id: string;
  title: string;
  content: string;
  source_url?: string | null;
  resolve_gap_key?: string | null;
  feedback_ids?: string[] | null;
}

export interface KnowledgeUpsertResult {
  doc_id: string;
  path: string;
  chunks_indexed: number;
  resolved_feedback_count?: number;
}

export interface KnowledgeDeleteResult {
  deleted: boolean;
}

export interface ConnectionConfig {
  name: string;
  kind: ConnectionKind;
  access: ConnectionAccess;
  require_approval_writes?: boolean | null;
  allow_unapproved_delete?: boolean | null;
  description?: string | null;
  base_url?: string | null;
  headers?: Record<string, string>;
  allowed_methods?: string[];
  max_response_bytes?: number | null;
  timeout_ms?: number | null;
  allowed_hosts?: string[];
  driver?: SqlDriver | null;
  url?: string | null;
  max_rows?: number | null;
  statement_timeout_ms?: number | null;
  adhoc?: SqlAdhocConfig | null;
  root?: string | null;
  include?: string[];
  max_file_bytes?: number | null;
  sources?: KnowledgeSourceConfig[];
  ingest_dir?: string | null;
  embedding_model?: string | null;
  chunk?: KnowledgeChunkConfig | null;
}

export interface ConnectionConfigDiagnostic {
  code: string;
  severity: "error" | "warning" | "info";
  message: string;
  connection?: string | null;
  field?: string | null;
}

export interface ConnectionsOverviewResponse {
  connections: ConnectionConfig[];
  diagnostics: ConnectionConfigDiagnostic[];
  files: string[];
  raw_yaml: string;
}

export interface ConnectionTestResult {
  ok: boolean;
  kind?: string;
  status?: number;
  driver?: string;
  root?: string;
  connection?: string;
  message?: string;
  latency_ms?: number;
}

export interface WorkspaceConfigDiagnostic {
  code: string;
  severity: "error" | "warning" | "info";
  message: string;
  field?: string | null;
}

export type KvCacheBackend = "local" | "redis" | "redis_cluster";
export type KvCacheMode = "inherit" | KvCacheBackend;
export type KvFallbackPolicy = "error" | "local";

export interface EffectiveKvCacheConfig {
  backend: KvCacheBackend;
  redis_url: string;
  key_prefix: string;
  timeout_ms: number;
  fallback: KvFallbackPolicy;
  inherited: boolean;
}

export interface WorkspaceKvCacheConfigInput {
  mode?: KvCacheMode | null;
  redis_url?: string | null;
  key_prefix?: string | null;
  timeout_ms?: number | null;
  fallback?: KvFallbackPolicy | null;
}

export interface KvConnectionTestResult {
  ok: boolean;
  mode: string;
  latency_ms: number;
  message: string;
}

export interface WorkspaceTimeConfig {
  timezone: string;
  week_start: WeekStart;
  configured_timezone?: string | null;
  configured_week_start?: string | null;
  default_token_budget?: WorkflowTokenBudget | null;
  configured_default_token_budget?: WorkflowTokenBudget | null;
  kv_cache?: EffectiveKvCacheConfig | null;
  configured_kv_cache?: WorkspaceKvCacheConfigInput | null;
  diagnostics: WorkspaceConfigDiagnostic[];
}

export interface ConnectionCallRecord {
  connection: string;
  operation: string;
  detail?: string | null;
  source_id?: string | null;
  duration_ms: number;
}

export interface SourceRecord {
  id: string;
  kind: string;
  connection?: string | null;
  retrieved_at: string;
  statement?: string | null;
  params?: unknown;
  row_count?: number | null;
  truncated?: boolean | null;
  limit_applied?: boolean | null;
  method?: string | null;
  url?: string | null;
  status?: number | null;
  path?: string | null;
  sheet?: string | null;
  title?: string | null;
  doc_id?: string | null;
  chunk_id?: string | null;
  snippet?: string | null;
  score?: number | null;
  updated_at?: string | null;
}

export interface ToolTestResult {
  ok: boolean;
  output: string;
  latency_ms: number;
  duration_ms?: number;
  logs?: string[];
  connection_calls?: ConnectionCallRecord[];
  sources?: SourceRecord[];
}

export interface GeneratedTypesResult {
  path: string;
  content: string;
}

export interface McpServerConfig {
  name: string;
  transport: "stdio" | "streamable_http";
  command?: string | null;
  args?: string[];
  cwd?: string | null;
  env?: Record<string, string>;
  url?: string | null;
  headers?: Record<string, string>;
  require_approval_tools?: string[];
  tool_output_schemas?: Record<string, Record<string, unknown>>;
  timeout_ms: number;
  max_output_chars?: number;
  refresh_interval_secs?: number;
  source_file?: string | null;
}

export interface A2aPeerConfig {
  name: string;
  agent_id?: string | null;
  hub_url?: string | null;
  url?: string | null;
  auth_token?: string | null;
  require_approval_skills?: string[];
  side_effect_skills?: string[];
  timeout_ms: number;
  max_output_chars?: number;
  refresh_interval_secs?: number;
  source_file?: string | null;
}

export type ModelProviderKind =
  | "openai_compatible"
  | "open_ai_compatible"
  | "openai_responses"
  | "responses"
  | "openai_resp"
  | "anthropic"
  | "gemini"
  | "mock";

export type PricingCurrency = "USD" | "CNY";

export interface ModelPricing {
  input_per_1m: number;
  output_per_1m: number;
  cached_input_per_1m?: number | null;
  currency: PricingCurrency;
}

export type ModelKind = "chat" | "embedding";

export interface ModelConfig {
  name: string;
  kind?: ModelKind;
  provider: ModelProviderKind;
  base_url?: string | null;
  api_key?: string | null;
  model_id: string;
  structured_output: string;
  temperature?: number | null;
  context_window?: number | null;
  headers?: Record<string, string>;
  pricing?: ModelPricing | null;
}

export interface ModelsOverviewResponse {
  default?: string | null;
  models: ModelConfig[];
  raw_yaml: string;
}

export type StatsRange = "today" | "7d" | "30d" | "all";
export type StatsScope = "workspace" | "all";

export interface ActiveRunSummary {
  trace_id: string;
  session_id: string;
  workspace_id: string;
  workspace_name: string;
  workflow_name: string;
  source: string;
  status: RunStatus;
  current_step_id?: string | null;
  started_at: string;
  elapsed_ms: number;
  total_tokens: TokenUsage;
}

export interface DailyStatsPoint {
  date: string;
  runs: number;
  completed: number;
  failed: number;
  total_tokens: number;
}

export interface ModelUsageStats {
  model: string;
  provider?: string | null;
  calls: number;
  tokens: TokenUsage;
  estimated_cost?: number | null;
  currency?: PricingCurrency | null;
}

export interface WorkflowUsageStats {
  workflow_name: string;
  workspace_id: string;
  workspace_name: string;
  runs: number;
  completed: number;
  failed: number;
  avg_latency_ms: number;
  total_tokens: TokenUsage;
}

export interface StatsOverview {
  range: StatsRange;
  scope: StatsScope;
  total_runs: number;
  completed_runs: number;
  failed_runs: number;
  rejected_runs: number;
  cancelled_runs: number;
  running_runs: number;
  queued_runs?: number;
  waiting_approval_runs: number;
  avg_latency_ms: number;
  tokens: TokenUsage;
  estimated_cost_usd: number;
  estimated_cost_cny: number;
  active_runs: ActiveRunSummary[];
  pending_approvals: ApprovalRequestRecord[];
  daily: DailyStatsPoint[];
  by_model: ModelUsageStats[];
  by_workflow: WorkflowUsageStats[];
}

export type ServiceRestartPolicy = "never" | "on_failure" | "always";
export type ServiceRunState = "stopped" | "starting" | "running" | "stopping" | "crashed";

export interface ManagedServiceConfig {
  id: string;
  name?: string | null;
  description?: string | null;
  enabled: boolean;
  command?: string | null;
  script?: string | null;
  stop_command?: string | null;
  cwd?: string | null;
  env?: Record<string, string>;
  restart_policy: ServiceRestartPolicy;
  stop_timeout_ms: number;
}

export interface ManagedServiceStatus {
  workspace_id: string;
  workspace_name: string;
  id: string;
  name: string;
  description?: string | null;
  enabled: boolean;
  state: ServiceRunState;
  pid?: number | null;
  started_at?: string | null;
  stopped_at?: string | null;
  exit_code?: number | null;
  restart_count: number;
  last_error?: string | null;
  restart_policy: ServiceRestartPolicy;
  has_stop_command: boolean;
  recent_logs: string[];
}

export interface ManagedServicesOverview {
  services?: ManagedServiceConfig[];
  service_statuses?: ManagedServiceStatus[];
  raw_yaml: string;
}

export type ScheduleNetworkStatus = "matched" | "waiting" | "unconfigured";

export interface LocalNetInterface {
  name: string;
  ip: string;
  is_vpn: boolean;
}

export interface ProbeCheckDetail {
  target: string;
  ok: boolean;
  status_code?: number | null;
  latency_ms: number;
  detail: string;
}

export interface NetworkProfileTestResult {
  matched: boolean;
  reason: string;
  matched_cidr?: string | null;
  matched_interface?: string | null;
  matched_ip?: string | null;
  probe_results: ProbeCheckDetail[];
  duration_ms: number;
}

export interface NetworkProfileEntry {
  label?: string | null;
  cidrs: string[];
  probes: string[];
  exclude_vpn: boolean;
}

export interface NetworkProfileOverviewItem {
  name: string;
  label?: string | null;
  cidrs: string[];
  probes: string[];
  exclude_vpn: boolean;
  referenced_by: string[];
  status: NetworkProfileTestResult;
}

export interface NetworksOverview {
  path: string;
  raw_yaml: string;
  interfaces: LocalNetInterface[];
  networks: NetworkProfileOverviewItem[];
}

export interface ScheduleStatusItem {
  kind?: "workflow";
  item_id?: string;
  display_name?: string;
  description?: string | null;
  target_label?: string;
  workspace_id: string;
  workspace_name: string;
  workflow_name: string;
  expression: string;
  enabled: boolean;
  catch_up?: boolean;
  rules?: ScheduleRule[];
  active_rule_index?: number | null;
  active_rule_label?: string | null;
  in_silent_window?: boolean;
  upcoming_runs?: ScheduleFirePreview[];
  last_run_at?: string | null;
  last_run_status?: RunStatus | null;
  last_trace_id?: string | null;
  next_run_at?: string | null;
  default_input?: Record<string, unknown> | null;
  last_skip_reason?: string | null;
  token_budget_status?: TokenBudgetStatus | null;
  network?: string[];
  network_status?: ScheduleNetworkStatus | null;
  matched_network?: string | null;
  unconfigured_networks?: string[];
  autorun_state?: WorkflowAutorunState | null;
}

export interface SecretInfo {
  key: string;
  source: "env" | "dotenv" | "keychain" | "missing";
  is_set: boolean;
  referenced_by: string[];
  remark?: string;
}

export type RunEvent =
  | { event: "run_started"; data: { run: RunRecord } }
  | {
      event: "step_started";
      data: {
        trace_id: string;
        session_id: string;
        step_id: string;
        step_type: string;
        step_index: number;
      };
    }
  | {
      event: "step_stream_delta";
      data: {
        trace_id: string;
        session_id: string;
        step_id: string;
        delta: string;
      };
    }
  | {
      event: "step_finished";
      data: {
        trace_id: string;
        session_id: string;
        step: StepExecutionRecord;
      };
    }
  | { event: "approval_requested"; data: { approval: ApprovalRequestRecord; rearmed?: boolean } }
  | { event: "approval_resolved"; data: { approval: ApprovalRequestRecord } }
  | { event: "human_input_requested"; data: HumanInputRequestRecord & { rearmed?: boolean } }
  | {
      event: "human_input_resolved";
      data: { request_id: string; trace_id: string; status: string };
    }
  | {
      event: "run_recovered";
      data: {
        trace_id: string;
        workspace_id: string;
        workflow_name: string;
        event: RunRecoveryEvent;
      };
    }
  | {
      event: "run_finished";
      data: { run: RunRecord; autorun_streak?: AutorunStreakTransition | null };
    }
  | {
      event: "autorun_state_changed";
      data: {
        workspace_id: string;
        workflow_name: string;
        state: WorkflowAutorunState;
      };
    }
  | {
      event: "mcp_status_changed";
      data: { workspace_id: string; servers: McpServerStatus[] };
    }
  | {
      event: "a2a_peer_status_changed";
      data: { workspace_id: string; peers: A2aPeerStatus[] };
    }
  | { event: "workspace_changed"; data: { workspace_id: string } }
  | {
      event: "panel_updated";
      data: { workspace_id: string; panel_name: string; revision: number };
    }
  | {
      event: "panel_disposed";
      data: { workspace_id: string; panel_name: string };
    }
  | {
      event: "widget_updated";
      data: { workspace_id: string; widget_id?: string | null };
    }
  | {
      event: "service_status_changed";
      data: { workspace_id: string; service_id: string };
    };

export interface PanelDiagnostic {
  panel_name: string;
  file_name: string;
  severity: "error" | "warning" | "info";
  code: string;
  message: string;
}

export interface PanelEntry {
  name: string;
  file_name: string;
  title: string;
  description?: string | null;
  icon: string;
  order: number;
  default_width?: number | null;
  connections: string[];
  allowed_hosts: string[];
  diagnostics: PanelDiagnostic[];
  has_errors: boolean;
  mounted: boolean;
}

export interface PanelSessionKeyPayload {
  workspace_id: string;
  panel_name: string;
}

export interface PanelWorkbenchState {
  active_section: string;
  selected_workflow?: string | null;
  selected_run?: string | null;
}

export interface PanelViewportState {
  detached: boolean;
  width: number;
  height: number;
}

export type PanelNavCommand =
  | { kind: "open_run"; trace_id: string }
  | { kind: "open_workflow"; workflow_name: string }
  | { kind: "open_url"; url: string };

export interface PanelUiNode {
  key: string;
  kind: string;
  props: Record<string, unknown>;
  children: PanelUiNode[];
  text?: string | null;
}

export interface PanelStateSnapshot {
  panel_name: string;
  epoch?: number;
  revision: number;
  mounted: boolean;
  paused: boolean;
  root?: PanelUiNode | null;
  error?: string | null;
  logs: string[];
  nav_commands: PanelNavCommand[];
}

export interface PanelSourceResponse {
  name: string;
  file_name: string;
  content: string;
  diagnostics: PanelDiagnostic[];
}

export interface SpooledAttachmentInfo {
  path: string;
  filename: string;
  mime: string;
  size_bytes: number;
}

export interface AttachmentPreviewResponse {
  filename: string;
  mime: string;
  size_bytes: number;
  data_url: string;
}

export interface WorkflowTestCaseSummary {
  name: string;
  description?: string | null;
}

export interface WorkflowTestSuiteSummary {
  workflow: string;
  file_name: string;
  cases: WorkflowTestCaseSummary[];
}

export interface TestFileDiagnostic {
  file_name: string;
  severity: "error" | "warning" | "info";
  code: string;
  message: string;
}

export interface TestCaseResult {
  workflow: string;
  case: string;
  passed: boolean;
  failures: string[];
  duration_ms: number;
}

export interface RunTestsSummary {
  targets: string[];
  diagnostics: TestFileDiagnostic[];
  results: TestCaseResult[];
  passed: number;
  failed: number;
}

export interface SaveTestCaseResult {
  file: string;
  case_name: string;
  workflow_name: string;
}

export interface StorageStatsOverview {
  db_bytes: number;
  wal_bytes: number;
  trace_logs_bytes: number;
  trace_log_files: number;
  total_bytes: number;
  runs_count: number;
  empty_patrol_runs_count: number;
  steps_count: number;
}

export interface StorageCleanupResult {
  deleted_runs: number;
  deleted_steps: number;
  deleted_log_files: number;
  freed_bytes: number;
  vacuumed: boolean;
  storage: StorageStatsOverview;
}

export type ProblemWorkflowKind =
  | "autorun_suspended"
  | "token_budget_exceeded"
  | "unconfigured_network"
  | "failing_streak";

export interface ProblemWorkflowItem {
  workspace_id: string;
  workspace_name: string;
  workflow_name: string;
  workflow_title?: string | null;
  kind: ProblemWorkflowKind;
  consecutive_failures: number;
  suspended: boolean;
  suspended_at?: string | null;
  latest_error?: string | null;
  latest_trace_id?: string | null;
  latest_run_at?: string | null;
  latest_run_input?: unknown;
  latest_actor?: Actor | null;
  latest_origin_kind?: string | null;
  token_budget_status?: TokenBudgetStatus | null;
  unconfigured_networks?: string[];
  has_schedule: boolean;
  trigger_kinds: string[];
}

export interface HealthyAutorunItem {
  workspace_id: string;
  workspace_name: string;
  workflow_name: string;
  workflow_title?: string | null;
  has_schedule: boolean;
  schedule_expression?: string | null;
  schedule_enabled: boolean;
  trigger_kinds: string[];
  next_run_at?: string | null;
  last_run_at?: string | null;
  last_run_status?: RunStatus | null;
  in_silent_window: boolean;
  network_status?: ScheduleNetworkStatus | null;
  network?: string[];
}

export interface OverviewProblemsResponse {
  problems: ProblemWorkflowItem[];
  healthy_autoruns: HealthyAutorunItem[];
}

export type NotableRunEventKind =
  | "approval_expired"
  | "recovered"
  | "replay_diverged"
  | "interrupted_side_effect_unknown"
  | "external_delegation"
  | "autorun_suspended";

export interface NotableRunEvent {
  kind: NotableRunEventKind;
  trace_id: string;
  workspace_id: string;
  workspace_name: string;
  workflow_name: string;
  workflow_title?: string | null;
  occurred_at: string;
  tool_name?: string | null;
  step_id?: string | null;
  detail?: string | null;
  actor?: Actor | null;
  origin_kind?: string | null;
  run_status?: RunStatus | null;
}

export interface OverviewSinceResponse {
  since: string;
  total_runs: number;
  completed_runs: number;
  failed_runs: number;
  catch_up_runs: number;
  notable_events: NotableRunEvent[];
}

export type RevisionKind = "baseline" | "manual" | "promoted" | "reverted";
export type CandidateStatus = "staged" | "verified" | "promoted" | "discarded" | "failed";
export type FileChangeKind = "added" | "modified" | "deleted";
export type RevertMode = "undo_revision" | "restore_snapshot";

export type EscalationKind =
  | "new_host_or_bash_tool"
  | "runtime_upgraded_to_host"
  | "new_secret_env_binding"
  | "sandbox_allowed_hosts_widened"
  | "approval_gate_relaxed"
  | "side_effect_flag_relaxed";

export interface EscalationItem {
  kind: EscalationKind | string;
  target: string;
  detail: string;
}

export interface EscalationReport {
  items: EscalationItem[];
  fingerprint: string;
}

export interface CandidateFileDiff {
  path: string;
  kind: FileChangeKind;
  before?: string | null;
  after?: string | null;
  unified_diff: string;
  is_side_effect_script: boolean;
}

export interface CandidateVerificationReport {
  passed: boolean;
  verified_at: string;
  content_fingerprint: string;
  affected_workflows: string[];
  l1_passed: boolean;
  l1_errors: string[];
  l1_warnings: string[];
  l2_passed: boolean;
  l2_tests_summary?: unknown;
  l2_eval_regressions: string[];
  l3_passed: boolean;
  l3_skipped_reason?: string | null;
  l3_trial_input?: unknown;
  l3_trial_status?: string | null;
  l3_trial_output?: string | null;
  l3_trial_error?: string | null;
  l3_intercepted_side_effects: string[];
  unexecuted_side_effect_scripts: string[];
  escalation: EscalationReport;
  escalation_approved: boolean;
  missing_trial_input_fields: string[];
}

export interface CandidateDetail {
  candidate_id: string;
  workspace_id: string;
  target_workflow: string;
  status: CandidateStatus;
  summary: string;
  source_trace_id?: string | null;
  revert_of_revision_id?: string | null;
  base_revision_id?: string | null;
  created_at: string;
  updated_at: string;
  approved_escalation_fingerprint?: string | null;
  diffs: CandidateFileDiff[];
  verification?: CandidateVerificationReport | null;
}

export interface RevisionSummary {
  revision_id: string;
  workspace_id: string;
  target_workflow?: string | null;
  kind: RevisionKind;
  summary: string;
  source_trace_id?: string | null;
  candidate_id?: string | null;
  reverted_from_revision_id?: string | null;
  changed_files: string[];
  verification_passed: boolean;
  created_at: string;
}

export interface RevisionDetail {
  revision: RevisionSummary;
  diffs: CandidateFileDiff[];
  verification?: CandidateVerificationReport | null;
  files: Record<string, string>;
}

export interface EvolveWorkflowRequest {
  requirement: string;
  seed_run_id?: string;
  feedback_id?: string;
  gap_query?: string;
  sample_input?: Record<string, unknown>;
  model?: string;
}

export interface EvolveWorkflowResponse {
  trace_id: string;
  session_id: string;
  candidate_id: string;
  target_workflow: string;
}

export type EvalCaseDiffStatus =
  | "regression"
  | "fixed"
  | "unchanged_pass"
  | "unchanged_fail"
  | "new";

export interface EvalAssertionOutcome {
  kind: string;
  passed: boolean;
  detail: string;
}

export interface EvalInterceptedCall {
  tool: string;
  arguments: unknown;
}

export interface EvalJudgeResult {
  score: number;
  pass_score: number;
  passed: boolean;
  reason: string;
}

export interface EvalCitationExpect {
  connection: string;
  path?: string | null;
  doc_id?: string | null;
}

export interface EvalSqlResultExpect {
  connection: string;
  contains_row: Record<string, unknown>;
}

export interface EvalOutputMatchesExpect {
  field?: string | null;
  regex: string;
}

export interface EvalOutputEqualsExpect {
  field?: string | null;
  value: unknown;
}

export interface EvalSideEffectArgCheck {
  tool: string;
  contains: unknown;
}

export interface EvalJudgeExpect {
  rubric: string;
  pass_score: number;
}

export interface EvalExpectation {
  status?: string | null;
  citations_include?: EvalCitationExpect[];
  sql_result?: EvalSqlResultExpect | null;
  output_contains?: string[];
  output_matches?: EvalOutputMatchesExpect | null;
  output_equals?: EvalOutputEqualsExpect | null;
  side_effect_args?: EvalSideEffectArgCheck | EvalSideEffectArgCheck[] | null;
  judge?: EvalJudgeExpect | null;
}

export interface EvalConversationConfig {
  key?: string | null;
  turns?: Array<{
    input: unknown;
    actor?: Actor | null;
  }>;
}

export interface EvalCase {
  id: string;
  input: unknown;
  actor?: Actor | null;
  conversation?: EvalConversationConfig | null;
  inputs?: Record<string, unknown>;
  expect: EvalExpectation;
}

export interface EvalFileDiagnostic {
  file_name: string;
  severity: "error" | "warning" | "info";
  code: string;
  message: string;
}

export interface EvalCaseResultRecord {
  eval_run_id?: string;
  workflow?: string;
  case_id: string;
  passed: boolean;
  trace_id?: string | null;
  diff_status: EvalCaseDiffStatus;
  failures: string[];
  assertions: EvalAssertionOutcome[];
  intercepted_calls: EvalInterceptedCall[];
  judge?: EvalJudgeResult | null;
  total_tokens: number;
  duration_ms: number;
}

export interface EvalRunSummary {
  id: string;
  workspace_id: string;
  workflow: string;
  model_override?: string | null;
  judge_model?: string | null;
  passed: number;
  failed: number;
  total_cases: number;
  total_tokens: number;
  duration_ms: number;
  created_at: string;
  cases: EvalCaseResultRecord[];
}

export interface EvalSuiteSummary {
  workflow: string;
  file_name: string;
  description?: string | null;
  model?: string | null;
  judge_model?: string | null;
  concurrency: number;
  max_tokens?: number | null;
  cases: EvalCase[];
  latest_run?: EvalRunSummary | null;
}

export interface RunEvalsSummary {
  targets: string[];
  diagnostics: EvalFileDiagnostic[];
  runs: EvalRunSummary[];
  results: EvalCaseResultRecord[];
  passed: number;
  failed: number;
}

export interface SaveEvalCaseResult {
  file: string;
  case_id: string;
  workflow_name: string;
  case: EvalCase;
}

export type FeedbackRating = "up" | "down";
export type FeedbackSource = "studio" | "api" | "tool";

export interface FeedbackRecord {
  id: string;
  workspace_id: string;
  run_id: string;
  rating: FeedbackRating;
  correction?: string | null;
  actor: Actor;
  source: FeedbackSource | string;
  created_at: string;
  resolved_at?: string | null;
}

export interface KnowledgeGapSignals {
  empty: number;
  citation: number;
  down: number;
}

export interface KnowledgeGapRunRef {
  trace_id: string;
  workflow_name: string;
  started_at: string;
  actor: Actor;
  error?: string | null;
  feedback_id?: string | null;
}

export interface KnowledgeGapGroup {
  group_key: string;
  sample_question: string;
  count: number;
  signals: KnowledgeGapSignals;
  latest_correction?: string | null;
  latest_runs: KnowledgeGapRunRef[];
  feedback_ids: string[];
}

export interface KnowledgeGapsResponse {
  days: number;
  total_unresolved_down: number;
  gaps: KnowledgeGapGroup[];
}

export interface DismissKnowledgeGapResult {
  dismissed: boolean;
  gap_key: string;
  feedback_resolved: number;
}

export type WidgetTone = "neutral" | "info" | "accent" | "success" | "up" | "warn" | "danger";
export type WidgetHealthState = "ok" | "warn" | "error" | "unknown";
export type WidgetTemplateKind = "list" | "metrics" | "status" | "text";

export interface WidgetRefreshBinding {
  name: string;
  input?: Record<string, unknown>;
}

export interface WidgetListItem {
  id?: string;
  title: string;
  subtitle?: string;
  trailing?: string;
  badge?: string;
  tone?: WidgetTone;
  url?: string;
}

export interface WidgetMetricItem {
  label: string;
  value: string;
  delta?: string;
  hint?: string;
  tone?: WidgetTone;
  sparkline?: number[];
  url?: string;
}

export interface WidgetStatusItem {
  label: string;
  state: WidgetHealthState;
  detail?: string;
  checkedAt?: string;
  url?: string;
}

export interface WidgetCardSpec {
  template: WidgetTemplateKind;
  title: string;
  subtitle?: string;
  icon?: string;
  tone?: WidgetTone;
  badge?: string;
  url?: string;
  staleAfter?: string;
  refreshWorkflow?: WidgetRefreshBinding;
  items?: WidgetListItem[];
  emptyText?: string;
  metrics?: WidgetMetricItem[];
  statuses?: WidgetStatusItem[];
  summary?: string;
  headline?: string;
  body?: string;
  bullets?: string[];
  footer?: string;
}

export interface WidgetCardRecord {
  workspaceId: string;
  workspaceName?: string | null;
  widgetId: string;
  compositeId: string;
  spec: WidgetCardSpec;
  staleAfterMs?: number | null;
  createdAt: string;
  updatedAt: string;
}
