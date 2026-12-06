# Marklet

<p align="center">
  <img src="./assets/icon.png" width="72" alt="Marklet 图标" />
</p>

<p align="center">
  <strong>本地优先的桌面工作台与工作流引擎 — 通过可组合的 Markdown 工作流，以确定性优先的控制流编排工具、模型与人工输入。</strong>
</p>

<p align="center">
  <a href="./README.md">English</a> | 简体中文
</p>

<p align="center">
  <a href="https://github.com/vicanso/marklet/releases"><img src="https://img.shields.io/badge/version-v0.1.0-blue.svg" alt="Version"></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/rust-2024%20edition-orange.svg" alt="Rust 2024"></a>
  <a href="#快速上手"><img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey.svg" alt="Platform"></a>
  <a href="./docs/specs/phase-5-connections-and-sandbox.md"><img src="https://img.shields.io/badge/MCP-stdio%20%26%20Streamable%20HTTP-blueviolet.svg" alt="MCP"></a>
</p>

---

**Marklet** 将纯 Rust 工作流引擎、本地 HTTP/SSE 守护进程、NSH 原生桌面工作台与独立 CLI 集成在同一工程中。面向短上下文、高频次的自动化与问答场景，每条工作流都定义在单个可读的 `.md` 文件里：确定性步骤取数、结构化 LLM 输出识别意图、**条件分支 / 结束运行**控制流确定路由，高风险副作用调用则在**人工审批**或**人工输入**节点处暂停等待确认。

## 核心特性

- **Markdown 即工作流与双栏可视化编排** — 用单个 `.md` 文件声明 YAML Frontmatter 与 `## <step_id>` 节点正文（也支持无 `steps` 的单 Prompt 工作流）；工作台提供「可视化 | 源码」与「配置 | 调试」双栏结构，并以缩进流程树呈现分支、报错兜底与嵌套状态。
- **确定性优先编排与步骤修饰符** — 组合 `tool`（调用工具）、`llm`（AI 处理）、`workflow`（调用工作流）和 `input`（人工输入）动作步骤，以及 `branch`（条件分支 Case Map）与 `end`（结束运行）控制步骤；统一叠加 `foreach` 并发分片、`checkpoint_key` 断点防重、`retry`、`timeout`、`on_error`、`set_state`、`max_visits` / `on_limit` 循环预算和并发分组。
- **受控连接、临时 SQL 查询与引用校验** — 声明工作区**连接**（`http`、`sql` 支持 SQLite/Turso/PostgreSQL/MySQL、`files` 与支持中文 BM25 + 向量混合检索的**知识库**）；支持按白名单开启带 `sqlparser` AST 校验与不可见敏感列裁剪的只读临时 SQL 查询，并由引擎校验回答中的 `[S<n>]` 来源引用。
- **安全工具与二级脚本 KV 缓存** — 支持 `bash`、`http`、`sql`、`ts`（默认内置 QuickJS 沙箱或显式 Host 运行时）、内置工具、连接生成工具及 `stdio` / `streamable_http` MCP 服务；脚本与面板可通过 `ctx.kv` 读写本地缓存或带降级策略的 Redis / Redis Cluster。
- **人工介入、执行主体与多轮对话** — 审批暂停时支持审阅并修改工具参数；通过 `config/actors.yaml` 分组与 `allowed_actors` 控制访问权限；支持多轮**对话**与按序排队（FIFO `Queued`）串行执行。
- **封闭测试、真实评测与知识缺口** — 通过 `workflows/<name>.test.yaml` 声明封闭 Mock 测试用例（`marklet test`），通过 `workflows/<name>.eval.yaml` 对真实模型和只读连接执行副作用拦截评测（`marklet eval`），并将负面反馈或空检索聚合为**知识缺口**以便人工审核回写知识库。
- **自动运行、系统托盘与工作区面板** — 支持有序时间规则定时、Webhook、文件监听触发工作流，托管**后台服务**进程；支持系统托盘实时展示运行与待处理状态，并可在工作台右侧停靠沙箱化的 NSH-TSX **工作区面板**。

## 工作流示例

```markdown
---
name: after_sale_qa
description: 订单取数、意图分支与受控退款审批演示工作流
model: mock-smart
max_tool_steps: 4
input_schema:
  type: object
  properties:
    order_id: { type: string, default: ORD-2026001 }
    question: { type: string, default: "我收到的键盘有按键异响，想申请全额退款" }
  required: ["order_id", "question"]
steps:
  - id: fetch_data
    type: tool
    tool: query_order_db
    args:
      order_id: "{{input.order_id}}"

  - id: analyze_intent
    type: llm
    output_schema:
      type: object
      properties:
        intent: { type: string, enum: ["refund", "logistics", "other"] }
      required: ["intent"]
      additionalProperties: false

  - id: route
    type: branch
    on: "{{steps.analyze_intent.output.intent}}"
    cases:
      refund: handle_refund
      default: handle_other

  - id: handle_refund
    type: llm
    terminal: true
    tools: ["crm.get_refund_policy", "crm.issue_refund"]

  - id: handle_other
    type: llm
    terminal: true
---

## analyze_intent
请结合用户提问与订单数据判断意图，按 JSON Schema 返回。
- 用户提问：{{input.question}}
- 订单数据：{{steps.fetch_data.output}}

## handle_refund
先调用 `crm.get_refund_policy` 查询退款规则；符合条件时调用 `crm.issue_refund`（会暂停等待人工审批）并用简洁 Markdown 回复。

## handle_other
基于以下订单数据直接解答用户问题：{{steps.fetch_data.output}}
```

