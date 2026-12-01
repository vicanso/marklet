# 轻量级 Markdown 工作流 Agent 引擎需求与技术设计文档

## 1. 背景与目标

### 1.1 建设背景

在日常业务查询、运维答疑、数据检索与客服回复等**短上下文、高频次**场景中，工作流通常具备“**确定性取数 → 语义意图判断 → 条件分支处理 → 组合工具回复**”的特征（例如：先调用 A 程序获取基础数据，再调用 B 模型做意图分析，最后依据分析结果路由到不同分支执行后续逻辑）。

现有的重型 Coding Agent（如 Codex、Claude Code、OpenCode 等）专为长上下文代码编辑与多文件操作设计，自带庞大的系统提示词与沙箱机制，直接用于短上下文问答会导致延迟高、Token 浪费和行为不可控。因此，需要构建一套**极轻量、配置驱动、确定性优先**的自研工作流 Agent 引擎。

### 1.2 核心设计目标

- **Markdown 即工作流**：所有流程编排、节点 Prompt、工具白名单和分支逻辑均通过单个 Markdown 文件（YAML Frontmatter + Markdown 正文）声明，便于版本管理、阅读和热更新。
- **功能点即配置**：本地 Bash 命令、MCP（Model Context Protocol）服务等外部能力统一通过声明式配置文件注册，自动转换为 LLM 可理解的 Tool Schema。
- **确定性与智能结合**：固定取数与条件路由由程序代码 100% 确定性执行；意图识别通过 Structured Outputs（JSON Schema）约束输出；仅在必要分支开放 LLM 自主 Tool Calling。
- **低延迟与模型无关**：直连 OpenAI 兼容协议接口，支持按节点粒度为“意图分析”和“最终回复”分别指定不同成本与速度的模型（兼容 OpenAI、DeepSeek、Qwen、Gemini、本地 Ollama 等）。

### 1.3 非目标（Scope Out）

- 不内置代码仓库级 diff/patch、多文件编辑与长会话自动压缩（auto-compaction）。
- 第一阶段不构建复杂的可视化拖拽画布（以文本/Markdown 配置为核心，后续可作为只读视图或编辑器扩展）。

## 2. 系统总体架构

系统分为五层，所有外部交互均围绕“声明式配置 → 统一工具抽象 → 确定性调度 + LLM Tool Loop”展开：

```mermaid
flowchart TD
    User["用户请求 (Query + Input JSON)"] --> Loader["1. 配置解析层 (Markdown / YAML Parser)"]
    Loader --> Engine["2. 确定性流程编排引擎 (Workflow Runner)"]
    Engine -->|type: tool| Registry["3. 统一工具注册中心 (Tool Registry)"]
    Engine -->|type: llm| LLMLoop["4. LLM 调用与 Tool Call 循环 (OpenAI Compatible)"]
    Engine -->|type: branch| Router["确定性分支路由 (Switch / Case)"]
    Router --> Engine
    LLMLoop <-->|tool_calls / role: tool| Registry
    Registry --> Bash["Bash 执行器 (execFile 参数数组)"]
    Registry --> MCP["MCP Client 池 (stdio / Streamable HTTP 常驻)"]
    Engine --> Trace["5. 可观测性与安全层 (JSONL Trace / 超时 / 截断)"]
    Trace --> Resp["最终回复输出 (Text / JSON / Stream)"]
```

### 核心职责划分

| 模块 | 核心职责 | 关键约束 |
| --- | --- | --- |
| 配置解析层 | 解析 `tools.yaml` 与 `workflows/*.md`，校验 Frontmatter Schema，按二级标题切分 Prompt 模板 | 启动时及热加载时完成静态校验，配置非法直接报错 |
| 统一工具注册中心 | 将 Bash 脚本与 MCP Server 暴露的工具统一封装为 `UnifiedTool` 接口（含参数 JSON Schema） | MCP `stdio` 进程常驻复用，避免单次请求冷启动 |
| 确定性编排引擎 | 按 `steps` 顺序驱动 `tool`、`llm`、`branch` 节点，维护运行时上下文 `ctx` 并执行变量渲染 | 不依赖 LLM 猜测下一步顺序，分支路由 100% 由代码控制 |
| LLM Tool Loop | 组装 `messages` 与 `tools`，执行标准 Tool Calling 循环及 Structured Outputs 解析 | 强制配置 `maxSteps` 上限，工具异常作为文本回传模型 |
| 安全与可观测层 | 限制节点工具白名单、防 Bash 命令注入、超时熔断、输出截断及全链路 JSONL Trace 记录 | 严禁将模型生成参数直接拼接至 `sh -c` |

