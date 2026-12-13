mod commands;
mod eval_cmd;
mod run_cmd;

use std::path::PathBuf;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

unsafe extern "C" {
    fn mi_collect(force: bool);
}

use clap::{Parser, Subcommand};
use marklet_core::registry::mcp::run_demo_mcp_stdio_server;
use marklet_daemon::default_daemon_port;

use commands::{
    cmd_approve, cmd_check, cmd_human_input, cmd_index, cmd_migrate_jobs, cmd_runs, cmd_schema,
    cmd_serve, cmd_sessions, cmd_test, cmd_trace, cmd_types,
};
use eval_cmd::cmd_eval;
use run_cmd::cmd_run;

#[derive(Parser)]
#[command(name = "marklet", version, about = "Lightweight Markdown Workflow Agent Engine CLI & Daemon")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Start the persistent local HTTP + SSE workflow engine daemon
    Serve {
        #[arg(long, default_value_t = default_daemon_port())]
        port: u16,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Execute a Markdown workflow (delegates to local daemon when online, else runs directly)
    Run {
        workflow: String,
        #[arg(long, default_value = "{}")]
        input: String,
        #[arg(long, hide = true)]
        session: Option<String>,
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        conversation_key: Option<String>,
        /// Seed upstream outputs from an existing trace ID (requires `--from-step`)
        #[arg(long)]
        from_run: Option<String>,
        /// Resume debug execution starting at this step ID (requires `--from-run`)
        #[arg(long)]
        from_step: Option<String>,
        #[arg(long)]
        no_interactive: bool,
        #[arg(long)]
        json: bool,
    },
    /// Validate models.yaml, tools.yaml, and all workflows/*.md statically
    Check {
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Generate TypeScript declarations (<workspace>/scripts/marklet-env.d.ts)
    Types {
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Export built-in JSON Schemas for Marklet YAML configs and workflow frontmatter
    Schema {
        /// Optional target (`workspace`, `models`, `connections`, `tools`, `workflow`)
        #[arg(long)]
        target: Option<String>,
        /// Output directory to write `*.schema.json` files (prints JSON to stdout when omitted)
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Execute sealed workflow test cases
    Test {
        /// Optional workflow name or file stem
        workflow: Option<String>,
        #[arg(short, long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        case: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Execute live read-only workflow eval suites (with side-effect interception)
    Eval {
        /// Optional workflow name or file stem
        workflow: Option<String>,
        #[arg(short, long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        case: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List recent top-level runs recorded in the local store
    Runs {
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        origin: Option<String>,
        #[arg(long)]
        include_debug: bool,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Deprecated alias for `marklet runs`
    #[command(hide = true)]
    Sessions {
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        origin: Option<String>,
        #[arg(long)]
        include_debug: bool,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Inspect full step-by-step execution trace for a run
    Trace {
        trace_id: String,
    },
    /// Approve or reject a pending tool call on a running daemon
    Approve {
        approval_id: String,
        #[arg(long)]
        reject: bool,
        #[arg(long)]
        reason: Option<String>,
        #[arg(long)]
        args: Option<String>,
    },
    /// Submit values for a pending human input step on a running daemon
    Input {
        request_id: String,
        #[arg(long)]
        json: String,
    },
    /// Migrate legacy scheduled jobs in config/schedules.yaml into Workflows
    MigrateJobs {
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Build or refresh Knowledge Base indexes for a workspace
    Index {
        #[arg(long)]
        connection: Option<String>,
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Run the built-in CRM & Ops stdio MCP demo server
    McpDemo,
}

#[tokio::main]
async fn main() {
    marklet_core::memory::register_allocator_reclaim_hook(|| unsafe {
        mi_collect(true);
    });
    marklet_core::ensure_tls_provider();
    let cli = Cli::parse();
    let res = match cli.command {
        Commands::Serve {
            port,
            host,
            workspace,
        } => cmd_serve(host, port, workspace).await,
        Commands::Run {
            workflow,
            input,
            session,
            workspace,
            conversation_key,
            from_run,
            from_step,
            no_interactive,
            json,
        } => {
            cmd_run(
                workflow,
                input,
                session,
                workspace,
                conversation_key,
                from_run,
                from_step,
                no_interactive,
                json,
            )
            .await
        }
        Commands::Check { workspace } => cmd_check(workspace).await,
        Commands::Types { workspace } => cmd_types(workspace),
        Commands::Schema { target, out } => cmd_schema(target, out),
        Commands::Test {
            workflow,
            workspace,
            case,
            json,
        } => cmd_test(workflow, workspace, case, json).await,
        Commands::Eval {
            workflow,
            workspace,
            case,
            model,
            json,
        } => cmd_eval(workflow, workspace, case, model, json).await,
        Commands::Runs {
            workspace,
            status,
            origin,
            include_debug,
            limit,
        } => cmd_runs(workspace, status, origin, include_debug, limit).await,
        Commands::Sessions {
            workspace,
            status,
            origin,
            include_debug,
            limit,
        } => cmd_sessions(workspace, status, origin, include_debug, limit).await,
        Commands::Trace { trace_id } => cmd_trace(&trace_id).await,
        Commands::Approve {
            approval_id,
            reject,
            reason,
            args,
        } => cmd_approve(&approval_id, !reject, reason, args).await,
        Commands::Input { request_id, json } => cmd_human_input(&request_id, &json).await,
        Commands::MigrateJobs { workspace } => cmd_migrate_jobs(workspace),
        Commands::Index {
            connection,
            workspace,
        } => cmd_index(connection, workspace).await,
        Commands::McpDemo => run_demo_mcp_stdio_server().await,
    };

    if let Err(err) = res {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}