## 快速上手

### 安装与运行

- **桌面端与独立 CLI** — 前往 [GitHub Releases](https://github.com/vicanso/marklet/releases) 下载对应平台产物：
  - **macOS**：已签名并经 Apple 公证的通用架构（`arm64` + `x86_64`）`.dmg` / `.tar.gz` 桌面安装包，以及独立 `marklet` CLI。
  - **Linux / Windows**：桌面端压缩包（`marklet-linux-*.tar.gz`、`marklet-windows-*.zip`）及启用了 `sql-remote`（支持 SQLite/Turso、PostgreSQL、MySQL）的独立 `marklet` CLI 二进制。
- **开箱体验** — 首次启动桌面应用会自动初始化包含内置模拟模型工作流（`after_sale_qa`、`ops_diagnose`）的 Starter 工作区，无需预先配置 API Key 即可一键运行并体验审批暂停与恢复流程。

### 常用 CLI 命令

```bash
# 静态校验 config/*.yaml 与 workflows/*.md
marklet check --workspace ./examples/starter-workspace

# 运行工作流（本地守护进程在线时自动委托执行，否则直接执行）
marklet run after_sale_qa --workspace ./examples/starter-workspace \
  --input '{"order_id":"ORD-2026001","question":"申请退款"}'

# 执行封闭测试用例与只读真实评测集
marklet test --workspace ./examples/starter-workspace
marklet eval --workspace ./examples/data-qa-workspace

# 查看运行记录、步骤明细及处理审批 / 人工输入
marklet runs
marklet trace <trace_id>
marklet approve <approval_id>
marklet input <request_id> --json '{"confirm":true}'

# 更新知识库索引、生成 TS 类型声明或启动本地 HTTP/SSE 守护进程
marklet index --workspace ./examples/data-qa-workspace
marklet types --workspace ./examples/starter-workspace
marklet serve --port 41990
```

### 从源码构建与开发

依赖 Rust（2024 edition，`1.100.0` 及以上工具链）与 [NSH](https://github.com/longbridge/nsh) 桌面框架。

```bash
# 使用隔离开发目录启动热重载桌面工作台
make dev

# 依次执行 Rust 检查、NSH 类型检查及示例工作区静态校验
make check

# 运行全部 Rust 测试与无头 UI 端到端测试
make test

# 编译 Release 版独立 CLI（含 sql-remote）或打包完整桌面应用 + CLI
make cli
make bundle
```

## 工作区与仓库结构

单个工作区以纯文本配置文件与本地 Turso SQLite 运行记录协同工作：

```text
<workspace>/
├── config/
│   ├── workspace.yaml      # 时区与周起始配置
│   ├── models.yaml         # 对话与向量嵌入模型及默认模型
│   ├── connections.yaml    # HTTP、SQL、本地文件与知识库连接
│   ├── tools.yaml          # Bash、HTTP、SQL、TS 工具与 MCP 服务（或 config/tools/*.yaml）
│   └── actors.yaml         # 执行主体权限分组
├── workflows/
│   ├── *.md                # 可执行 Markdown 工作流
│   ├── *.test.yaml         # 封闭 Mock 测试用例
│   └── *.eval.yaml         # 真实模型只读评测集
├── prompts/                # 可复用 Prompt 片段（{{> name}}）
├── panels/                 # 可停靠在工作台侧边栏的沙箱化 NSH-TSX 工作区面板
└── scripts/                # TypeScript 工具模块与 marklet-env.d.ts 类型声明
```

代码仓库模块划分：

- [crates/marklet-core](./crates/marklet-core) — 配置解析、工作流引擎与步骤修饰符、AST 校验 SQL 与混合检索知识库、QuickJS 沙箱、Redis/本地 KV 引擎及工作区面板运行时。
- [crates/marklet-daemon](./crates/marklet-daemon) — 常驻 HTTP/SSE 守护进程、定时规则调度、Webhook/文件监听触发器与后台服务监管。
- [crates/marklet-cli](./crates/marklet-cli) — 独立 `marklet` CLI 命令行工具。
- [ext/marklet-native](./ext/marklet-native) — 桥接 Rust 引擎守护进程与 NSH TSX 桌面界面的原生扩展模块。
- [App.tsx](./App.tsx) 与 [src/](./src) — 桌面工作台界面、可视化工作流编排器、运行详情视图、测试/评测面板与工作区面板宿主。
- [examples/starter-workspace](./examples/starter-workspace) 与 [examples/data-qa-workspace](./examples/data-qa-workspace) — 入门演示、临时 SQL 查询、知识库检索与评测示例工作区。

## 相关文档

| 文档 | 说明 |
| :--- | :--- |
| [CONTEXT.md](./CONTEXT.md) | 领域术语规范与禁用词汇表 |
| [DESIGN.md](./DESIGN.md) | 视觉规范、渐进式披露原则、动效清单与双语界面词表 |
| [docs/specs/README.md](./docs/specs/README.md) | Phase 0–10 实现规格索引与核心架构决策汇总 |
| [docs/adr/](./docs/adr) | 架构决策记录（`0001`–`0013`） |
| [markdown_workflow_agent_design.md](./markdown_workflow_agent_design.md) | 初始架构设计与技术方案 |
