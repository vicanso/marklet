use sqlparser::ast::{
    Expr, Fetch, JoinConstraint, JoinOperator, LimitClause, ObjectName, Query, Statement,
    TableAlias, TableFactor, Value as SqlValue, ValueWithSpan,
};

use crate::config::connections::SqlDriver;

use super::sql_adhoc_ast::{
    validate_query, CteEnv, SelectScope, SourceColumns, TableBinding, ValidationCtx,
};
use super::sql_adhoc_cols::{
    check_denied_function_name, check_system_catalog_name, validate_object_name_parts,
};
use super::sql_adhoc_expr::validate_expr;

pub(super) fn restricted_wildcard_detail(sources: &[TableBinding]) -> String {
    let restricted: Vec<String> = sources
        .iter()
        .filter_map(|s| match &s.columns {
            SourceColumns::WildcardAll => None,
            SourceColumns::Restricted {
                display_name,
                allowed,
            } => Some(format!(
                "{display_name} [{}]",
                allowed.iter().cloned().collect::<Vec<_>>().join(", ")
            )),
        })
        .collect();
    if restricted.is_empty() {
        "'*' is not allowed without an allowlisted '*' table in FROM".to_string()
    } else {
        format!(
            "'*' is not allowed when restricted tables are in scope (allowed columns: {})",
            restricted.join("; ")
        )
    }
}

pub(super) fn validate_qualified_wildcard(
    ctx: &ValidationCtx<'_>,
    obj: &ObjectName,
    scope: &SelectScope,
    any_wildcard_all: &mut bool,
    projected_cols: &mut Vec<String>,
) -> Result<(), String> {
    let parts = validate_object_name_parts(ctx, obj)?;
    if let Some(reason) = check_system_catalog_name(ctx, &parts) {
        return Err(reason);
    }
    let qual_lower = parts.join(".");
    let found = scope.sources.iter().find(|s| s.matches_qualifier(&qual_lower));
    let Some(binding) = found else {
        return Err(ctx.reject(
            "table_not_allowed",
            format!("table/alias '{obj}' in '{obj}.*' is not allowed or not in FROM scope"),
        ));
    };
    match &binding.columns {
        SourceColumns::WildcardAll => *any_wildcard_all = true,
        SourceColumns::Restricted {
            display_name,
            allowed,
        } => {
            let _ = (projected_cols, allowed);
            return Err(ctx.reject(
                "wildcard_not_allowed",
                format!(
                    "'{obj}.*' is not allowed because '{display_name}' restricts columns (allowed columns on {display_name}: {})",
                    allowed.iter().cloned().collect::<Vec<_>>().join(", ")
                ),
            ));
        }
    }
    Ok(())
}

pub(super) fn bind_table_factor(
    ctx: &ValidationCtx<'_>,
    factor: &TableFactor,
    ctes: &CteEnv,
    outer_scopes: &[&SelectScope],
    scope: &mut SelectScope,
) -> Result<(), String> {
    match factor {
        TableFactor::Table {
            name,
            alias,
            args,
            with_hints,
            ..
        } => {
            for hint in with_hints {
                validate_expr(ctx, hint, scope, outer_scopes, ctes, false)?;
            }
            let parts = validate_object_name_parts(ctx, name)?;
            if let Some(reason) = check_system_catalog_name(ctx, &parts) {
                return Err(reason);
            }
            if args.is_some() {
                let fn_name = parts.last().map(String::as_str).unwrap_or("");
                if let Some(reason) = check_denied_function_name(ctx, fn_name) {
                    return Err(reason);
                }
                return Err(ctx.reject(
                    "table_not_allowed",
                    format!("table-valued function '{name}' is not allowed"),
                ));
            }
            let (source_cols, default_keys) = resolve_table_source(ctx, name, &parts, ctes)?;
            let keys = alias_keys_or_default(alias.as_ref(), default_keys);
            scope.sources.push(TableBinding {
                keys,
                columns: source_cols,
            });
            Ok(())
        }
        TableFactor::Derived {
            subquery, alias, ..
        } => {
            let projected = validate_query(ctx, subquery, ctes, outer_scopes)?;
            let disp = alias
                .as_ref()
                .map(|a| a.name.value.clone())
                .unwrap_or_else(|| "subquery".to_string());
            let columns = if let Some(al) = alias
                && !al.columns.is_empty()
            {
                SourceColumns::Restricted {
                    display_name: disp.clone(),
                    allowed: al
                        .columns
                        .iter()
                        .map(|c| c.name.value.to_ascii_lowercase())
                        .collect(),
                }
            } else {
                SourceColumns::from_projected(&disp, projected)
            };
            let keys = alias_keys_or_default(alias.as_ref(), Vec::new());
            scope.sources.push(TableBinding { keys, columns });
            Ok(())
        }
        TableFactor::NestedJoin {
            table_with_joins,
            alias,
        } => {
            let mut inner_scope = SelectScope::default();
            bind_table_factor(ctx, &table_with_joins.relation, ctes, outer_scopes, &mut inner_scope)?;
            for j in &table_with_joins.joins {
                bind_table_factor(ctx, &j.relation, ctes, outer_scopes, &mut inner_scope)?;
                validate_join_operator(ctx, &j.join_operator, &inner_scope, outer_scopes, ctes)?;
            }
            if alias.is_none() {
                scope.sources.extend(inner_scope.sources);
            } else {
                scope.sources.extend(inner_scope.sources);
            }
            Ok(())
        }
        TableFactor::Function { name, .. } => {
            let parts = validate_object_name_parts(ctx, name)?;
            if let Some(reason) = check_system_catalog_name(ctx, &parts) {
                return Err(reason);
            }
            if let Some(reason) = check_denied_function_name(
                ctx,
                parts.last().map(String::as_str).unwrap_or(""),
            ) {
                return Err(reason);
            }
            Err(ctx.reject(
                "table_not_allowed",
                format!("table function '{name}' is not allowed"),
            ))
        }
        _ => Err(ctx.reject(
            "table_not_allowed",
            format!("unsupported FROM source '{factor}'"),
        )),
    }
}

