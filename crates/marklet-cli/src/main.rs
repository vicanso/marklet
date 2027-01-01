mod commands;
mod eval_cmd;
mod evolve_cmd;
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
    cmd_approve, cmd_check, cmd_export, cmd_hub_agents, cmd_hub_allow, cmd_hub_revoke,
    cmd_human_input, cmd_identity_init, cmd_identity_show, cmd_import, cmd_index,
    cmd_migrate_jobs, cmd_relay, cmd_runs, cmd_schema, cmd_serve, cmd_sessions, cmd_test,
    cmd_trace, cmd_types, cmd_widget_list, cmd_widget_reload, cmd_widget_remove,
    cmd_widget_upsert,
};
use eval_cmd::cmd_eval;
use evolve_cmd::{
    cmd_evolve, cmd_revisions_list, cmd_revisions_revert, cmd_revisions_show,
    cmd_revisions_snapshot, CliRevertMode,
};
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
        /// Optional external gateway bind host (overrides `<marklet_home>/config/gateway.yaml`)
        #[arg(long)]
        gateway_host: Option<String>,
        /// Optional external gateway bind port (overrides `<marklet_home>/config/gateway.yaml`)
        #[arg(long)]
        gateway_port: Option<u16>,
        /// Optional outbound Hub/Relay base URL (overrides `<marklet_home>/config/gateway.yaml` `hub.url` / `relay.url`)
        #[arg(long, alias = "relay-url")]
        hub_url: Option<String>,
        /// Optional node `agent_id` override (defaults to `gateway.yaml` `agent_id` or `identity.json`)
        #[arg(long)]
        agent_id: Option<String>,
        /// Optional outbound Relay legacy daemon bearer token (overrides `gateway.yaml` `relay.token`)
        #[arg(long)]
        relay_token: Option<String>,
    },
    /// Start the unified WS+PKI Hub / store-and-forward Relay service
    Relay {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = marklet_core::config::gateway::DEFAULT_RELAY_PORT)]
        port: u16,
        /// Optional relay YAML configuration file
        #[arg(long)]
        config: Option<PathBuf>,
        /// Optional SQLite database path for Hub persistence (uses a temporary DB when omitted)
        #[arg(long)]
        db: Option<PathBuf>,
        /// Hub PKI admin bearer token (or set MARKLET_HUB_ADMIN_TOKEN)
        #[arg(long)]
        admin_token: Option<String>,
        /// Legacy daemon peer bearer token (or set MARKLET_RELAY_DAEMON_TOKEN)
        #[arg(long)]
        daemon_token: Option<String>,
        /// Expiring inbox task TTL (e.g. 24h, 30m, 5s)
        #[arg(long)]
        task_ttl: Option<String>,
        /// Heartbeat timeout before connected daemon is marked offline (e.g. 30s)
        #[arg(long)]
        heartbeat_timeout: Option<String>,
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
        /// Read system clipboard text and merge/map it into workflow input
        #[arg(long)]
        clipboard: bool,
        /// Target input field name for `--clipboard` plain text (auto-inferred when omitted)
        #[arg(long)]
        clipboard_field: Option<String>,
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
    /// Export a portable workspace blueprint (configs, workflows, scripts, panels, prompts)
    Export {
        #[arg(long)]
        workspace: Option<PathBuf>,
        /// Destination `.json` bundle file or directory
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Import a workspace blueprint into a local directory and optionally register it
    Import {
        /// Path to exported `.json` pack file or directory
        pack: PathBuf,
        /// Target workspace directory (defaults to `<marklet_home>/workspaces/<slug>`)
        #[arg(long)]
        into: Option<PathBuf>,
        /// Display name used when registering the workspace
        #[arg(long)]
        name: Option<String>,
        /// Allow unpacking into a non-empty target directory
        #[arg(long)]
        force: bool,
        /// Skip registering the imported workspace with daemon/state.db
        #[arg(long)]
        no_register: bool,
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
    /// Manage this node's Ed25519 cryptographic identity
    Identity {
        #[command(subcommand)]
        action: IdentityCommands,
    },
    /// Evolve a workflow using the Built-in Workflow (`builtin.evolve_workflow`) with isolated verification
    Evolve {
        workflow: String,
        #[arg(long)]
        requirement: String,
        #[arg(long)]
        from_run: Option<String>,
        #[arg(long)]
        sample_input: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        feedback: Option<String>,
        #[arg(long)]
        gap_query: Option<String>,
        #[arg(long)]
        no_interactive: bool,
        #[arg(long)]
        json: bool,
    },
    /// Inspect, snapshot, and safely revert workspace Revisions
    Revisions {
        #[command(subcommand)]
        action: RevisionCommands,
    },
    /// Manage enrolled peer PKI keys and status on a Marklet Hub
    Hub {
        #[command(subcommand)]
        action: HubCommands,
    },
    /// Manage macOS custom widget cards (`ctx.widgets`) and refresh widget timelines
    Widget {
        #[command(subcommand)]
        action: WidgetCommands,
    },
}

#[derive(Subcommand)]
enum WidgetCommands {
    /// List published custom widget cards
    List {
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Publish or update a custom widget card from a JSON file (or `-` for stdin)
    Upsert {
        widget_id: String,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Remove a custom widget card
    Remove {
        widget_id: String,
        #[arg(long)]
        workspace: Option<String>,
    },
    /// Rebuild the widget snapshot and notify macOS WidgetKit timelines
    Reload,
}

#[derive(Subcommand)]
enum RevisionCommands {
    /// List immutable workspace Revisions
    List {
        #[arg(long)]
        workflow: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Show detailed diffs and file manifest for a Revision
    Show {
        revision_id: String,
        #[arg(long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Create a manual workspace Revision snapshot
    Snapshot {
        #[arg(long)]
        workflow: Option<String>,
        #[arg(long)]
        summary: Option<String>,
        #[arg(long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Stage and validate a Candidate reverting a Revision (pass --yes to promote immediately)
    Revert {
        revision_id: String,
        #[arg(long, value_enum, default_value_t = CliRevertMode::UndoRevision)]
        mode: CliRevertMode,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        workspace: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum HubCommands {
    /// Enroll or rotate an active Ed25519 agent public key on the Hub
    Allow {
        agent_id: String,
        #[arg(long)]
        public_key: String,
        #[arg(long)]
        display_name: Option<String>,
        #[arg(long)]
        hub_url: Option<String>,
        #[arg(long)]
        admin_token: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Revoke an agent's Ed25519 public key on the Hub immediately
    Revoke {
        agent_id: String,
        #[arg(long)]
        hub_url: Option<String>,
        #[arg(long)]
        admin_token: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List enrolled agents and online status from the Hub PKI directory
    Agents {
        #[arg(long)]
        hub_url: Option<String>,
        #[arg(long)]
        admin_token: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum IdentityCommands {
    /// Generate or rotate `<marklet_home>/identity/` Ed25519 keypair
    Init {
        #[arg(long)]
        agent_id: Option<String>,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Print this node's agent_id, Base64 public key, and SHA-256 fingerprint
    Show {
        #[arg(long)]
        json: bool,
    },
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
            gateway_host,
            gateway_port,
            hub_url,
            agent_id,
            relay_token,
        } => {
            cmd_serve(
                host,
                port,
                workspace,
                gateway_host,
                gateway_port,
                hub_url,
                agent_id,
                relay_token,
            )
            .await
        }
        Commands::Relay {
            host,
            port,
            config,
            db,
            admin_token,
            daemon_token,
            task_ttl,
            heartbeat_timeout,
        } => {
            cmd_relay(
                host,
                port,
                config,
                db,
                admin_token,
                daemon_token,
                task_ttl,
                heartbeat_timeout,
            )
            .await
        }
        Commands::Run {
            workflow,
            input,
            session,
            workspace,
            conversation_key,
            from_run,
            from_step,
            clipboard,
            clipboard_field,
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
                clipboard,
                clipboard_field,
                no_interactive,
                json,
            )
            .await
        }
        Commands::Check { workspace } => cmd_check(workspace).await,
        Commands::Types { workspace } => cmd_types(workspace),
        Commands::Schema { target, out } => cmd_schema(target, out),
        Commands::Export { workspace, out } => cmd_export(workspace, out),
        Commands::Import {
            pack,
            into,
            name,
            force,
            no_register,
        } => cmd_import(pack, into, name, force, no_register).await,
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
        Commands::Identity { action } => match action {
            IdentityCommands::Init {
                agent_id,
                force,
                json,
            } => cmd_identity_init(agent_id, force, json),
            IdentityCommands::Show { json } => cmd_identity_show(json).await,
        },
        Commands::Evolve {
            workflow,
            requirement,
            from_run,
            sample_input,
            model,
            workspace,
            feedback,
            gap_query,
            no_interactive,
            json,
        } => {
            cmd_evolve(
                workflow,
                requirement,
                from_run,
                sample_input,
                model,
                workspace,
                feedback,
                gap_query,
                no_interactive,
                json,
            )
            .await
        }
        Commands::Revisions { action } => match action {
            RevisionCommands::List {
                workflow,
                limit,
                workspace,
                json,
            } => cmd_revisions_list(workflow, limit, workspace, json).await,
            RevisionCommands::Show {
                revision_id,
                workspace,
                json,
            } => cmd_revisions_show(revision_id, workspace, json).await,
            RevisionCommands::Snapshot {
                workflow,
                summary,
                workspace,
                json,
            } => cmd_revisions_snapshot(workflow, summary, workspace, json).await,
            RevisionCommands::Revert {
                revision_id,
                mode,
                yes,
                workspace,
                json,
            } => cmd_revisions_revert(revision_id, mode, yes, workspace, json).await,
        },
        Commands::Hub { action } => match action {
            HubCommands::Allow {
                agent_id,
                public_key,
                display_name,
                hub_url,
                admin_token,
                json,
            } => cmd_hub_allow(&agent_id, &public_key, display_name, hub_url, admin_token, json).await,
            HubCommands::Revoke {
                agent_id,
                hub_url,
                admin_token,
                json,
            } => cmd_hub_revoke(&agent_id, hub_url, admin_token, json).await,
            HubCommands::Agents {
                hub_url,
                admin_token,
                json,
            } => cmd_hub_agents(hub_url, admin_token, json).await,
        },
        Commands::Widget { action } => match action {
            WidgetCommands::List { workspace, json } => cmd_widget_list(workspace, json).await,
            WidgetCommands::Upsert {
                widget_id,
                file,
                workspace,
                json,
            } => cmd_widget_upsert(&widget_id, &file, workspace, json).await,
            WidgetCommands::Remove {
                widget_id,
                workspace,
            } => cmd_widget_remove(&widget_id, workspace).await,
            WidgetCommands::Reload => cmd_widget_reload().await,
        },
    };

    if let Err(err) = res {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn cli_parses_evolve_and_revisions_subcommands() {
        let cli = Cli::try_parse_from([
            "marklet",
            "evolve",
            "after_sale_qa",
            "--requirement",
            "Handle refund edge cases",
            "--from-run",
            "trc_123",
            "--sample-input",
            "{\"order_id\":\"ORD-1\"}",
            "--model",
            "mock-smart",
            "--workspace",
            "/tmp/ws",
            "--json",
        ])
        .expect("parse evolve");
        match cli.command {
            Commands::Evolve {
                workflow,
                requirement,
                from_run,
                sample_input,
                model,
                workspace,
                json,
                ..
            } => {
                assert_eq!(workflow, "after_sale_qa");
                assert_eq!(requirement, "Handle refund edge cases");
                assert_eq!(from_run.as_deref(), Some("trc_123"));
                assert_eq!(sample_input.as_deref(), Some("{\"order_id\":\"ORD-1\"}"));
                assert_eq!(model.as_deref(), Some("mock-smart"));
                assert_eq!(workspace, Some(PathBuf::from("/tmp/ws")));
                assert!(json);
            }
            _ => panic!("expected Evolve command"),
        }

        let rev_list = Cli::try_parse_from([
            "marklet",
            "revisions",
            "list",
            "--workflow",
            "after_sale_qa",
            "--limit",
            "10",
            "--workspace",
            "/tmp/ws",
            "--json",
        ])
        .expect("parse revisions list");
        assert!(matches!(
            rev_list.command,
            Commands::Revisions {
                action: RevisionCommands::List { limit: 10, json: true, .. }
            }
        ));

        let rev_show = Cli::try_parse_from([
            "marklet",
            "revisions",
            "show",
            "rev_abc",
            "--workspace",
            "/tmp/ws",
            "--json",
        ])
        .expect("parse revisions show");
        assert!(matches!(
            rev_show.command,
            Commands::Revisions {
                action: RevisionCommands::Show { .. }
            }
        ));

        let rev_snap = Cli::try_parse_from([
            "marklet",
            "revisions",
            "snapshot",
            "--workflow",
            "after_sale_qa",
            "--summary",
            "Manual save",
            "--workspace",
            "/tmp/ws",
            "--json",
        ])
        .expect("parse revisions snapshot");
        assert!(matches!(
            rev_snap.command,
            Commands::Revisions {
                action: RevisionCommands::Snapshot { .. }
            }
        ));

        let rev_revert = Cli::try_parse_from([
            "marklet",
            "revisions",
            "revert",
            "rev_abc",
            "--mode",
            "restore_snapshot",
            "--yes",
            "--workspace",
            "/tmp/ws",
            "--json",
        ])
        .expect("parse revisions revert");
        assert!(matches!(
            rev_revert.command,
            Commands::Revisions {
                action: RevisionCommands::Revert {
                    mode: CliRevertMode::RestoreSnapshot,
                    yes: true,
                    json: true,
                    ..
                }
            }
        ));

        let w_up = Cli::try_parse_from([
            "marklet",
            "widget",
            "upsert",
            "todos",
            "--file",
            "card.json",
            "--workspace",
            "starter",
            "--json",
        ])
        .expect("parse widget upsert");
        assert!(matches!(
            w_up.command,
            Commands::Widget {
                action: WidgetCommands::Upsert { json: true, .. }
            }
        ));
    }
}