## 3. 核心功能需求

### 3.1 工作流配置与管理

1. **单文件声明**：每个工作流对应 `workflows/` 目录下的一个 `.md` 文件，由 YAML Frontmatter（元信息、默认模型、步骤拓扑）与 Markdown 正文（各 LLM 节点的 Prompt 模板）组成。
2. **模板变量替换**：支持在工具参数与 Prompt 正文中通过双花括号引用上下文变量，包括用户输入 `{{input.field}}` 和前置步骤输出 `{{steps.step_id.output}}`（支持点号访问嵌套 JSON 字段，如 `{{steps.analyze_intent.output.intent}}`）。
3. **热加载与校验**：支持在修改 Markdown 或 YAML 配置后重新加载并校验引用完整性（例如校验步骤引用的 `tool` 名称是否已注册、分支目标 `step_id` 是否存在）。

### 3.2 功能点配置化（Tool Registry）

1. **Bash 功能点**：通过配置文件声明命令路径、参数模板数组、工作目录、超时时间及参数 JSON Schema，引擎自动将其注册为可被 `tool` 节点或 `llm` 节点调用的工具。
2. **MCP 功能点**：支持配置 `stdio` 或 `Streamable HTTP` 类型的 MCP Server；引擎启动时建立连接并调用 `listTools()`，自动以 `<server_name>.<tool_name>` 命名空间注册到工具中心。
3. **节点级白名单**：每个 `llm` 节点通过 `tools: [...]` 显式声明允许调用的工具子集，未声明的工具不会出现在该次 LLM 请求的 `tools` 参数中，做到最小权限隔离与上下文减负。

### 3.3 节点类型与执行语义

| 节点类型 | 标识 (`type`) | 执行主体 | 典型用途 | 输出形式 |
| --- | --- | --- | --- | --- |
| 确定性工具节点 | `tool` | 编排引擎直接执行 | 调用 A 程序/脚本/MCP 获取基础数据，不消耗 LLM Token | 文本或 JSON 字符串 |
| 智能推理节点 | `llm` | LLM API（可选 Tool Loop） | 意图分类、信息抽取、结合工具结果生成最终回复 | 纯文本或强类型 JSON |
| 条件分支节点 | `branch` | 编排引擎代码路由 | 根据前置节点的结构化输出跳转到不同处理分支 | 路由至目标节点执行 |

### 3.4 意图分析与结构化输出

- 意图分析节点（如步骤 B）支持在 Frontmatter 中声明 `output_schema`（标准 JSON Schema）。
- 引擎调用 LLM 时自动开启 `response_format: { type: "json_schema", json_schema: { strict: true, ... } }` 并将 `temperature` 默认设为 `0`，确保模型返回严格符合枚举定义的 JSON 对象，供后续 `branch` 节点直接判断。

## 4. 配置规范与 Schema 设计

### 4.1 推荐项目目录结构

```text
agent-workflow-engine/
├── config/
│   ├── models.yaml          # 模型供应商与 API BaseURL / Key 环境变量映射
│   └── tools.yaml           # Bash 与 MCP 功能点注册配置
├── workflows/
│   ├── after_sale_qa.md     # 工作流示例：售后查询与回复
│   └── ops_diagnose.md      # 工作流示例：运维告警诊断
├── scripts/
│   └── query_order.sh       # 本地可执行取数脚本
├── logs/
│   └── traces-YYYY-MM-DD.jsonl
└── src/
    ├── parser/              # Markdown + Frontmatter 解析与模板渲染
    ├── registry/            # Bash Adapter 与 MCP Client Manager
    ├── llm/                 # OpenAI 兼容客户端与 Tool Call Loop
    └── engine/              # Workflow Runner 与 Trace 记录器
```

