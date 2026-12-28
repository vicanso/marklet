use std::collections::HashMap;

use super::types::{
    DiagnosticQuickFix, DiagnosticSeverity, DiagnosticTarget, ParsedWorkflow, StepDefinition,
    WorkflowDiagnostic,
};

/// Single-pass workflow diagnostic collector that indexes frontmatter key lines and step/prompt
/// lines so validators always attach authoritative `(target, field, fix)` metadata concisely.
pub(super) struct WorkflowDiagSink<'a> {
    wf: &'a ParsedWorkflow,
    frontmatter_lines: HashMap<String, u32>,
    diags: Vec<WorkflowDiagnostic>,
}

impl<'a> WorkflowDiagSink<'a> {
    pub(super) fn new(wf: &'a ParsedWorkflow) -> Self {
        let mut frontmatter_lines = HashMap::new();
        for (idx, line) in wf.raw_markdown.lines().enumerate().skip(1) {
            if idx as u32 >= wf.frontmatter_end_line {
                break;
            }
            if line.starts_with(' ') || line.starts_with('\t') {
                continue;
            }
            if let Some((raw_key, _)) = line.split_once(':') {
                let key = raw_key.trim();
                if !key.is_empty() && !key.starts_with('#') {
                    frontmatter_lines.entry(key.to_string()).or_insert(idx as u32);
                }
            }
        }
        Self {
            wf,
            frontmatter_lines,
            diags: Vec::new(),
        }
    }

    pub(super) fn finish(self) -> Vec<WorkflowDiagnostic> {
        self.diags
    }

    pub(super) fn frontmatter_line(&self, key: &str) -> u32 {
        if let Some(&line) = self.frontmatter_lines.get(key) {
            return line;
        }
        if key == "name" {
            return 1;
        }
        2.min(self.wf.frontmatter_end_line.saturating_sub(1))
    }

    pub(super) fn step_line(&self, step_id: &str, field: &str) -> u32 {
        if field == "prompt"
            && let Some(section) = self.wf.prompts.get(step_id)
        {
            return section.line;
        }
        self.wf.step_lines.get(step_id).copied().unwrap_or(1)
    }

    fn push_targeted(
        &mut self,
        line: u32,
        severity: DiagnosticSeverity,
        target: DiagnosticTarget,
        field: Option<&str>,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        self.diags.push(WorkflowDiagnostic::targeted(
            line, severity, code, msg, target, field,
        ));
        self.diags.last_mut().expect("pushed diagnostic")
    }

    pub(super) fn workflow_err(
        &mut self,
        field: &str,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        let line = self.frontmatter_line(field);
        self.push_targeted(
            line,
            DiagnosticSeverity::Error,
            DiagnosticTarget::Workflow,
            Some(field),
            code,
            msg,
        )
    }

    #[allow(dead_code)]
    pub(super) fn workflow_warn(
        &mut self,
        field: &str,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        let line = self.frontmatter_line(field);
        self.push_targeted(
            line,
            DiagnosticSeverity::Warning,
            DiagnosticTarget::Workflow,
            Some(field),
            code,
            msg,
        )
    }

    pub(super) fn start_err(
        &mut self,
        field: &str,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        let line = self.frontmatter_line(field);
        self.push_targeted(
            line,
            DiagnosticSeverity::Error,
            DiagnosticTarget::Start,
            Some(field),
            code,
            msg,
        )
    }

    pub(super) fn start_warn(
        &mut self,
        field: &str,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        let line = self.frontmatter_line(field);
        self.push_targeted(
            line,
            DiagnosticSeverity::Warning,
            DiagnosticTarget::Start,
            Some(field),
            code,
            msg,
        )
    }

    pub(super) fn output_err(
        &mut self,
        field: &str,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        let line = self.frontmatter_line(field);
        self.push_targeted(
            line,
            DiagnosticSeverity::Error,
            DiagnosticTarget::Output,
            Some(field),
            code,
            msg,
        )
    }

    pub(super) fn output_warn(
        &mut self,
        field: &str,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        let line = self.frontmatter_line(field);
        self.push_targeted(
            line,
            DiagnosticSeverity::Warning,
            DiagnosticTarget::Output,
            Some(field),
            code,
            msg,
        )
    }