fn alias_keys_or_default(alias: Option<&TableAlias>, default_keys: Vec<String>) -> Vec<String> {
    match alias {
        Some(a) => vec![a.name.value.to_ascii_lowercase()],
        None => default_keys,
    }
}

fn resolve_table_source(
    ctx: &ValidationCtx<'_>,
    obj_name: &ObjectName,
    parts: &[String],
    ctes: &CteEnv,
) -> Result<(SourceColumns, Vec<String>), String> {
    if parts.len() == 1 {
        let name_lower = &parts[0];
        if let Some(cte_cols) = ctes.get(name_lower) {
            return Ok((cte_cols.clone(), vec![name_lower.clone()]));
        }
        if let Some((canonical, cfg)) = ctx.adhoc.find_table(name_lower) {
            return Ok((
                SourceColumns::from_adhoc_table(canonical, cfg),
                vec![canonical.to_ascii_lowercase()],
            ));
        }
        return Err(ctx.reject(
            "table_not_allowed",
            format!("table '{obj_name}' is not allowed"),
        ));
    }

    if parts.len() == 2 {
        let full = format!("{}.{}", parts[0], parts[1]);
        if let Some((canonical, cfg)) = ctx.adhoc.find_table(&full) {
            let canonical_lower = canonical.to_ascii_lowercase();
            let keys = vec![canonical_lower, parts[1].clone()];
            return Ok((SourceColumns::from_adhoc_table(canonical, cfg), keys));
        }
        let default_schema = match ctx.driver {
            SqlDriver::Sqlite => "main",
            SqlDriver::Postgres => "public",
            SqlDriver::Mysql => "",
        };
        if parts[0] == default_schema
            && let Some((canonical, cfg)) = ctx.adhoc.find_table(&parts[1])
        {
            let tbl_lower = canonical.to_ascii_lowercase();
            return Ok((
                SourceColumns::from_adhoc_table(canonical, cfg),
                vec![full, tbl_lower],
            ));
        }
    }

    Err(ctx.reject(
        "table_not_allowed",
        format!("table '{obj_name}' is not allowed"),
    ))
}

pub(super) fn validate_join_operator(
    ctx: &ValidationCtx<'_>,
    op: &JoinOperator,
    scope: &SelectScope,
    outer_scopes: &[&SelectScope],
    ctes: &CteEnv,
) -> Result<(), String> {
    let constraint = match op {
        JoinOperator::Join(c)
        | JoinOperator::Inner(c)
        | JoinOperator::Left(c)
        | JoinOperator::LeftOuter(c)
        | JoinOperator::Right(c)
        | JoinOperator::RightOuter(c)
        | JoinOperator::FullOuter(c)
        | JoinOperator::CrossJoin(c)
        | JoinOperator::Semi(c)
        | JoinOperator::LeftSemi(c)
        | JoinOperator::RightSemi(c)
        | JoinOperator::Anti(c)
        | JoinOperator::LeftAnti(c)
        | JoinOperator::RightAnti(c)
        | JoinOperator::StraightJoin(c) => c,
        JoinOperator::AsOf {
            match_condition,
            constraint,
        } => {
            validate_expr(ctx, match_condition, scope, outer_scopes, ctes, false)?;
            constraint
        }
        JoinOperator::CrossApply | JoinOperator::OuterApply | JoinOperator::ArrayJoin | JoinOperator::LeftArrayJoin | JoinOperator::InnerArrayJoin => {
            return Ok(());
        }
    };

    match constraint {
        JoinConstraint::On(expr) => validate_expr(ctx, expr, scope, outer_scopes, ctes, false),
        JoinConstraint::Using(cols) | JoinConstraint::UsingAlias(cols, _) => {
            for obj in cols {
                let parts = validate_object_name_parts(ctx, obj)?;
                if parts.len() != 1 {
                    return Err(ctx.reject("column_not_allowed", format!("invalid USING column '{obj}'")));
                }
                let col_lower = &parts[0];
                for src in &scope.sources {
                    if let SourceColumns::Restricted {
                        display_name,
                        allowed,
                    } = &src.columns
                        && !allowed.contains(col_lower)
                    {
                        return Err(ctx.reject(
                            "column_not_allowed",
                            format!(
                                "USING column '{col_lower}' is not allowed on '{display_name}' (allowed columns on {display_name}: {})",
                                allowed.iter().cloned().collect::<Vec<_>>().join(", ")
                            ),
                        ));
                    }
                }
            }
            Ok(())
        }
        JoinConstraint::Natural => {
            if scope
                .sources
                .iter()
                .all(|s| matches!(s.columns, SourceColumns::WildcardAll))
            {
                Ok(())
            } else {
                Err(ctx.reject(
                    "wildcard_not_allowed",
                    "NATURAL JOIN is not allowed when any table restricts columns",
                ))
            }
        }
        JoinConstraint::None => Ok(()),
    }
}