### 4.2 功能点配置规范（`config/tools.yaml`）

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `name` | `string` | 是 | 全局唯一工具名（小写字母、数字、下划线或点号） |
| `type` | `enum` | 是 | 工具类型：`bash`（扩展预留 `http`） |
| `description` | `string` | 是 | 面向 LLM 的功能说明，决定模型何时触发调用 |
| `command` | `string` | 是 | 可执行文件绝对路径或 PATH 中的命令名 |
| `args` | `string[]` | 否 | 参数数组模板，支持 `{{param_name}}` 替换 |
| `timeout_ms` | `number` | 否 | 单次执行超时毫秒数，默认 `10000` |
| `max_output_chars` | `number` | 否 | 最大返回字符数，超出截断，默认 `8000` |
| `parameters` | `object` | 是 | 标准 JSON Schema，用于参数校验与 LLM Function Calling |

示例配置：

```yaml
tools:
  - name: query_order_db
    type: bash
    description: "根据订单号查询订单基础信息与当前状态"
    command: "/usr/local/bin/query_order.sh"
    args: ["--order-id", "{{order_id}}"]
    timeout_ms: 5000
    max_output_chars: 4000
    parameters:
      type: object
      properties:
        order_id:
          type: string
          description: "用户提供的订单编号，例如 ORD-2026001"
      required: ["order_id"]

mcp_servers:
  - name: crm
    transport: stdio
    command: "npx"
    args: ["-y", "@myorg/crm-mcp-server"]
    env:
      CRM_API_TOKEN: "${CRM_API_TOKEN}"
```

### 4.3 Markdown 工作流规范（`workflows/*.md`）

#### Frontmatter 字段定义

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `name` | `string` | 是 | 工作流唯一标识 |
| `description` | `string` | 否 | 工作流用途描述 |
| `model` | `string` | 是 | 默认模型名（节点内可覆盖） |
| `max_tool_steps` | `number` | 否 | 单个 LLM 节点最大 Tool Calling 轮数，默认 `5` |
| `steps` | `Step[]` | 是 | 流程节点列表，按定义顺序执行（遇 `branch` 跳转） |

#### 完整工作流示例（A 取数 → B 意图分析 → 条件分支 + MCP 工具调用）

```markdown
---
name: after_sale_qa
description: 售后问题短上下文查询与回复
model: gpt-4o-mini
max_tool_steps: 4
steps:
  - id: fetch_data
    type: tool
    tool: query_order_db
    args:
      order_id: "{{input.order_id}}"

  - id: analyze_intent
    type: llm
    model: gpt-4o-mini
    output_schema:
      type: object
      properties:
        intent:
          type: string
          enum: ["refund", "logistics", "other"]
        confidence:
          type: number
        reason:
          type: string
      required: ["intent", "confidence", "reason"]
      additionalProperties: false

  - id: route
    type: branch
    on: "{{steps.analyze_intent.output.intent}}"
    cases:
      refund: handle_refund
      logistics: handle_logistics
      default: handle_other

  - id: handle_refund
    type: llm
    terminal: true
    tools: ["crm.get_refund_policy"]

  - id: handle_logistics
    type: llm
    terminal: true
    tools: ["crm.track_shipment"]

  - id: handle_other
    type: llm
    terminal: true
---

## analyze_intent
你是售后意图分类器。请结合用户的提问与订单原始数据判断意图，严格按照 JSON Schema 返回结果。
- 用户提问：{{input.question}}
- 订单数据：{{steps.fetch_data.output}}

## handle_refund
你是售后客服专员。请先调用 `crm.get_refund_policy` 工具查询该订单适用的退款规则，再结合订单数据用简洁清晰的语言回复用户。
- 订单数据：{{steps.fetch_data.output}}
- 用户提问：{{input.question}}

## handle_logistics
你是物流查询助手。请调用 `crm.track_shipment` 获取最新物流轨迹，并用通俗的语言告知用户当前状态和预计送达情况。
- 订单数据：{{steps.fetch_data.output}}
- 用户提问：{{input.question}}

## handle_other
请根据以下订单数据直接解答用户问题；若现有数据不足以回答，请明确告知用户需要补充哪些信息。
- 订单数据：{{steps.fetch_data.output}}
- 用户提问：{{input.question}}
```