    pub(super) fn source_err(
        &mut self,
        line: u32,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        self.diags.push(WorkflowDiagnostic::source(
            (line, 0, line, 80),
            DiagnosticSeverity::Error,
            code,
            msg,
        ));
        self.diags.last_mut().expect("pushed diagnostic")
    }

    pub(super) fn source_warn(
        &mut self,
        line: u32,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        self.diags.push(WorkflowDiagnostic::source(
            (line, 0, line, 80),
            DiagnosticSeverity::Warning,
            code,
            msg,
        ));
        self.diags.last_mut().expect("pushed diagnostic")
    }

    pub(super) fn step_err(
        &mut self,
        step_id: &str,
        field: &str,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        if step_id.trim().is_empty() {
            let line = self.step_line(step_id, field);
            return self
                .workflow_err("steps", code, msg)
                .at_line(line);
        }
        let line = self.step_line(step_id, field);
        self.push_targeted(
            line,
            DiagnosticSeverity::Error,
            DiagnosticTarget::Step {
                step_id: step_id.to_string(),
            },
            Some(field),
            code,
            msg,
        )
    }

    pub(super) fn step_warn(
        &mut self,
        step_id: &str,
        field: &str,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        if step_id.trim().is_empty() {
            let line = self.step_line(step_id, field);
            return self
                .workflow_warn("steps", code, msg)
                .at_line(line);
        }
        let line = self.step_line(step_id, field);
        self.push_targeted(
            line,
            DiagnosticSeverity::Warning,
            DiagnosticTarget::Step {
                step_id: step_id.to_string(),
            },
            Some(field),
            code,
            msg,
        )
    }

    pub(super) fn step<'s, 'step>(
        &'s mut self,
        step: &'step StepDefinition,
    ) -> StepDiag<'s, 'step, 'a> {
        StepDiag { step, sink: self }
    }
}

pub(super) struct StepDiag<'s, 'step, 'a> {
    pub(super) step: &'step StepDefinition,
    sink: &'s mut WorkflowDiagSink<'a>,
}

impl<'s, 'step, 'a> StepDiag<'s, 'step, 'a> {
    pub(super) fn err(
        &mut self,
        field: &str,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        self.sink.step_err(&self.step.id, field, code, msg)
    }

    pub(super) fn warn(
        &mut self,
        field: &str,
        code: &str,
        msg: impl Into<String>,
    ) -> &mut WorkflowDiagnostic {
        self.sink.step_warn(&self.step.id, field, code, msg)
    }

    pub(super) fn disallow(&mut self, yaml_field_label: &str) -> &mut WorkflowDiagnostic {
        let step_id = self.step.id.clone();
        let step_type = self.step.step_type.as_str();
        let d = self.err(
            "disallowed_fields",
            "STEP_FIELD_NOT_ALLOWED",
            format!("Field `{yaml_field_label}` is not allowed on `type: {step_type}` steps"),
        );
        d.with_fix(DiagnosticQuickFix::RemoveDisallowedFields {
            step_id: if step_id.trim().is_empty() {
                None
            } else {
                Some(step_id)
            },
        })
    }

    pub(super) fn mcp_unavailable(
        &mut self,
        field: &str,
        server_prefix: &str,
        tool_ref: &str,
    ) -> &mut WorkflowDiagnostic {
        let step_id = &self.step.id;
        let d = self.warn(
            field,
            "MCP_SERVER_UNAVAILABLE",
            format!(
                "Step `{step_id}` references MCP server `{server_prefix}` (`{tool_ref}`), which currently has no loaded tools (check MCP server status or reconnect)"
            ),
        );
        d.with_fix(DiagnosticQuickFix::ReconnectMcp {
            server_name: server_prefix.to_string(),
        })
    }

    pub(super) fn a2a_unknown_skill(
        &mut self,
        field: &str,
        peer_prefix: &str,
        tool_ref: &str,
    ) -> &mut WorkflowDiagnostic {
        let step_id = &self.step.id;
        self.warn(
            field,
            "UNKNOWN_A2A_PEER_TOOL",
            format!(
                "Step `{step_id}` references A2A peer `{peer_prefix}` skill (`{tool_ref}`), which has no cached skills yet (refresh peer or check connectivity)"
            ),
        )
    }
}
