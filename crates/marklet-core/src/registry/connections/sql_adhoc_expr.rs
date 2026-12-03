use sqlparser::ast::{AccessExpr, Expr, InTarget, JsonPathElem, Subscript};

use super::sql_adhoc_ast::{validate_query, CteEnv, SelectScope, ValidationCtx};
use super::sql_adhoc_cols::{
    check_system_catalog_name, validate_function, validate_object_name_parts,
    validate_qualified_column, validate_unqualified_column,
};

pub(super) fn validate_expr(
    ctx: &ValidationCtx<'_>,
    expr: &Expr,
    scope: &SelectScope,
    outer_scopes: &[&SelectScope],
    ctes: &CteEnv,
    allow_select_aliases: bool,
) -> Result<(), String> {
    match expr {
        Expr::Identifier(id) => {
            validate_unqualified_column(ctx, id, scope, outer_scopes, allow_select_aliases)
        }
        Expr::CompoundIdentifier(parts) => {
            validate_qualified_column(ctx, parts, scope, outer_scopes)
        }
        Expr::Wildcard(_) | Expr::QualifiedWildcard(..) => Err(ctx.reject(
            "wildcard_not_allowed",
            format!("wildcard '{expr}' is not allowed in this expression"),
        )),
        Expr::Value(_) | Expr::TypedString(_) | Expr::Interval(_) => Ok(()),
        Expr::Prefixed { value, .. } => {
            validate_expr(ctx, value, scope, outer_scopes, ctes, allow_select_aliases)
        }
        Expr::Nested(inner)
        | Expr::UnaryOp { expr: inner, .. }
        | Expr::IsFalse(inner)
        | Expr::IsNotFalse(inner)
        | Expr::IsTrue(inner)
        | Expr::IsNotTrue(inner)
        | Expr::IsNull(inner)
        | Expr::IsNotNull(inner)
        | Expr::IsUnknown(inner)
        | Expr::IsNotUnknown(inner)
        | Expr::Cast { expr: inner, .. }
        | Expr::Collate { expr: inner, .. }
        | Expr::Extract { expr: inner, .. }
        | Expr::OuterJoin(inner)
        | Expr::Prior(inner)
        | Expr::Named { expr: inner, .. }
        | Expr::IsJson { expr: inner, .. }
        | Expr::IsNormalized { expr: inner, .. } => {
            validate_expr(ctx, inner, scope, outer_scopes, ctes, allow_select_aliases)
        }
        Expr::IsDistinctFrom(a, b) | Expr::IsNotDistinctFrom(a, b) => {
            validate_expr(ctx, a, scope, outer_scopes, ctes, allow_select_aliases)?;
            validate_expr(ctx, b, scope, outer_scopes, ctes, allow_select_aliases)
        }
        Expr::BinaryOp { left, right, .. } => {
            validate_expr(ctx, left, scope, outer_scopes, ctes, allow_select_aliases)?;
            validate_expr(ctx, right, scope, outer_scopes, ctes, allow_select_aliases)
        }
        Expr::AnyOp { left, right, .. } | Expr::AllOp { left, right, .. } => {
            validate_expr(ctx, left, scope, outer_scopes, ctes, allow_select_aliases)?;
            validate_expr(ctx, right, scope, outer_scopes, ctes, allow_select_aliases)
        }
        Expr::Like {
            expr: inner,
            pattern,
            escape_char,
            ..
        }
        | Expr::ILike {
            expr: inner,
            pattern,
            escape_char,
            ..
        }
        | Expr::SimilarTo {
            expr: inner,
            pattern,
            escape_char,
            ..
        } => {
            validate_expr(ctx, inner, scope, outer_scopes, ctes, allow_select_aliases)?;
            validate_expr(ctx, pattern, scope, outer_scopes, ctes, allow_select_aliases)?;
            if let Some(esc) = escape_char {
                validate_expr(ctx, esc, scope, outer_scopes, ctes, allow_select_aliases)?;
            }
            Ok(())
        }
        Expr::RLike { expr: inner, pattern, .. } => {
            validate_expr(ctx, inner, scope, outer_scopes, ctes, allow_select_aliases)?;
            validate_expr(ctx, pattern, scope, outer_scopes, ctes, allow_select_aliases)
        }
        Expr::Between {
            expr: inner,
            low,
            high,
            ..
        } => {
            validate_expr(ctx, inner, scope, outer_scopes, ctes, allow_select_aliases)?;
            validate_expr(ctx, low, scope, outer_scopes, ctes, allow_select_aliases)?;
            validate_expr(ctx, high, scope, outer_scopes, ctes, allow_select_aliases)
        }
        Expr::In { expr: inner, target, .. } => {
            validate_expr(ctx, inner, scope, outer_scopes, ctes, allow_select_aliases)?;
            match target {
                InTarget::List(items) => {
                    for it in items {
                        validate_expr(ctx, it, scope, outer_scopes, ctes, allow_select_aliases)?;
                    }
                    Ok(())
                }
                InTarget::Subquery(subq) => {
                    let mut next_outer = outer_scopes.to_vec();
                    next_outer.push(scope);
                    validate_query(ctx, subq, ctes, &next_outer).map(|_| ())
                }
                InTarget::Unnest(arr) => {
                    validate_expr(ctx, arr, scope, outer_scopes, ctes, allow_select_aliases)
                }
                InTarget::Table { name, .. } => {
                    let parts = validate_object_name_parts(ctx, name)?;
                    if let Some(reason) = check_system_catalog_name(ctx, &parts) {
                        return Err(reason);
                    }
                    Err(ctx.reject(
                        "table_not_allowed",
                        format!("direct table '{name}' inside IN (...) is not allowed"),
                    ))
                }
            }
        }
        Expr::Exists { subquery, .. } | Expr::Subquery(subquery) => {
            let mut next_outer = outer_scopes.to_vec();
            next_outer.push(scope);
            validate_query(ctx, subquery, ctes, &next_outer).map(|_| ())
        }
        Expr::Case {
            operand,
            conditions,
            else_result,
            ..
        } => {
            if let Some(op) = operand {
                validate_expr(ctx, op, scope, outer_scopes, ctes, allow_select_aliases)?;
            }
            for cw in conditions {
                validate_expr(ctx, &cw.condition, scope, outer_scopes, ctes, allow_select_aliases)?;
                validate_expr(ctx, &cw.result, scope, outer_scopes, ctes, allow_select_aliases)?;
            }
            if let Some(el) = else_result {
                validate_expr(ctx, el, scope, outer_scopes, ctes, allow_select_aliases)?;
            }
            Ok(())
        }
        Expr::Function(func) => validate_function(ctx, func, scope, outer_scopes, ctes),
        Expr::Ceil { expr: inner, .. } | Expr::Floor { expr: inner, .. } => {
            validate_expr(ctx, inner, scope, outer_scopes, ctes, allow_select_aliases)
        }
        Expr::Position { expr: e1, r#in: e2 } => {
            validate_expr(ctx, e1, scope, outer_scopes, ctes, allow_select_aliases)?;
            validate_expr(ctx, e2, scope, outer_scopes, ctes, allow_select_aliases)
        }
        Expr::Substring {
            expr: inner,
            substring_from,
            substring_for,
            ..
        } => {
            validate_expr(ctx, inner, scope, outer_scopes, ctes, allow_select_aliases)?;
            if let Some(e) = substring_from {
                validate_expr(ctx, e, scope, outer_scopes, ctes, allow_select_aliases)?;
            }
            if let Some(e) = substring_for {
                validate_expr(ctx, e, scope, outer_scopes, ctes, allow_select_aliases)?;
            }
            Ok(())
        }
        Expr::Trim {
            trim_what,
            expr: inner,
            trim_characters,
            ..
        } => {
            validate_expr(ctx, inner, scope, outer_scopes, ctes, allow_select_aliases)?;
            if let Some(w) = trim_what {
                validate_expr(ctx, w, scope, outer_scopes, ctes, allow_select_aliases)?;
            }
            if let Some(chars) = trim_characters {
                for c in chars {
                    validate_expr(ctx, c, scope, outer_scopes, ctes, allow_select_aliases)?;
                }
            }
            Ok(())
        }
        Expr::Overlay {
            expr: inner,
            overlay_what,
            overlay_from,
            overlay_for,
        } => {
            validate_expr(ctx, inner, scope, outer_scopes, ctes, allow_select_aliases)?;
            validate_expr(ctx, overlay_what, scope, outer_scopes, ctes, allow_select_aliases)?;
            validate_expr(ctx, overlay_from, scope, outer_scopes, ctes, allow_select_aliases)?;
            if let Some(f) = overlay_for {
                validate_expr(ctx, f, scope, outer_scopes, ctes, allow_select_aliases)?;
            }
            Ok(())
        }
        Expr::Convert { expr: inner, styles, .. } => {
            validate_expr(ctx, inner, scope, outer_scopes, ctes, allow_select_aliases)?;
            for s in styles {
                validate_expr(ctx, s, scope, outer_scopes, ctes, allow_select_aliases)?;
            }
            Ok(())
        }
        Expr::AtTimeZone {
            timestamp,
            time_zone,
        } => {
            validate_expr(ctx, timestamp, scope, outer_scopes, ctes, allow_select_aliases)?;
            validate_expr(ctx, time_zone, scope, outer_scopes, ctes, allow_select_aliases)
        }
        Expr::Tuple(items) => {
            for it in items {
                validate_expr(ctx, it, scope, outer_scopes, ctes, allow_select_aliases)?;
            }
            Ok(())
        }
        Expr::Array(arr) => {
            for it in &arr.elem {
                validate_expr(ctx, it, scope, outer_scopes, ctes, allow_select_aliases)?;
            }
            Ok(())
        }
        Expr::GroupingSets(groups) | Expr::Cube(groups) | Expr::Rollup(groups) => {
            for g in groups {
                for it in g {
                    validate_expr(ctx, it, scope, outer_scopes, ctes, allow_select_aliases)?;
                }
            }
            Ok(())
        }
        Expr::CompoundFieldAccess { root, access_chain } => {
            validate_expr(ctx, root, scope, outer_scopes, ctes, allow_select_aliases)?;
            for acc in access_chain {
                match acc {
                    AccessExpr::Dot(e) => {
                        validate_expr(ctx, e, scope, outer_scopes, ctes, allow_select_aliases)?;
                    }
                    AccessExpr::Subscript(Subscript::Index { index }) => {
                        validate_expr(ctx, index, scope, outer_scopes, ctes, allow_select_aliases)?;
                    }
                    AccessExpr::Subscript(Subscript::Slice {
                        lower_bound,
                        upper_bound,
                        stride,
                    }) => {
                        for b in [lower_bound.as_ref(), upper_bound.as_ref(), stride.as_ref()]
                            .into_iter()
                            .flatten()
                        {
                            validate_expr(ctx, b, scope, outer_scopes, ctes, allow_select_aliases)?;
                        }
                    }
                }
            }
            Ok(())
        }
        Expr::JsonAccess { value, path } => {
            validate_expr(ctx, value, scope, outer_scopes, ctes, allow_select_aliases)?;
            for elem in &path.path {
                if let JsonPathElem::Bracket { key } | JsonPathElem::ColonBracket { key } = elem {
                    validate_expr(ctx, key, scope, outer_scopes, ctes, allow_select_aliases)?;
                }
            }
            Ok(())
        }
        other => Err(ctx.reject(
            "column_not_allowed",
            format!("unsupported expression '{other}'"),
        )),
    }
}

