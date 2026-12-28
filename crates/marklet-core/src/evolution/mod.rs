pub(crate) mod approval_chat;
pub mod candidate;
pub mod escalation;
pub mod model_resolution;
pub mod promote;
pub mod su_chat;
pub mod tools;
pub mod types;
pub mod verify;

pub use candidate::{
    apply_candidate_changes, candidate_dir_path, collect_workspace_mutable_files,
    compute_files_fingerprint, compute_unified_diff, delete_candidate_file, discard_candidate,
    get_candidate, is_mutable_rel_path, normalize_rel_path, read_candidate_file, stage_candidate,
    write_candidate_files,
};
pub use escalation::{
    approve_candidate_escalation, compute_escalation_fingerprint, detect_candidate_escalations,
    detect_escalations_between_tools,
};
pub use model_resolution::{is_chat_model_ready, resolve_evolution_chat_model};
pub use promote::{
    create_manual_revision, get_revision, list_revisions, promote_candidate,
    stage_revert_candidate,
};
pub use crate::config::workflow::is_builtin_workflow_name;
pub use su_chat::{
    format_evolve_approval_chat_message, format_evolve_finished_chat_message,
    format_evolve_human_input_chat_message, format_workspace_query_finished_chat_message,
    parse_su_command, resolve_workspace_workflow_name, send_evolve_chat_notification,
    validate_evolve_notify_tool, ParsedSuCommand,
};
pub use types::{
    CandidateDetail, CandidateFileDiff, CandidateStatus, CandidateVerificationReport,
    EscalationItem, EscalationKind, EscalationReport, FileChangeKind, RevertMode, RevisionDetail,
    RevisionKind, RevisionSummary, VerifyCandidateOptions, BUILTIN_EVOLVE_WORKFLOW_NAME,
    BUILTIN_QUERY_WORKSPACE_WORKFLOW_NAME, BUILTIN_REVERT_WORKFLOW_NAME,
    DEFAULT_MAX_REVISIONS_PER_WORKSPACE,
};
pub use verify::verify_candidate;
