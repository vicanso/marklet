use sqlparser::ast::{
    Function, FunctionArg, FunctionArgExpr, FunctionArgumentClause, FunctionArguments, Ident,
    ObjectName, ObjectNamePart, WindowType,
};

use super::sql_adhoc_ast::{validate_query, CteEnv, SelectScope, SourceColumns, ValidationCtx};
use super::sql_adhoc_expr::validate_expr;

const DENIED_FUNCTIONS: &[&str] = &[
    "pg_sleep",
    "pg_read_file",
    "pg_read_binary_file",
    "pg_ls_dir",
    "pg_stat_file",
    "pg_terminate_backend",
    "pg_cancel_backend",
    "pg_reload_conf",
    "lo_import",
    "lo_export",
    "dblink",
    "dblink_exec",
    "dblink_connect",
    "query_to_xml",
    "copy_to",
    "sleep",
    "load_file",
    "benchmark",
    "into_outfile",
    "sys_exec",
    "sys_eval",
    "load_extension",
    "fts3_tokenizer",
    "sqlite_source_id",
    "writefile",
    "edit",
    "readfile",
];

const PG_SYSTEM_RELATIONS: &[&str] = &[
    "pg_class",
    "pg_tables",
    "pg_roles",
    "pg_user",
    "pg_shadow",
    "pg_authid",
    "pg_stat_activity",
    "pg_settings",
    "pg_namespace",
    "pg_attribute",
    "pg_database",
    "pg_proc",
    "pg_views",
    "pg_indexes",
    "pg_extension",
    "pg_stat_user_tables",
    "pg_statio_user_tables",
];

pub(super) fn validate_object_name_parts(
    ctx: &ValidationCtx<'_>,
    name: &ObjectName,
) -> Result<Vec<String>, String> {
    let mut parts = Vec::with_capacity(name.0.len());
    for part in &name.0 {
        match part {
            ObjectNamePart::Identifier(id) => parts.push(id.value.to_ascii_lowercase()),
            ObjectNamePart::Function(f) => {
                return Err(ctx.reject(
                    "function_not_allowed",
                    format!("dynamic identifier function '{}' is not allowed", f.name),
                ));
            }
        }
    }
    Ok(parts)
}

pub(super) fn check_system_catalog_name(
    ctx: &ValidationCtx<'_>,
    parts: &[String],
) -> Option<String> {
    if parts.len() >= 2 {
        let schema = &parts[parts.len() - 2];
        if matches!(
            schema.as_str(),
            "pg_catalog" | "information_schema" | "mysql" | "performance_schema" | "sys"
        ) || schema.starts_with("sqlite_")
            || schema.starts_with("__turso_internal_")
            || schema.starts_with("pg_toast")
            || schema.starts_with("pg_temp")
        {
            return Some(ctx.reject(
                "system_catalog",
                format!("access to system catalog '{}' is not allowed", parts.join(".")),
            ));
        }
    }
    if let Some(tbl) = parts.last()
        && (tbl.starts_with("sqlite_")
            || tbl.starts_with("__turso_internal_")
            || tbl.starts_with("pragma_")
            || PG_SYSTEM_RELATIONS.contains(&tbl.as_str()))
    {
        return Some(ctx.reject(
            "system_catalog",
            format!("access to system catalog '{}' is not allowed", parts.join(".")),
        ));
    }
    None
}

pub(super) fn check_denied_function_name(
    ctx: &ValidationCtx<'_>,
    fn_name: &str,
) -> Option<String> {
    let lower = fn_name.to_ascii_lowercase();
    if DENIED_FUNCTIONS.contains(&lower.as_str())
        || lower.starts_with("pg_read_")
        || lower.starts_with("pg_write_")
        || lower.starts_with("pg_ls_")
        || lower.starts_with("pragma_")
        || lower.starts_with("dblink_")
    {
        return Some(ctx.reject(
            "function_not_allowed",
            format!("SQL function '{fn_name}' is blocked by security policy"),
        ));
    }
    None
}

