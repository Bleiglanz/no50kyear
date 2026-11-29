// SPDX-License-Identifier: MIT OR Apache-2.0

//! The permission rules of a table and the row-level security policies
//! made from them (ADR 2).
//!
//! A table has up to four rules, one for each action: the roles that may
//! read, create, edit and delete its records, each with an optional
//! condition on the record — an expression of the AST v1 — and, for edit,
//! an optional condition the record must still meet afterwards. Without a
//! rule for an action only administrators may do it.
//!
//! The policies (ADR 2 §2), all for `no50kyear_app`:
//!
//! ```text
//! guard(roles, condition) = administrator OR (has one of roles AND condition)
//!
//! SELECT  USING      guard(read roles,   read condition)
//! INSERT  WITH CHECK guard(create roles, create condition) AND created_by = the user AND links
//! UPDATE  USING      guard(edit roles,   edit condition)
//!         WITH CHECK guard(edit roles,   read condition AND the condition after) AND links
//! DELETE  USING      guard(delete roles, delete condition)
//! ```
//!
//! `links`: a record cannot point at a record its author cannot see — for
//! each link field, the linked record must be one the other table's own
//! policies show the user.
//!
//! No rule may lead back to its own table (ADR 2 §10): PostgreSQL refuses
//! every statement on a table whose policies reach the table again. The
//! check runs over all rules of the workspace before any policy is made.

use super::*;
use no50kyear_core::catalog::{
    Action, Field, FieldState, RelationKind, Table, TableState, WorkspaceCatalog, is_role_token,
};
use no50kyear_core::expr::Expr;
use no50kyear_query::expr::{Scope, Session, compile_for_policy, names_field, references};

/// One rule of a table, as a change gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleInput {
    pub action: Action,
    /// Role tokens: `editor`, `viewer`, `r<id>` of a role of the
    /// organization. Administrators need not be named: they always may.
    pub roles: Vec<String>,
    /// An expression of the AST v1 the record has to meet. None: no condition.
    pub condition: Option<Value>,
    /// `edit` only: what the record must still meet after the change.
    pub after_condition: Option<Value>,
}

/// The catalog of the workspace as this transaction sees it, with what the
/// change has written so far.
pub(super) async fn catalog(work: &mut Work) -> Result<WorkspaceCatalog, Error> {
    match no50kyear_catalog::load::load(&mut work.tx, work.workspace).await {
        Ok(Some(catalog)) => Ok(catalog),
        Ok(None) => Err(Error::new(ErrorKind::NotFound, "workspace.not_found")),
        Err(e) => Err(Error::internal(e)),
    }
}

/// The fields a rule may name: every field of the table that has a column
/// and is in use. A rule is nobody's request; it sees the whole table.
fn fields_of(table: &Table) -> Vec<&Field> {
    table
        .fields
        .iter()
        .filter(|f| f.state == FieldState::Active && f.physical_column.is_some())
        .collect()
}

fn parsed(expr: &Value) -> Option<Expr> {
    serde_json::from_value(expr.clone()).ok()
}

/// The conditions of a table's rules as expressions; None for one that is
/// no expression (reported where rules are checked).
fn conditions(catalog: &WorkspaceCatalog, table: &Table) -> Vec<(Action, bool, Option<Expr>)> {
    let mut all = Vec::new();
    for action in [Action::Read, Action::Create, Action::Edit, Action::Delete] {
        if let Some(rule) = catalog.rule(table.id, action) {
            if let Some(condition) = &rule.condition {
                all.push((action, false, parsed(&condition.expr)));
            }
            if let Some(after) = &rule.after_condition {
                all.push((action, true, parsed(&after.expr)));
            }
        }
    }
    all
}

