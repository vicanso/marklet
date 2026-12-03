use sqlparser::ast::{Query, SetExpr, Statement};
use sqlparser::dialect::{Dialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect};
use sqlparser::parser::Parser;

use super::connections::SqlDriver;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewrittenSql {
    pub rewritten: String,
    pub unique_params: Vec<String>,
    pub positional_params: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SqlAstError {
    ParseError(String),
    WriteOnReadConnection(String),
}

pub fn scan_sql_bind_params(sql: &str) -> Vec<String> {
    scan_and_rewrite_sql(sql, SqlDriver::Sqlite).unique_params
}

pub fn scan_and_rewrite_sql(sql: &str, driver: SqlDriver) -> RewrittenSql {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = String::with_capacity(len);
    let mut unique_params: Vec<String> = Vec::new();
    let mut positional_params: Vec<String> = Vec::new();

    while i < len {
        let b = bytes[i];

        // Line comment: -- ...\n
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Block comment: /* ... */
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i < len {
                if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    i += 2;
                    break;
                }
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Single-quoted literal '...'
        if b == b'\'' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && driver == SqlDriver::Mysql && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Double-quoted identifier "..."
        if b == b'"' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Backtick-quoted identifier `...`
        if b == b'`' {
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'`' {
                    if i + 1 < len && bytes[i + 1] == b'`' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push_str(&sql[start..i]);
            continue;
        }

        // Postgres dollar-quoted string $tag$...$tag$
        if b == b'$' {
            if let Some(tag_end) = match_dollar_tag(bytes, i) {
                let tag = &sql[i..=tag_end];
                let after_open = tag_end + 1;
                if let Some(rel_close) = sql[after_open..].find(tag) {
                    let close_end = after_open + rel_close + tag.len();
                    out.push_str(&sql[i..close_end]);
                    i = close_end;
                    continue;
                }
            }
        }

        // Colon handling: :: casts vs :param placeholders
        if b == b':' {
            if i + 1 < len && bytes[i + 1] == b':' {
                let start = i;
                while i < len && bytes[i] == b':' {
                    i += 1;
                }
                out.push_str(&sql[start..i]);
                continue;
            }
            let prev_ok = i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'_'
                    || bytes[i - 1] == b':');
            if prev_ok && i + 1 < len && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
                let name_start = i + 1;
                let mut end = name_start + 1;
                while end < len && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                    end += 1;
                }
                let param_name = &sql[name_start..end];
                let slot = if let Some(idx) = unique_params.iter().position(|p| p == param_name) {
                    idx + 1
                } else {
                    unique_params.push(param_name.to_string());
                    unique_params.len()
                };
                positional_params.push(param_name.to_string());
                match driver {
                    SqlDriver::Postgres => out.push_str(&format!("${slot}")),
                    SqlDriver::Sqlite | SqlDriver::Mysql => out.push('?'),
                }
                i = end;
                continue;
            }
        }

        let ch = sql[i..].chars().next().expect("valid utf8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }

    RewrittenSql {
        rewritten: out,
        unique_params,
        positional_params,
    }
}

fn match_dollar_tag(bytes: &[u8], start: usize) -> Option<usize> {
    let mut j = start + 1;
    if j < bytes.len() && bytes[j] == b'$' {
        return Some(j);
    }
    if j >= bytes.len() || !(bytes[j].is_ascii_alphabetic() || bytes[j] == b'_') {
        return None;
    }
    j += 1;
    while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
        j += 1;
    }
    if j < bytes.len() && bytes[j] == b'$' {
        Some(j)
    } else {
        None
    }
}

pub fn validate_sql_ast(sql: &str, driver: SqlDriver, allow_write: bool) -> Result<(), SqlAstError> {
    if sql.trim().is_empty() {
        return Err(SqlAstError::ParseError("SQL query is empty".to_string()));
    }
    let rewritten = scan_and_rewrite_sql(sql, driver).rewritten;
    let dialect: Box<dyn Dialect> = match driver {
        SqlDriver::Sqlite => Box::new(SQLiteDialect {}),
        SqlDriver::Postgres => Box::new(PostgreSqlDialect {}),
        SqlDriver::Mysql => Box::new(MySqlDialect {}),
    };
    let stmts = Parser::parse_sql(&*dialect, &rewritten)
        .map_err(|e| SqlAstError::ParseError(e.to_string()))?;
    if stmts.is_empty() {
        return Err(SqlAstError::ParseError(
            "SQL query contains no executable statements".to_string(),
        ));
    }
    if !allow_write {
        if stmts.len() > 1 {
            return Err(SqlAstError::WriteOnReadConnection(
                "multiple SQL statements are not allowed on a read connection".to_string(),
            ));
        }
        if !is_readonly_statement(&stmts[0]) {
            return Err(SqlAstError::WriteOnReadConnection(
                "write or DDL SQL statement is not allowed on a read connection".to_string(),
            ));
        }
    }
    Ok(())
}

pub fn is_readonly_statement(stmt: &Statement) -> bool {
    match stmt {
        Statement::Query(query) => is_readonly_query(query),
        Statement::ExplainTable { .. } => true,
        Statement::Explain {
            analyze, statement, ..
        } => !*analyze && is_readonly_statement(statement),
        Statement::ShowFunctions { .. }
        | Statement::ShowVariable { .. }
        | Statement::ShowStatus { .. }
        | Statement::ShowVariables { .. }
        | Statement::ShowCreate { .. }
        | Statement::ShowColumns { .. }
        | Statement::ShowCatalogs { .. }
        | Statement::ShowDatabases { .. }
        | Statement::ShowProcessList { .. }
        | Statement::ShowSchemas { .. }
        | Statement::ShowCharset(_)
        | Statement::ShowObjects(_)
        | Statement::ShowTables { .. }
        | Statement::ShowViews { .. }
        | Statement::ShowCollation { .. } => true,
        _ => false,
    }
}

fn is_readonly_query(query: &Query) -> bool {
    if !query.locks.is_empty() {
        return false;
    }
    if let Some(with) = &query.with
        && !with.cte_tables.iter().all(|c| is_readonly_query(&c.query))
    {
        return false;
    }
    is_readonly_set_expr(&query.body)
}

fn is_readonly_set_expr(expr: &SetExpr) -> bool {
    match expr {
        SetExpr::Select(sel) => sel.into.is_none(),
        SetExpr::Query(inner) => is_readonly_query(inner),
        SetExpr::SetOperation { left, right, .. } => {
            is_readonly_set_expr(left) && is_readonly_set_expr(right)
        }
        SetExpr::Values(_) | SetExpr::Table(_) => true,
        SetExpr::Insert(_)
        | SetExpr::Update(_)
        | SetExpr::Delete(_)
        | SetExpr::Merge(_) => false,
    }
}