pub(super) fn validate_function(
    ctx: &ValidationCtx<'_>,
    func: &Function,
    scope: &SelectScope,
    outer_scopes: &[&SelectScope],
    ctes: &CteEnv,
) -> Result<(), String> {
    let parts = validate_object_name_parts(ctx, &func.name)?;
    if let Some(schema_or_name) = parts.first()
        && parts.len() >= 2
        && matches!(schema_or_name.as_str(), "pg_catalog" | "sys" | "mysql")
    {
        return Err(ctx.reject(
            "system_catalog",
            format!("system function '{}' is not allowed", func.name),
        ));
    }
    let base_name = parts.last().map(String::as_str).unwrap_or("");
    if let Some(reason) = check_denied_function_name(ctx, base_name) {
        return Err(reason);
    }

    let is_count = base_name == "count";
    validate_fn_arguments(ctx, &func.parameters, false, scope, outer_scopes, ctes)?;
    validate_fn_arguments(ctx, &func.args, is_count, scope, outer_scopes, ctes)?;

    if let Some(filter) = &func.filter {
        validate_expr(ctx, filter, scope, outer_scopes, ctes, false)?;
    }
    for ob in &func.within_group {
        validate_expr(ctx, &ob.expr, scope, outer_scopes, ctes, false)?;
    }
    if let Some(WindowType::WindowSpec(spec)) = &func.over {
        for p in &spec.partition_by {
            validate_expr(ctx, p, scope, outer_scopes, ctes, false)?;
        }
        for ob in &spec.order_by {
            validate_expr(ctx, &ob.expr, scope, outer_scopes, ctes, false)?;
        }
    }
    Ok(())
}

fn validate_fn_arguments(
    ctx: &ValidationCtx<'_>,
    fn_args: &FunctionArguments,
    allow_wildcard: bool,
    scope: &SelectScope,
    outer_scopes: &[&SelectScope],
    ctes: &CteEnv,
) -> Result<(), String> {
    match fn_args {
        FunctionArguments::None => Ok(()),
        FunctionArguments::Subquery(subq) => {
            let mut next_outer = outer_scopes.to_vec();
            next_outer.push(scope);
            validate_query(ctx, subq, ctes, &next_outer).map(|_| ())
        }
        FunctionArguments::List(list) => {
            for arg in &list.args {
                let arg_expr = match arg {
                    FunctionArg::Named { arg, .. }
                    | FunctionArg::ExprNamed { arg, .. }
                    | FunctionArg::Unnamed(arg) => arg,
                };
                match arg_expr {
                    FunctionArgExpr::Expr(e) => {
                        validate_expr(ctx, e, scope, outer_scopes, ctes, false)?;
                    }
                    FunctionArgExpr::Wildcard if allow_wildcard => {}
                    FunctionArgExpr::Wildcard | FunctionArgExpr::WildcardWithOptions(_) => {
                        return Err(ctx.reject(
                            "wildcard_not_allowed",
                            "wildcard '*' argument is only allowed inside COUNT(*)",
                        ));
                    }
                    FunctionArgExpr::QualifiedWildcard(obj) => {
                        return Err(ctx.reject(
                            "wildcard_not_allowed",
                            format!("qualified wildcard '{obj}.*' is not allowed inside function calls"),
                        ));
                    }
                }
            }
            for clause in &list.clauses {
                match clause {
                    FunctionArgumentClause::Where(e) | FunctionArgumentClause::Limit(e) => {
                        validate_expr(ctx, e, scope, outer_scopes, ctes, false)?;
                    }
                    FunctionArgumentClause::OrderBy(obs) => {
                        for ob in obs {
                            validate_expr(ctx, &ob.expr, scope, outer_scopes, ctes, false)?;
                        }
                    }
                    _ => {}
                }
            }
            Ok(())
        }
    }
}