/// The tables the policies of a table read: (through any condition,
/// through the read condition alone).
fn reads(catalog: &WorkspaceCatalog, table: &Table) -> (Vec<i64>, Vec<i64>) {
    let (mut any, mut read) = (Vec::new(), Vec::new());
    for (action, after, expr) in conditions(catalog, table) {
        let Some(expr) = expr else { continue };
        references(&expr, table, catalog, &mut any);
        if action == Action::Read && !after {
            references(&expr, table, catalog, &mut read);
        }
    }
    (any, read)
}

/// A way from a table back to itself through policies, if there is one:
/// the tables on it, by name. Reading a table applies its read policy, so
/// from the first step on only read conditions are followed. `also` are
/// tables the policies of `start` read besides what its rules say.
fn way_back(catalog: &WorkspaceCatalog, start: &Table, also: &[i64]) -> Option<Vec<String>> {
    fn walk(
        catalog: &WorkspaceCatalog,
        at: i64,
        path: &mut Vec<i64>,
        steps: &mut u32,
    ) -> Option<Vec<i64>> {
        if let Some(from) = path.iter().position(|p| *p == at) {
            let mut cycle = path[from..].to_vec();
            cycle.push(at);
            return Some(cycle);
        }
        *steps += 1;
        if *steps > 10_000 {
            return None;
        }
        let table = catalog.table_by_id(at)?;
        path.push(at);
        for next in reads(catalog, table).1 {
            if let Some(found) = walk(catalog, next, path, steps) {
                return Some(found);
            }
        }
        path.pop();
        None
    }
    let mut first = reads(catalog, start).0;
    first.extend_from_slice(also);
    let mut path = vec![start.id];
    let mut steps = 0;
    for next in first {
        if let Some(cycle) = walk(catalog, next, &mut path, &mut steps) {
            return Some(
                cycle
                    .iter()
                    .filter_map(|id| catalog.table_by_id(*id).map(|t| t.name.clone()))
                    .collect(),
            );
        }
    }
    None
}

/// Checks every rule of the workspace: each condition is an expression
/// over the fields of its table, and no table's policies lead back to it.
/// The error names the table and what is wrong with its rules.
pub(super) fn check(catalog: &WorkspaceCatalog) -> Result<(), Error> {
    for table in catalog
        .tables()
        .iter()
        .filter(|t| t.state == TableState::Active)
    {
        // A table borrowed from the catalog lives as long as the catalog does.
        let scope = Scope {
            schema: &catalog.workspace.schema_name,
            catalog,
            fields: &fields_of,
        };
        for (action, _, expr) in conditions(catalog, table) {
            let compiled = expr.as_ref().map(|expr| {
                compile_for_policy(expr, table, &scope, &Session::of(catalog.workspace.id))
            });
            if !matches!(compiled, Some(Ok(_))) {
                return Err(Error::not_valid(vec![
                    FieldError::new(action.as_str(), "rule.condition_not_valid")
                        .param("table", &table.name),
                ]));
            }
        }
        if let Some(path) = way_back(catalog, table, &[]) {
            return Err(Error::not_valid(vec![
                FieldError::new("read", "rule.leads_back").param("path", path.join(" → ")),
            ]));
        }
    }
    Ok(())
}

/// The read condition of a table as policy text, if its rule has one.
pub(super) fn read_condition(catalog: &WorkspaceCatalog, table: &Table) -> Option<String> {
    let stored = catalog
        .rule(table.id, Action::Read)
        .and_then(|rule| rule.condition.as_ref())?;
    let scope = Scope {
        schema: &catalog.workspace.schema_name,
        catalog,
        fields: &fields_of,
    };
    compile_for_policy(
        &parsed(&stored.expr)?,
        table,
        &scope,
        &Session::of(catalog.workspace.id),
    )
    .ok()
}

fn has(workspace: i64, roles: &[String]) -> String {
    let all: Vec<String> = roles.iter().map(|r| quoted(r)).collect();
    format!(
        "((SELECT meta.ctx_roles({workspace})) && ARRAY[{}]::text[])",
        all.join(", ")
    )
}

