use std::collections::{BTreeSet, HashMap, HashSet};

use sqlparser::ast::{
    Distinct, Expr, Query, Select, SelectItem, SelectItemQualifiedWildcardKind, SetExpr,
    Statement, With,
};
use sqlparser::dialect::{Dialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect};
use sqlparser::parser::Parser;

use crate::config::connections::{AdhocTableConfig, SqlAdhocConfig, SqlDriver};

use super::sql_adhoc_expr::validate_expr;
use super::sql_adhoc_tables::{
    bind_table_factor, restricted_wildcard_detail, rewrite_outer_limit, stmt_kind_label,
    validate_join_operator, validate_limit_and_fetch, validate_qualified_wildcard,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedAdhocSql {
    pub(crate) executed_sql: String,
    pub(crate) limit_applied: bool,
}

#[derive(Debug, Clone)]
pub(super) enum SourceColumns {
    WildcardAll,
    Restricted {
        display_name: String,
        allowed: BTreeSet<String>,
    },
}

impl SourceColumns {
    pub(super) fn from_adhoc_table(name: &str, cfg: &AdhocTableConfig) -> Self {
        if cfg.allows_all_columns() {
            SourceColumns::WildcardAll
        } else {
            let allowed = cfg
                .allowed_column_entries()
                .iter()
                .map(|c| c.name().trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            SourceColumns::Restricted {
                display_name: name.to_string(),
                allowed,
            }
        }
    }

    pub(super) fn from_projected(name: &str, projected: Option<Vec<String>>) -> Self {
        match projected {
            None => SourceColumns::WildcardAll,
            Some(cols) => SourceColumns::Restricted {
                display_name: name.to_string(),
                allowed: cols.into_iter().collect(),
            },
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct TableBinding {
    pub(super) keys: Vec<String>,
    pub(super) columns: SourceColumns,
}

impl TableBinding {
    pub(super) fn matches_qualifier(&self, qual_lower: &str) -> bool {
        self.keys.iter().any(|k| k == qual_lower)
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct SelectScope {
    pub(super) sources: Vec<TableBinding>,
    pub(super) select_aliases: HashSet<String>,
}

pub(super) type CteEnv = HashMap<String, SourceColumns>;

pub(super) struct ValidationCtx<'a> {
    pub(super) driver: SqlDriver,
    pub(super) adhoc: &'a SqlAdhocConfig,
    pub(super) allowed_tables_summary: String,
}

impl<'a> ValidationCtx<'a> {
    pub(super) fn reject(&self, rule: &str, detail: impl std::fmt::Display) -> String {
        format!(
            "sql_rejected: {rule}: {detail} (allowed tables: {})",
            self.allowed_tables_summary
        )
    }
}

pub(crate) fn dialect_for_driver(driver: SqlDriver) -> Box<dyn Dialect> {
    match driver {
        SqlDriver::Sqlite => Box::new(SQLiteDialect {}),
        SqlDriver::Postgres => Box::new(PostgreSqlDialect {}),
        SqlDriver::Mysql => Box::new(MySqlDialect {}),
    }
}

pub(crate) fn validate_and_rewrite_adhoc_sql(
    raw_sql: &str,
    driver: SqlDriver,
    adhoc: &SqlAdhocConfig,
    max_rows: usize,
) -> Result<ValidatedAdhocSql, String> {
    let summary = if adhoc.tables.is_empty() {
        "none".to_string()
    } else {
        adhoc.tables.keys().cloned().collect::<Vec<_>>().join(", ")
    };
    let ctx = ValidationCtx {
        driver,
        adhoc,
        allowed_tables_summary: summary,
    };

    let trimmed = raw_sql.trim();
    if trimmed.is_empty() {
        return Err(ctx.reject("not_select", "SQL query must not be empty"));
    }

    let dialect = dialect_for_driver(driver);
    let mut stmts = Parser::parse_sql(&*dialect, trimmed)
        .map_err(|e| ctx.reject("parse_error", format!("failed to parse SQL: {e}")))?;

    if stmts.len() > 1 {
        return Err(ctx.reject(
            "multiple_statements",
            format!("expected 1 SQL statement, found {}", stmts.len()),
        ));
    }
    let Some(stmt) = stmts.pop() else {
        return Err(ctx.reject("not_select", "no SQL statement found"));
    };

    let mut query = match stmt {
        Statement::Query(q) => *q,
        other => {
            return Err(ctx.reject(
                "not_select",
                format!(
                    "only SELECT statements are permitted (got {})",
                    stmt_kind_label(&other)
                ),
            ));
        }
    };

    let root_ctes = CteEnv::new();
    validate_query(&ctx, &query, &root_ctes, &[])?;

    let limit_applied = rewrite_outer_limit(&mut query, max_rows);
    let executed_sql = if limit_applied {
        query.to_string()
    } else {
        trimmed.trim_end_matches(';').trim().to_string()
    };

    Ok(ValidatedAdhocSql {
        executed_sql,
        limit_applied,
    })
}

pub(super) fn validate_query(
    ctx: &ValidationCtx<'_>,
    query: &Query,
    parent_ctes: &CteEnv,
    outer_scopes: &[&SelectScope],
) -> Result<Option<Vec<String>>, String> {
    if !query.locks.is_empty() {
        return Err(ctx.reject(
            "locking_clause",
            "row-locking clauses (FOR UPDATE / FOR SHARE) are not allowed",
        ));
    }

    let mut local_ctes = parent_ctes.clone();
    if let Some(with) = &query.with {
        validate_with_clause(ctx, with, &mut local_ctes, outer_scopes)?;
    }

    let (projected, order_scope) =
        validate_set_expr(ctx, &query.body, &local_ctes, outer_scopes)?;

    if let Some(order_by) = &query.order_by
        && let sqlparser::ast::OrderByKind::Expressions(exprs) = &order_by.kind
    {
        for ob in exprs {
            validate_expr(ctx, &ob.expr, &order_scope, outer_scopes, &local_ctes, true)?;
        }
    }

    validate_limit_and_fetch(ctx, query.limit_clause.as_ref(), query.fetch.as_ref())?;
    Ok(projected)
}

fn validate_with_clause(
    ctx: &ValidationCtx<'_>,
    with: &With,
    local_ctes: &mut CteEnv,
    outer_scopes: &[&SelectScope],
) -> Result<(), String> {
    for cte in &with.cte_tables {
        let cte_name = cte.alias.name.value.to_ascii_lowercase();
        let body_env = if with.recursive {
            let mut recursive_env = local_ctes.clone();
            let seed_cols = if cte.alias.columns.is_empty() {
                SourceColumns::WildcardAll
            } else {
                SourceColumns::Restricted {
                    display_name: cte.alias.name.value.clone(),
                    allowed: cte
                        .alias
                        .columns
                        .iter()
                        .map(|c| c.name.value.to_ascii_lowercase())
                        .collect(),
                }
            };
            recursive_env.insert(cte_name.clone(), seed_cols);
            recursive_env
        } else {
            local_ctes.clone()
        };
        let projected = validate_query(ctx, &cte.query, &body_env, outer_scopes)?;
        let cols = if !cte.alias.columns.is_empty() {
            SourceColumns::Restricted {
                display_name: cte.alias.name.value.clone(),
                allowed: cte
                    .alias
                    .columns
                    .iter()
                    .map(|c| c.name.value.to_ascii_lowercase())
                    .collect(),
            }
        } else {
            SourceColumns::from_projected(&cte.alias.name.value, projected)
        };
        local_ctes.insert(cte_name, cols);
    }
    Ok(())
}

fn validate_set_expr(
    ctx: &ValidationCtx<'_>,
    body: &SetExpr,
    ctes: &CteEnv,
    outer_scopes: &[&SelectScope],
) -> Result<(Option<Vec<String>>, SelectScope), String> {
    match body {
        SetExpr::Select(sel) => validate_select(ctx, sel, ctes, outer_scopes),
        SetExpr::Query(subq) => {
            let projected = validate_query(ctx, subq, ctes, outer_scopes)?;
            let cols: Vec<String> = projected.clone().unwrap_or_default();
            let scope = SelectScope {
                sources: vec![TableBinding {
                    keys: vec!["__subquery__".to_string()],
                    columns: SourceColumns::from_projected("subquery", projected.clone()),
                }],
                select_aliases: cols.into_iter().collect(),
            };
            Ok((projected, scope))
        }
        SetExpr::SetOperation { left, right, .. } => {
            let (left_cols, left_scope) = validate_set_expr(ctx, left, ctes, outer_scopes)?;
            let _ = validate_set_expr(ctx, right, ctes, outer_scopes)?;
            Ok((left_cols, left_scope))
        }
        SetExpr::Values(values) => {
            let empty = SelectScope::default();
            for row in &values.rows {
                for expr in row.iter() {
                    validate_expr(ctx, expr, &empty, outer_scopes, ctes, false)?;
                }
            }
            Ok((Some(Vec::new()), empty))
        }
        SetExpr::Insert(_) | SetExpr::Update(_) | SetExpr::Delete(_) | SetExpr::Merge(_) => Err(ctx
            .reject(
                "not_select",
                "data modification statements inside queries/CTEs are not allowed",
            )),
        SetExpr::Table(_) => Err(ctx.reject(
            "not_select",
            "bare TABLE statements are not allowed; use SELECT with explicit tables",
        )),
    }
}

fn validate_select(
    ctx: &ValidationCtx<'_>,
    sel: &Select,
    ctes: &CteEnv,
    outer_scopes: &[&SelectScope],
) -> Result<(Option<Vec<String>>, SelectScope), String> {
    if sel.into.is_some() {
        return Err(ctx.reject("not_select", "SELECT ... INTO is not allowed"));
    }

    let mut scope = SelectScope::default();
    for twj in &sel.from {
        bind_table_factor(ctx, &twj.relation, ctes, outer_scopes, &mut scope)?;
        for join in &twj.joins {
            bind_table_factor(ctx, &join.relation, ctes, outer_scopes, &mut scope)?;
            validate_join_operator(ctx, &join.join_operator, &scope, outer_scopes, ctes)?;
        }
    }

    // Track explicit projection aliases for HAVING/GROUP BY/ORDER BY.
    for item in &sel.projection {
        if let SelectItem::ExprWithAlias { alias, .. } = item {
            scope.select_aliases.insert(alias.value.to_ascii_lowercase());
        }
    }

    let mut any_wildcard_all = false;
    let mut projected_cols = Vec::new();
    for item in &sel.projection {
        match item {
            SelectItem::Wildcard(_) => {
                if scope.sources.is_empty()
                    || !scope
                        .sources
                        .iter()
                        .all(|s| matches!(s.columns, SourceColumns::WildcardAll))
                {
                    let detail = restricted_wildcard_detail(&scope.sources);
                    return Err(ctx.reject("wildcard_not_allowed", detail));
                }
                any_wildcard_all = true;
            }
            SelectItem::QualifiedWildcard(kind, _) => match kind {
                SelectItemQualifiedWildcardKind::ObjectName(obj) => {
                    validate_qualified_wildcard(ctx, obj, &scope, &mut any_wildcard_all, &mut projected_cols)?;
                }
                SelectItemQualifiedWildcardKind::Expr(_) => {
                    return Err(ctx.reject(
                        "wildcard_not_allowed",
                        "wildcard on arbitrary expression is not allowed",
                    ));
                }
            },
            SelectItem::UnnamedExpr(expr) => {
                validate_expr(ctx, expr, &scope, outer_scopes, ctes, false)?;
                match expr {
                    Expr::Identifier(id) => projected_cols.push(id.value.to_ascii_lowercase()),
                    Expr::CompoundIdentifier(parts) if !parts.is_empty() => {
                        if let Some(last) = parts.last() {
                            projected_cols.push(last.value.to_ascii_lowercase());
                        }
                    }
                    _ => {}
                }
            }
            SelectItem::ExprWithAlias { expr, alias } => {
                validate_expr(ctx, expr, &scope, outer_scopes, ctes, false)?;
                projected_cols.push(alias.value.to_ascii_lowercase());
            }
            SelectItem::ExprWithAliases { expr, aliases } => {
                validate_expr(ctx, expr, &scope, outer_scopes, ctes, false)?;
                for a in aliases {
                    projected_cols.push(a.value.to_ascii_lowercase());
                }
            }
        }
    }

    if let Some(Distinct::On(exprs)) = &sel.distinct {
        for e in exprs {
            validate_expr(ctx, e, &scope, outer_scopes, ctes, false)?;
        }
    }
    if let Some(top) = &sel.top
        && let Some(sqlparser::ast::TopQuantity::Expr(e)) = &top.quantity
    {
        validate_expr(ctx, e, &scope, outer_scopes, ctes, false)?;
    }
    if let Some(prewhere) = &sel.prewhere {
        validate_expr(ctx, prewhere, &scope, outer_scopes, ctes, false)?;
    }
    if let Some(selection) = &sel.selection {
        validate_expr(ctx, selection, &scope, outer_scopes, ctes, false)?;
    }
    if let sqlparser::ast::GroupByExpr::Expressions(exprs, _) = &sel.group_by {
        for e in exprs {
            validate_expr(ctx, e, &scope, outer_scopes, ctes, true)?;
        }
    }
    if let Some(having) = &sel.having {
        validate_expr(ctx, having, &scope, outer_scopes, ctes, true)?;
    }
    if let Some(qualify) = &sel.qualify {
        validate_expr(ctx, qualify, &scope, outer_scopes, ctes, true)?;
    }
    for e in sel
        .cluster_by
        .iter()
        .chain(&sel.distribute_by)
    {
        validate_expr(ctx, e, &scope, outer_scopes, ctes, true)?;
    }
    for ob in &sel.sort_by {
        validate_expr(ctx, &ob.expr, &scope, outer_scopes, ctes, true)?;
    }

    let exported = if any_wildcard_all {
        None
    } else {
        Some(projected_cols)
    };
    Ok((exported, scope))
}