pub(super) fn validate_unqualified_column(
    ctx: &ValidationCtx<'_>,
    ident: &Ident,
    scope: &SelectScope,
    outer_scopes: &[&SelectScope],
    allow_select_aliases: bool,
) -> Result<(), String> {
    let col = ident.value.to_ascii_lowercase();
    if allow_select_aliases && scope.select_aliases.contains(&col) {
        return Ok(());
    }
    if scope.sources.is_empty() {
        return Err(ctx.reject(
            "column_not_allowed",
            format!("column '{}' has no FROM table in scope", ident.value),
        ));
    }

    if scope.sources.len() == 1 {
        let src = &scope.sources[0];
        return match &src.columns {
            SourceColumns::WildcardAll => Ok(()),
            SourceColumns::Restricted {
                display_name,
                allowed,
            } => {
                if allowed.contains(&col) {
                    return Ok(());
                }
                if !outer_scopes.is_empty()
                    && resolve_outer_unqualified(ctx, ident, outer_scopes).is_ok()
                {
                    return Ok(());
                }
                Err(ctx.reject(
                    "column_not_allowed",
                    format!(
                        "column '{}' is not allowed on '{display_name}' (allowed columns on {display_name}: {})",
                        ident.value,
                        allowed.iter().cloned().collect::<Vec<_>>().join(", ")
                    ),
                ))
            }
        };
    }

    if scope
        .sources
        .iter()
        .any(|s| matches!(s.columns, SourceColumns::WildcardAll))
    {
        return Err(ctx.reject(
            "ambiguous_column",
            format!(
                "unqualified column '{}' is ambiguous when multiple tables are in scope and one uses '*'; qualify it with a table alias",
                ident.value
            ),
        ));
    }

    let mut matching_tables = Vec::new();
    let mut allowed_summary = Vec::new();
    for src in &scope.sources {
        if let SourceColumns::Restricted {
            display_name,
            allowed,
        } = &src.columns
        {
            allowed_summary.push(format!(
                "{display_name} [{}]",
                allowed.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
            if allowed.contains(&col) {
                matching_tables.push(display_name.as_str());
            }
        }
    }

    match matching_tables.len() {
        1 => Ok(()),
        n if n > 1 => Err(ctx.reject(
            "ambiguous_column",
            format!(
                "column '{}' exists in multiple tables ({}); qualify it with a table alias",
                ident.value,
                matching_tables.join(", ")
            ),
        )),
        _ => {
            if !outer_scopes.is_empty()
                && resolve_outer_unqualified(ctx, ident, outer_scopes).is_ok()
            {
                return Ok(());
            }
            Err(ctx.reject(
                "column_not_allowed",
                format!(
                    "column '{}' is not allowed (allowed columns: {})",
                    ident.value,
                    allowed_summary.join("; ")
                ),
            ))
        }
    }
}

fn resolve_outer_unqualified(
    ctx: &ValidationCtx<'_>,
    ident: &Ident,
    outer_scopes: &[&SelectScope],
) -> Result<(), String> {
    for outer in outer_scopes.iter().rev() {
        if validate_unqualified_column(ctx, ident, outer, &[], false).is_ok() {
            return Ok(());
        }
    }
    Err(ctx.reject(
        "column_not_allowed",
        format!("column '{}' is not allowed", ident.value),
    ))
}

pub(super) fn validate_qualified_column(
    ctx: &ValidationCtx<'_>,
    parts: &[Ident],
    scope: &SelectScope,
    outer_scopes: &[&SelectScope],
) -> Result<(), String> {
    let (qual_lower, col_ident) = match parts {
        [t, col] => (t.value.to_ascii_lowercase(), col),
        [s, t, col] => (
            format!("{}.{}", s.value.to_ascii_lowercase(), t.value.to_ascii_lowercase()),
            col,
        ),
        [col] => return validate_unqualified_column(ctx, col, scope, outer_scopes, false),
        _ => {
            let joined = parts
                .iter()
                .map(|p| p.value.as_str())
                .collect::<Vec<_>>()
                .join(".");
            return Err(ctx.reject(
                "column_not_allowed",
                format!("unsupported compound column '{joined}'"),
            ));
        }
    };

    let binding = scope
        .sources
        .iter()
        .find(|s| s.matches_qualifier(&qual_lower))
        .or_else(|| {
            outer_scopes
                .iter()
                .rev()
                .find_map(|s| s.sources.iter().find(|b| b.matches_qualifier(&qual_lower)))
        });

    let Some(binding) = binding else {
        if let Some((schema, _)) = qual_lower.split_once('.')
            && matches!(
                schema,
                "pg_catalog" | "information_schema" | "mysql" | "performance_schema" | "sys"
            )
        {
            return Err(ctx.reject(
                "system_catalog",
                format!("system catalog qualifier '{qual_lower}' is not allowed"),
            ));
        }
        return Err(ctx.reject(
            "table_not_allowed",
            format!("table/alias '{qual_lower}' is not allowed or not in FROM scope"),
        ));
    };

    let col_lower = col_ident.value.to_ascii_lowercase();
    match &binding.columns {
        SourceColumns::WildcardAll => Ok(()),
        SourceColumns::Restricted {
            display_name,
            allowed,
        } => {
            if allowed.contains(&col_lower) {
                Ok(())
            } else {
                Err(ctx.reject(
                    "column_not_allowed",
                    format!(
                        "column '{}' is not allowed on '{display_name}' (allowed columns on {display_name}: {})",
                        col_ident.value,
                        allowed.iter().cloned().collect::<Vec<_>>().join(", ")
                    ),
                ))
            }
        }
    }
}