/// `administrator OR (has one of roles AND condition)`.
fn guard(workspace: i64, roles: &[String], conditions: &[String]) -> String {
    let admin = has(workspace, &["admin".to_string()]);
    let others: Vec<String> = roles.iter().filter(|r| *r != "admin").cloned().collect();
    if others.is_empty() {
        return admin;
    }
    let mut parts = vec![has(workspace, &others)];
    parts.extend(conditions.iter().map(|c| format!("({c})")));
    format!("({admin} OR ({}))", parts.join(" AND "))
}

/// The statements that make the four policies of a table anew from its
/// rules in the catalog.
pub(super) fn policy_statements(
    catalog: &WorkspaceCatalog,
    table: &Table,
) -> Result<Vec<String>, Error> {
    let workspace = catalog.workspace.id;
    let schema = &catalog.workspace.schema_name;
    let physical = &table.physical_name;
    let scope = Scope {
        schema,
        catalog,
        fields: &fields_of,
    };
    let session = Session::of(workspace);
    let compiled = |stored: Option<&no50kyear_core::catalog::StoredExpr>,
                    action: Action|
     -> Result<Option<String>, Error> {
        let Some(stored) = stored else {
            return Ok(None);
        };
        parsed(&stored.expr)
            .and_then(|expr| compile_for_policy(&expr, table, &scope, &session).ok())
            .map(Some)
            .ok_or_else(|| {
                Error::not_valid(vec![
                    FieldError::new(action.as_str(), "rule.condition_not_valid")
                        .param("table", &table.name),
                ])
            })
    };
    let rule = |action: Action| catalog.rule(table.id, action);
    let roles = |action: Action| rule(action).map_or(Vec::new(), |r| r.roles.clone());
    let condition =
        |action: Action| compiled(rule(action).and_then(|r| r.condition.as_ref()), action);
    let read = condition(Action::Read)?;
    let create = condition(Action::Create)?;
    let edit = condition(Action::Edit)?;
    let delete = condition(Action::Delete)?;
    let after = compiled(
        rule(Action::Edit).and_then(|r| r.after_condition.as_ref()),
        Action::Edit,
    )?;

    // A record cannot point at a record its author cannot see. Left out for
    // a link to the table itself and wherever the look at the other table
    // would lead back here: such a policy PostgreSQL refuses outright. The
    // foreign key and the record service still hold those links.
    let mut links = Vec::new();
    for field in fields_of(table) {
        let Some(target) = field
            .link
            .as_ref()
            .filter(|_| field.ty == FieldType::LinkOne)
            .and_then(|link| catalog.table_by_id(link.target_tbl_id))
        else {
            continue;
        };
        if target.id == table.id || way_back(catalog, table, &[target.id]).is_some() {
            continue;
        }
        let column = field.physical_column.as_deref().unwrap_or_default();
        links.push(format!(
            "({column} IS NULL OR EXISTS (SELECT 1 FROM {schema}.{} l WHERE l.id = {column}))",
            target.physical_name
        ));
    }
    let with_links = |check: String| {
        let mut parts = vec![check];
        parts.extend(links.iter().cloned());
        parts.join(" AND ")
    };

    let list = |c: &Option<String>| c.iter().cloned().collect::<Vec<_>>();
    let on = format!("ON {schema}.{physical}");
    let mut after_change = list(&read);
    after_change.extend(after);
    let mut statements: Vec<String> = ["nx_read", "nx_create", "nx_edit", "nx_delete"]
        .iter()
        .map(|name| format!("DROP POLICY IF EXISTS {name} {on}"))
        .collect();
    statements.push(format!(
        "CREATE POLICY nx_read {on} FOR SELECT TO no50kyear_app USING ({})",
        guard(workspace, &roles(Action::Read), &list(&read))
    ));
    statements.push(format!(
        "CREATE POLICY nx_create {on} FOR INSERT TO no50kyear_app WITH CHECK ({})",
        with_links(format!(
            "{} AND created_by = (SELECT meta.ctx_user())",
            guard(workspace, &roles(Action::Create), &list(&create))
        ))
    ));
    statements.push(format!(
        "CREATE POLICY nx_edit {on} FOR UPDATE TO no50kyear_app USING ({}) WITH CHECK ({})",
        guard(workspace, &roles(Action::Edit), &list(&edit)),
        with_links(guard(workspace, &roles(Action::Edit), &after_change))
    ));
    statements.push(format!(
        "CREATE POLICY nx_delete {on} FOR DELETE TO no50kyear_app USING ({})",
        guard(workspace, &roles(Action::Delete), &list(&delete))
    ));

    // The junction tables of the table's many-to-many relations: joined and
    // parted by whoever may edit one of the two tables and sees both records.
    for field in table
        .fields
        .iter()
        .filter(|f| f.ty == FieldType::LinkMany && f.state == FieldState::Active)
    {
        let Some(link) = &field.link else { continue };
        let Some(relation) = catalog
            .relation(link.relation_id)
            .filter(|r| r.kind == RelationKind::ManyToMany)
        else {
            continue;
        };
        let (Some(junction), Some(other)) = (
            relation.junction_name.as_deref(),
            catalog.table_by_id(link.target_tbl_id),
        ) else {
            continue;
        };
        let (a, b) = match link.side {
            no50kyear_core::catalog::RelationSide::A => (table, other),
            no50kyear_core::catalog::RelationSide::B => (other, table),
        };
        let mut editors = roles(Action::Edit);
        editors.extend(
            catalog
                .rule(other.id, Action::Edit)
                .map_or(Vec::new(), |r| r.roles.clone()),
        );
        editors.sort();
        editors.dedup();
        statements.extend(junction_policies(
            schema,
            junction,
            &a.physical_name,
            &b.physical_name,
            workspace,
            &editors,
        ));
    }
    Ok(statements)
}