## 5. 核心运行机制与关键实现

### 5.1 LLM Tool Calling 交互时序

LLM 本身不执行外部程序，仅在响应中返回结构化的 `tool_calls` 请求，由引擎执行后以 `role: "tool"` 回传上下文：

```mermaid
sequenceDiagram
    participant Engine as 编排引擎 (Runner)
    participant LLM as LLM API
    participant Tool as Tool Registry (Bash / MCP)

    Engine->>LLM: 发送 messages + tools Schema
    LLM-->>Engine: 返回 assistant 消息 (含 tool_calls)
    Engine->>Engine: 将 assistant 消息追加至 messages
    Engine->>Tool: 解析 arguments 并并行执行工具
    Tool-->>Engine: 返回执行结果 (或 ERROR 文本)
    Engine->>Engine: 追加 role="tool" (带 tool_call_id) 至 messages
    Engine->>LLM: 再次发送更新后的 messages
    LLM-->>Engine: 返回最终文本回复 (无 tool_calls)
```

### 5.2 核心接口定义（TypeScript 参考）

```ts
export interface UnifiedTool {
  name: string;
  description: string;
  parameters: Record<string, unknown>;
  execute: (args: Record<string, unknown>) => Promise<string>;
}

export interface StepDefinition {
  id: string;
  type: "tool" | "llm" | "branch";
  tool?: string;
  args?: Record<string, string>;
  model?: string;
  tools?: string[];
  output_schema?: Record<string, unknown>;
  on?: string;
  cases?: Record<string, string>;
  terminal?: boolean;
}

export interface ParsedWorkflow {
  name: string;
  description?: string;
  model: string;
  max_tool_steps?: number;
  steps: StepDefinition[];
  prompts: Record<string, string>; // key 为 "## step_id"
}
```

### 5.3 Tool Call 循环与容错逻辑要点

1. **历史消息完整性**：每次收到包含 `tool_calls` 的 `assistant` 消息，必须原样保留在 `messages` 数组中，随后紧跟对应数量的 `role: "tool"` 消息（每条必须严格匹配 `tool_call_id`），否则主流 LLM API 会返回 400 参数错误。
2. **工具异常回传**：当 Bash 返回非零退出码、命令超时或 MCP 调用失败时，捕获异常并将 `ERROR: <reason>` 作为 `role: "tool"` 的 `content` 返回给模型，允许模型尝试修正参数重试或向用户给出降级说明，而非直接让整个请求崩溃。
3. **循环熔断**：每次 `llm` 节点执行严格计数，超过 `max_tool_steps`（建议短上下文场景设为 3–5）立即终止循环并抛出可控异常或触发兜底回复。
4. **并行调用支持**：单轮响应中 `tool_calls` 可能包含多个独立工具请求，引擎应使用并发机制（如 `Promise.all` / goroutine / `tokio::join!`）同时执行以压缩总响应延迟。

## 6. 非功能需求与安全设计

### 6.1 性能与成本控制

- **MCP 常驻连接池**：引擎进程启动时初始化所有配置的 MCP Client 并缓存 `listTools()` 结果；运行期直接复用通道，消除每次问答拉起子进程的 1–2 秒冷启动开销，并辅以断线重连心跳。
- **模型分级路由**：在 Markdown 中为 `analyze_intent` 节点配置低延迟小模型（1 秒级出结果），仅在复杂综合回复分支按需指定高能力模型。
- **上下文裁剪**：所有工具返回结果均经过 `max_output_chars` 截断，防止单次数据库查询或日志输出撑爆短上下文窗口。

### 6.2 安全防护清单