pub(super) fn validate_limit_and_fetch(
    ctx: &ValidationCtx<'_>,
    limit: Option<&LimitClause>,
    fetch: Option<&Fetch>,
) -> Result<(), String> {
    let empty = SelectScope::default();
    let ctes = CteEnv::new();
    match limit {
        Some(LimitClause::LimitOffset {
            limit,
            offset,
            limit_by,
        }) => {
            if let Some(e) = limit {
                validate_expr(ctx, e, &empty, &[], &ctes, false)?;
            }
            if let Some(off) = offset {
                validate_expr(ctx, &off.value, &empty, &[], &ctes, false)?;
            }
            for e in limit_by {
                validate_expr(ctx, e, &empty, &[], &ctes, false)?;
            }
        }
        Some(LimitClause::OffsetCommaLimit { offset, limit }) => {
            validate_expr(ctx, offset, &empty, &[], &ctes, false)?;
            validate_expr(ctx, limit, &empty, &[], &ctes, false)?;
        }
        None => {}
    }
    if let Some(f) = fetch
        && let Some(q) = &f.quantity
    {
        validate_expr(ctx, q, &empty, &[], &ctes, false)?;
    }
    Ok(())
}

pub(super) fn rewrite_outer_limit(query: &mut Query, max_rows: usize) -> bool {
    let num_expr = |n: usize| -> Expr {
        Expr::Value(ValueWithSpan::from(SqlValue::Number(n.to_string(), false)))
    };

    if query.fetch.is_some() && query.limit_clause.is_none() {
        let within_cap = query
            .fetch
            .as_ref()
            .and_then(|f| f.quantity.as_ref())
            .and_then(parse_nonneg_limit)
            .is_some_and(|n| n <= max_rows);
        if within_cap {
            return false;
        }
        query.fetch = None;
        query.limit_clause = Some(LimitClause::LimitOffset {
            limit: Some(num_expr(max_rows)),
            offset: None,
            limit_by: Vec::new(),
        });
        return true;
    }

    match &mut query.limit_clause {
        None => {
            query.limit_clause = Some(LimitClause::LimitOffset {
                limit: Some(num_expr(max_rows)),
                offset: None,
                limit_by: Vec::new(),
            });
            true
        }
        Some(LimitClause::LimitOffset { limit, .. }) => match limit {
            None => {
                *limit = Some(num_expr(max_rows));
                true
            }
            Some(expr) => {
                if let Some(n) = parse_nonneg_limit(expr)
                    && n <= max_rows
                {
                    false
                } else {
                    *expr = num_expr(max_rows);
                    true
                }
            }
        },
        Some(LimitClause::OffsetCommaLimit { limit, .. }) => {
            if let Some(n) = parse_nonneg_limit(limit)
                && n <= max_rows
            {
                false
            } else {
                *limit = num_expr(max_rows);
                true
            }
        }
    }
}

fn parse_nonneg_limit(expr: &Expr) -> Option<usize> {
    match expr {
        Expr::Value(v) => match &v.value {
            SqlValue::Number(s, _) => s.parse::<usize>().ok(),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn stmt_kind_label(stmt: &Statement) -> &'static str {
    match stmt {
        Statement::Insert(_) => "INSERT",
        Statement::Update { .. } => "UPDATE",
        Statement::Delete(_) => "DELETE",
        Statement::CreateTable(_) | Statement::CreateView { .. } | Statement::CreateIndex(_) => {
            "CREATE"
        }
        Statement::Drop { .. } => "DROP",
        Statement::AlterTable { .. } => "ALTER",
        Statement::Pragma { .. } => "PRAGMA",
        Statement::AttachDatabase { .. } => "ATTACH",
        Statement::Explain { .. } => "EXPLAIN",
        _ => "non-SELECT",
    }
}