/// The policies of a junction table: its rows are read by members who see
/// both records they join, and written by those of them who hold one of
/// `editors` (administrators always).
pub(super) fn junction_policies(
    schema: &str,
    junction: &str,
    a: &str,
    b: &str,
    workspace: i64,
    editors: &[String],
) -> Vec<String> {
    let both = format!(
        "EXISTS (SELECT FROM {schema}.{a} x WHERE x.id = a_id) AND EXISTS (SELECT FROM {schema}.{b} y WHERE y.id = b_id)"
    );
    let member = format!("(SELECT meta.ctx_roles({workspace})) IS NOT NULL");
    let write = guard(workspace, editors, &[]);
    let on = format!("ON {schema}.{junction}");
    vec![
        format!("DROP POLICY IF EXISTS nx_read {on}"),
        format!("DROP POLICY IF EXISTS nx_create {on}"),
        format!("DROP POLICY IF EXISTS nx_delete {on}"),
        format!(
            "CREATE POLICY nx_read {on} FOR SELECT TO no50kyear_app USING ({member} AND {both})"
        ),
        format!(
            "CREATE POLICY nx_create {on} FOR INSERT TO no50kyear_app WITH CHECK ({write} AND {both})"
        ),
        format!(
            "CREATE POLICY nx_delete {on} FOR DELETE TO no50kyear_app USING ({write} AND {both})"
        ),
    ]
}

/// Makes the policies of tables anew from the catalog as it is now.
pub(super) async fn refresh(work: &mut Work, tables: &[i64]) -> Result<(), Error> {
    let catalog = catalog(work).await?;
    for id in tables {
        let Some(table) = catalog
            .table_by_id(*id)
            .filter(|t| t.state == TableState::Active)
        else {
            continue;
        };
        for sql in policy_statements(&catalog, table)? {
            work.run(Class::Instant, sql).await?;
        }
        for sql in super::links::statements(work, &catalog, table).await? {
            work.run(Class::Instant, sql).await?;
        }
    }
    Ok(())
}