- **防命令注入（核心）**：Bash 工具必须使用参数数组形式执行（Node.js `execFile`、Rust `std::process::Command::args`、Go `exec.Command`），严禁将模型生成的参数拼接到 `sh -c` 字符串中。
- **参数 Schema 校验**：在执行 Bash 工具前，使用 JSON Schema 校验器校验模型传入的参数类型、必填项与正则格式，不合法直接返回校验错误给模型自修正。
- **敏感信息隔离**：API Key 与外部服务 Token 仅通过环境变量注入，严禁硬编码在 `tools.yaml` 或 Markdown 工作流中；Trace 日志落盘前对已知敏感字段脱敏。
- **只读与写操作分级**：查询类工具默认自动放行；若未来引入具有副作用（写库、发消息、执行变更）的工具，在工具配置中增加 `require_approval: true` 标记，执行前挂起并交由调用方确认。

### 6.3 可观测性（JSONL Trace 规范）

每次工作流执行生成唯一 `trace_id`，以 JSONL 格式记录以下字段，便于快速复盘“取数失败、意图误判或 Prompt 缺陷”：

| 字段 | 说明 |
| --- | --- |
| `trace_id` | 单次请求的全局唯一追踪 ID |
| `workflow` | 执行的工作流名称 |
| `step_id` | 当前步骤 ID 与类型（`tool` / `llm` / `branch`） |
| `input_summary` | 步骤入参摘要（脱敏后） |
| `tool_calls` | 模型发起的工具调用名称、入参、返回值摘要及耗时 |
| `branch_decision` | 分支路由命中的键与目标节点 ID |
| `token_usage` | `prompt_tokens`、`completion_tokens` 与模型名 |
| `latency_ms` | 单步耗时与总耗时 |
| `status` | `ok` / `error` 及错误原因 |

## 7. 分阶段实施路线图

### Phase 1：最小可行原型（MVP）

- 实现 Markdown（Frontmatter + `## step_id`）解析器与 `{{...}}` 模板渲染。
- 实现 `BashTool` 执行器（参数数组 + 超时 + 截断）。
- 实现直连 OpenAI 兼容 API 的 `runLlmStep`（含 Structured Outputs 与 Tool Call 循环）。
- 跑通端到端示例：`tool`（A 取数）→ `llm`（B 意图分析）→ `branch`（条件分支）→ `llm`（生成回复）。

### Phase 2：生态接入与工程加固

- 接入官方 MCP SDK，实现 `stdio` / `Streamable HTTP` 长连接管理与自动工具发现。
- 补齐 JSON Schema 参数校验、异常回传机制与 JSONL Trace 日志落盘。
- 建立轻量回归测试集（针对常见用户提问验证意图分类准确率与分支命中率）。

### Phase 3：体验升级与按需扩展

- 为最终回复节点增加流式输出（SSE / WebSocket），降低用户感知延迟。
- 增加 `http` 类型功能点配置，减少简单 API 查询编写胶水脚本的成本。
- 若未来出现需要多轮开放式探索的特殊分支，可在引擎层新增 `type: agent` 节点，按需通过 ACP 协议或 SDK 挂载外部重型 Agent，主链路继续保持极简轻量。

## 8. 参考技术规范

- [Agent Skills 开放规范（SKILL.md）](https://agentskills.io/specification)：Markdown + YAML Frontmatter 描述可复用技能与资源的行业标准。
- [Model Context Protocol (MCP) 架构概览](https://modelcontextprotocol.io/docs/2026-07-28/learn/architecture) 与 [MCP Tools 协议规范](https://modelcontextprotocol.io/specification/draft/server/tools)：标准化工具发现与调用协议。
- [Dotprompt 规范](https://google.github.io/dotprompt/)：Frontmatter 声明模型配置、输入输出 Schema 与模板正文的参考设计。
- [Anthropic：Building Effective Agents](https://www.anthropic.com/research/building-effective-agents)：Prompt Chaining 与 Routing（意图分支）架构模式参考。
- [Agent Client Protocol (ACP)](https://zed.dev/acp)：未来如需在局部节点接入外部重型 Agent 时的通用协议参考。
