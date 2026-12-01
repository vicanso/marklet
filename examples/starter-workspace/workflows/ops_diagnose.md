---
name: ops_diagnose
description: 运维告警采集、严重级别分类与受控服务重启自愈工作流
model: mock-smart
max_tool_steps: 4
input_schema:
  type: object
  properties:
    service:
      type: string
      title: 服务名称
      default: checkout-api
      description: 需要诊断的微服务名
    symptom:
      type: string
      title: 告警现象
      default: P99 延迟飙升至 1840ms，CPU 持续超过 90%
      description: 监控告警或值班反馈的现象
  required: ["service", "symptom"]
steps:
  - id: fetch_metrics
    type: tool
    tool: check_service_metrics
    args:
      service: "{{input.service}}"

  - id: diagnose_root_cause
    type: llm
    output_schema:
      type: object
      properties:
        severity:
          type: string
          enum: ["healthy", "degraded", "critical"]
        summary:
          type: string
      required: ["severity", "summary"]
      additionalProperties: false

  - id: route_ops
    type: branch
    on: "{{steps.diagnose_root_cause.output.severity}}"
    cases:
      critical: auto_remediate
      degraded: auto_remediate
      default: report_healthy

  - id: auto_remediate
    type: llm
    terminal: true
    tools: ["crm.restart_service"]

  - id: report_healthy
    type: llm
    terminal: true
---

## diagnose_root_cause
你是站点可靠性工程师（SRE）。请根据实时指标和告警现象判断服务健康级别。
- 告警现象：{{input.symptom}}
- 服务指标：{{steps.fetch_metrics.output}}

## auto_remediate
服务当前存在异常。请调用 `crm.restart_service` 对服务执行受控重启（需要人工审批），并在完成后输出排查总结与建议。
- 服务指标：{{steps.fetch_metrics.output}}
- 诊断结论：{{steps.diagnose_root_cause.output}}

## report_healthy
服务指标处于正常范围内。请整理当前指标摘要并回复确认无需变更。
- 服务指标：{{steps.fetch_metrics.output}}
- 诊断结论：{{steps.diagnose_root_cause.output}}