/// Makes the policies of every table of the workspace anew: after a change
/// that moved a column other tables' rules may name.
pub(super) async fn refresh_all(work: &mut Work) -> Result<(), Error> {
    let catalog = catalog(work).await?;
    let ids: Vec<i64> = catalog
        .tables()
        .iter()
        .filter(|t| t.state == TableState::Active)
        .map(|t| t.id)
        .collect();
    drop(catalog);
    refresh(work, &ids).await
}

/// The table whose rules name a field, if any does: such a field cannot
/// be renamed, change its type or go.
pub(super) async fn names(work: &mut Work, field: i64) -> Result<Option<String>, Error> {
    let catalog = catalog(work).await?;
    for table in catalog.tables() {
        for (_, _, expr) in conditions(&catalog, table) {
            if expr.is_some_and(|expr| names_field(&expr, table, &catalog, field)) {
                return Ok(Some(table.name.clone()));
            }
        }
    }
    Ok(None)
}

pub(super) fn used_in_rule(table: &str) -> Error {
    Error::new(ErrorKind::Conflict, "field.used_in_rule").param("table", table)
}

/// Replaces the rules of a table and makes its policies from them.
pub(super) async fn set_rules(
    work: &mut Work,
    table: &str,
    rules: &[RuleInput],
) -> Result<Touched, Error> {
    let table = work.active_table(table).await?;
    let before = work.snapshot(table.id).await?;
    let mut problems = Vec::new();
    for (at, rule) in rules.iter().enumerate() {
        let name = rule.action.as_str();
        if rules[..at].iter().any(|r| r.action == rule.action) {
            problems.push(FieldError::new(name, "rule.action_twice"));
        }
        if rule.roles.iter().any(|r| !is_role_token(r)) {
            problems.push(FieldError::new(name, "rule.role_not_valid"));
        }
        if rule.after_condition.is_some() && rule.action != Action::Edit {
            problems.push(FieldError::new(name, "rule.after_only_for_edit"));
        }
    }
    done(problems)?;
    // The roles of the organization that are named must be there.
    let custom: Vec<i64> = rules
        .iter()
        .flat_map(|r| &r.roles)
        .filter_map(|r| r.strip_prefix('r')?.parse().ok())
        .collect();
    if !custom.is_empty() {
        let known: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM meta.role r JOIN meta.workspace w ON w.organization_id = r.organization_id \
             WHERE w.id = $1 AND r.id = ANY ($2)",
        )
        .bind(work.workspace)
        .bind(&custom)
        .fetch_one(&mut *work.tx)
        .await
        .map_err(internal)?;
        let mut distinct = custom.clone();
        distinct.sort_unstable();
        distinct.dedup();
        if known as usize != distinct.len() {
            return Err(one(FieldError::new("roles", "rule.role_not_valid")));
        }
    }
    sqlx::query("DELETE FROM meta.permission_rule WHERE tbl_id = $1")
        .bind(table.id)
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    let stored = |expr: &Option<Value>| expr.as_ref().map(|e| json!({ "v": 1, "expr": e }));
    for rule in rules {
        let mut roles = rule.roles.clone();
        roles.sort();
        roles.dedup();
        sqlx::query(
            "INSERT INTO meta.permission_rule (workspace_id, tbl_id, action, roles, condition, after_condition) \
             VALUES ($1, $2, $3, $4::text[]::meta.role_token[], $5, $6)",
        )
        .bind(work.workspace)
        .bind(table.id)
        .bind(rule.action.as_str())
        .bind(&roles)
        .bind(stored(&rule.condition))
        .bind(stored(&rule.after_condition))
        .execute(&mut *work.tx)
        .await
        .map_err(internal)?;
    }
    // The rules of the whole workspace must still hold together.
    let catalog = catalog(work).await?;
    check(&catalog)?;
    drop(catalog);
    refresh(work, &[table.id]).await?;
    Ok(Touched {
        table_id: Some(table.id),
        before,
        table: Some(table.internal_name),
        field: None,
    })
}
