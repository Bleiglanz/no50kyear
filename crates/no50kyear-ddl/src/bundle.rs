// SPDX-License-Identifier: MIT OR Apache-2.0

//! The bundle of an app compared with an app that is there (plan 7.5,
//! PROGRESS Q148): what an import over the app would add, change and leave.
//!
//! Everything is matched by internal name — tables in the app, fields in
//! their table, views, print layouts and automations in their table, form
//! layouts by name, scripts and pages in the app — and compared as the
//! import would write it: the options and people a definition names are
//! renumbered first (options by their label in the same field here,
//! people as the importer), custom roles by their name.
//!
//! An import over an app adds and changes; it never takes anything away
//! and never changes the type of a field. What is only here stays, a field
//! whose type differs stays as it is, and the comparison says so.

use std::collections::HashMap;

use no50kyear_core::error::Error;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::restore::{flag, list, number, renumbered, role_tokens, text, texts};

fn internal(e: sqlx::Error) -> Error {
    Error::internal(e)
}

/// What a part of the app is, in the comparison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Table,
    Field,
    View,
    Form,
    Print,
    Rules,
    Automation,
    Script,
    Page,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Table => "table",
            Kind::Field => "field",
            Kind::View => "view",
            Kind::Form => "form",
            Kind::Print => "print",
            Kind::Rules => "rules",
            Kind::Automation => "automation",
            Kind::Script => "script",
            Kind::Page => "page",
        }
    }
}

/// What the import does with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// In the bundle only: made.
    Added,
    /// In both and not alike: the bundle's is written.
    Changed,
    /// In both and alike.
    Same,
    /// Here only: stays.
    OnlyHere,
    /// A field of another type in the bundle: stays as it is here.
    Differs,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Added => "added",
            Status::Changed => "changed",
            Status::Same => "same",
            Status::OnlyHere => "only_here",
            Status::Differs => "differs",
        }
    }
}

/// One part of the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    /// The internal name of its table, for what belongs to one.
    pub table: Option<String>,
    /// Its internal name (a form layout: its name).
    pub name: String,
    /// Its name for people.
    pub label: String,
    pub status: Status,
}

/// What an import over an app would do.
#[derive(Debug, Clone, Default)]
pub struct Comparison {
    pub items: Vec<Item>,
    /// Tables of the bundle whose internal names tables of other apps of
    /// the workspace have: the import is refused.
    pub elsewhere: Vec<String>,
    /// The fields of the bundle that are made (its ids): those of tables
    /// that are added and those added to tables that are there.
    pub(crate) added_fields: Vec<i64>,
}

impl Comparison {
    /// Whether the import would change anything.
    pub fn changes(&self) -> bool {
        self.items
            .iter()
            .any(|i| matches!(i.status, Status::Added | Status::Changed))
    }
}

/// The table rows of a catalog by id: id → internal name.
fn table_names(catalog: &Value) -> HashMap<i64, String> {
    list(catalog, "tables")
        .iter()
        .map(|t| (number(t, "id"), text(t, "internal_name").to_string()))
        .collect()
}

/// The options of the bundle as they are numbered here: by their label,
/// in the field of the same internal name of the table of the same
/// internal name. One that is not here is not in the list.
pub(crate) fn label_options(bundle: &Value, here: &Value) -> Vec<(i32, i32)> {
    let field_key = |catalog: &Value, tables: &HashMap<i64, String>, field_id: i64| {
        list(catalog, "fields")
            .iter()
            .chain(list(catalog, "all_fields"))
            .find(|f| number(f, "id") == field_id)
            .and_then(|f| {
                tables
                    .get(&number(f, "tbl_id"))
                    .map(|t| (t.clone(), text(f, "internal_name").to_string()))
            })
    };
    let (bundle_tables, here_tables) = (table_names(bundle), table_names(here));
    let mut found: HashMap<(String, String, String), i32> = HashMap::new();
    for option in list(here, "options") {
        if let Some((table, field)) = field_key(here, &here_tables, number(option, "field_id")) {
            found.insert(
                (table, field, text(option, "label").to_string()),
                number(option, "id") as i32,
            );
        }
    }
    list(bundle, "options")
        .iter()
        .filter_map(|option| {
            let (table, field) = field_key(bundle, &bundle_tables, number(option, "field_id"))?;
            let here = found.get(&(table, field, text(option, "label").to_string()))?;
            Some((number(option, "id") as i32, *here))
        })
        .collect()
}

/// The people of the bundle: every one of them is the importer.
pub(crate) fn as_importer(bundle: &Value, importer: Uuid) -> Vec<(Uuid, Uuid)> {
    list(bundle, "users")
        .iter()
        .filter_map(|u| text(u, "id").parse::<Uuid>().ok())
        .map(|old| (old, importer))
        .collect()
}

/// The custom roles of the bundle among those of the organization of the
/// workspace, by name.
async fn roles_here(
    conn: &mut PgConnection,
    workspace: i64,
    bundle: &Value,
) -> Result<HashMap<i64, Option<i64>>, Error> {
    let mut roles = HashMap::new();
    for role in list(bundle, "roles") {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT r.id FROM meta.role r JOIN meta.workspace w ON w.organization_id = r.organization_id \
             WHERE w.id = $1 AND r.name = $2",
        )
        .bind(workspace)
        .bind(text(role, "name"))
        .fetch_optional(&mut *conn)
        .await
        .map_err(internal)?;
        roles.insert(number(role, "id"), found);
    }
    Ok(roles)
}

/// The newest content of a script: its newest version, or its draft if it
/// was never published.
fn script_content(catalog: &Value, module: &Value) -> Value {
    let id = number(module, "id");
    let newest = list(catalog, "script_versions")
        .iter()
        .filter(|v| number(v, "module_id") == id)
        .max_by_key(|v| number(v, "version"));
    let source = newest.or_else(|| {
        list(catalog, "script_drafts")
            .iter()
            .find(|d| number(d, "module_id") == id)
    });
    match source {
        Some(s) => json!({
            "kind": text(module, "kind"),
            "name": text(module, "name"),
            "source": text(s, "source"),
            "template": text(s, "template"),
            "style": text(s, "style"),
            "props": texts(s, "props"),
            "sandboxed": flag(s, "sandboxed"),
        }),
        None => json!({ "kind": text(module, "kind"), "name": text(module, "name") }),
    }
}

/// A page and its components without their numbers: each component by
/// the place of its holder in the list.
fn page_content(catalog: &Value, page: &Value, defs: &dyn Fn(&Value) -> Value) -> Value {
    let id = number(page, "id");
    let mut components: Vec<&Value> = list(catalog, "components")
        .iter()
        .filter(|c| number(c, "page_id") == id)
        .collect();
    components.sort_by_key(|c| number(c, "id"));
    let place = |parent: Option<i64>| {
        parent.and_then(|p| components.iter().position(|c| number(c, "id") == p))
    };
    json!({
        "name": text(page, "name"),
        "hidden": flag(page, "hidden"),
        "position": number(page, "position"),
        "components": components.iter().map(|c| json!({
            "kind": text(c, "kind"),
            "parent": place(c.get("parent_id").and_then(Value::as_i64)),
            "slot": number(c, "slot"),
            "position": number(c, "position"),
            "width": number(c, "width"),
            "def": defs(c.get("def").unwrap_or(&Value::Null)),
        })).collect::<Vec<_>>(),
    })
}

/// Compares the bundle's catalog with the app `app` of the workspace as it
/// is now (`here`, as `backup::app_rows` reads it). `others` are the
/// internal names of the tables of the workspace's other apps and of
/// those in the trash.
pub(crate) fn compare_rows(
    bundle: &Value,
    here: &Value,
    others: &[String],
    roles: &HashMap<i64, Option<i64>>,
    importer: Uuid,
) -> Comparison {
    let options = label_options(bundle, here);
    let users = as_importer(bundle, importer);
    let def = |v: &Value| renumbered(v, &options, &users);
    let (bundle_tables, here_tables) = (table_names(bundle), table_names(here));
    let mut comparison = Comparison::default();
    let mut push = |kind, table: Option<&str>, name: &str, label: &str, status| {
        comparison.items.push(Item {
            kind,
            table: table.map(String::from),
            name: name.to_string(),
            label: label.to_string(),
            status,
        });
    };

    // Tables, and the fields of each.
    let mut there: Vec<(i64, i64)> = Vec::new();
    let mut added_fields = Vec::new();
    for table in list(bundle, "tables") {
        let name = text(table, "internal_name");
        match list(here, "tables")
            .iter()
            .find(|t| text(t, "internal_name") == name)
        {
            Some(found) => {
                there.push((number(table, "id"), number(found, "id")));
                push(Kind::Table, None, name, text(table, "name"), Status::Same);
            }
            // Another app's (or one in the trash): refused, see `elsewhere`.
            None if others.iter().any(|o| o == name) => {
                push(Kind::Table, None, name, text(table, "name"), Status::Added);
            }
            None => {
                push(Kind::Table, None, name, text(table, "name"), Status::Added);
                added_fields.extend(
                    list(bundle, "fields")
                        .iter()
                        .filter(|f| number(f, "tbl_id") == number(table, "id"))
                        .map(|f| number(f, "id")),
                );
            }
        }
    }
    let elsewhere: Vec<String> = list(bundle, "tables")
        .iter()
        .map(|t| text(t, "internal_name").to_string())
        .filter(|n| others.contains(n))
        .collect();
    for table in list(here, "tables") {
        if !bundle_tables
            .values()
            .any(|n| n == text(table, "internal_name"))
        {
            push(
                Kind::Table,
                None,
                text(table, "internal_name"),
                text(table, "name"),
                Status::OnlyHere,
            );
        }
    }
    for (from, to) in &there {
        let table = bundle_tables[from].as_str();
        let theirs: Vec<&Value> = list(bundle, "fields")
            .iter()
            .filter(|f| number(f, "tbl_id") == *from)
            .collect();
        let ours: Vec<&Value> = list(here, "fields")
            .iter()
            .filter(|f| number(f, "tbl_id") == *to)
            .collect();
        for field in &theirs {
            let name = text(field, "internal_name");
            let status = match ours.iter().find(|f| text(f, "internal_name") == name) {
                None => {
                    added_fields.push(number(field, "id"));
                    Status::Added
                }
                Some(f) if text(f, "type") != text(field, "type") => Status::Differs,
                Some(_) => Status::Same,
            };
            push(Kind::Field, Some(table), name, text(field, "name"), status);
        }
        for field in ours.iter().filter(|f| {
            !theirs
                .iter()
                .any(|t| text(t, "internal_name") == text(f, "internal_name"))
        }) {
            push(
                Kind::Field,
                Some(table),
                text(field, "internal_name"),
                text(field, "name"),
                Status::OnlyHere,
            );
        }
    }

    // What belongs to a table: matched by the table's internal name.
    let table_of = |names: &HashMap<i64, String>, row: &Value| {
        names
            .get(&number(row, "tbl_id"))
            .cloned()
            .unwrap_or_default()
    };
    for (kind, key, name_key, content) in [
        (
            Kind::View,
            "views",
            "internal_name",
            &(|v: &Value| {
                json!([
                    text(v, "name"),
                    text(v, "kind"),
                    flag(v, "is_default"),
                    v.get("def")
                ])
            }) as &dyn Fn(&Value) -> Value,
        ),
        (Kind::Form, "forms", "name", &|v: &Value| {
            json!([flag(v, "is_default"), v.get("def")])
        }),
        (Kind::Print, "prints", "internal_name", &|v: &Value| {
            json!([text(v, "name"), v.get("def")])
        }),
        (
            Kind::Automation,
            "automations",
            "internal_name",
            &|v: &Value| {
                json!([
                    text(v, "name"),
                    flag(v, "enabled"),
                    text(v, "run_as"),
                    text(v, "kind"),
                    v.get("def")
                ])
            },
        ),
    ] {
        let label_of = |v: &Value| {
            let label = text(v, "name");
            if label.is_empty() {
                text(v, name_key).to_string()
            } else {
                label.to_string()
            }
        };
        for theirs in list(bundle, key) {
            let table = table_of(&bundle_tables, theirs);
            let name = text(theirs, name_key);
            let ours = list(here, key)
                .iter()
                .find(|o| text(o, name_key) == name && table_of(&here_tables, o) == table);
            let status = match ours {
                None => Status::Added,
                Some(o) if def(&content(theirs)) == content(o) => Status::Same,
                Some(_) => Status::Changed,
            };
            push(kind, Some(&table), name, &label_of(theirs), status);
        }
        for ours in list(here, key) {
            let table = table_of(&here_tables, ours);
            let name = text(ours, name_key);
            let theirs = list(bundle, key)
                .iter()
                .any(|t| text(t, name_key) == name && table_of(&bundle_tables, t) == table);
            if !theirs {
                push(kind, Some(&table), name, &label_of(ours), Status::OnlyHere);
            }
        }
    }

    // The rules of each table that is in both, as one.
    for (from, to) in &there {
        let table = bundle_tables[from].as_str();
        let rules = |catalog: &Value, id: i64, theirs: bool| {
            let mut all: Vec<Value> = list(catalog, "rules")
                .iter()
                .filter(|r| number(r, "tbl_id") == id)
                .map(|r| {
                    let expr = |key: &str| {
                        let e = r
                            .get(key)
                            .and_then(|c| c.get("expr"))
                            .cloned()
                            .unwrap_or(Value::Null);
                        if theirs { def(&e) } else { e }
                    };
                    let tokens = if theirs {
                        role_tokens(r, "roles", roles).map(Value::from)
                    } else {
                        r.get("roles").cloned()
                    };
                    json!([
                        text(r, "action"),
                        tokens,
                        expr("condition"),
                        expr("after_condition")
                    ])
                })
                .collect();
            all.sort_by_key(|v| v.to_string());
            all
        };
        let status = if rules(bundle, *from, true) == rules(here, *to, false) {
            Status::Same
        } else {
            Status::Changed
        };
        push(Kind::Rules, Some(table), table, table, status);
    }

    // Scripts and pages of the app.
    for (kind, key) in [(Kind::Script, "scripts"), (Kind::Page, "pages")] {
        let content = |catalog: &Value, row: &Value, theirs: bool| {
            let identity = |v: &Value| v.clone();
            let defs: &dyn Fn(&Value) -> Value = if theirs { &def } else { &identity };
            match kind {
                Kind::Script => script_content(catalog, row),
                _ => page_content(catalog, row, defs),
            }
        };
        for theirs in list(bundle, key) {
            let name = text(theirs, "internal_name");
            let status = match list(here, key)
                .iter()
                .find(|o| text(o, "internal_name") == name)
            {
                None => Status::Added,
                Some(o) if content(bundle, theirs, true) == content(here, o, false) => Status::Same,
                Some(_) => Status::Changed,
            };
            push(kind, None, name, text(theirs, "name"), status);
        }
        for ours in list(here, key) {
            let name = text(ours, "internal_name");
            if !list(bundle, key)
                .iter()
                .any(|t| text(t, "internal_name") == name)
            {
                push(kind, None, name, text(ours, "name"), Status::OnlyHere);
            }
        }
    }
    comparison.elsewhere = elsewhere;
    comparison.added_fields = added_fields;
    comparison
}

/// Compares the bundle's catalog with the app of the workspace, read on
/// `conn` (the owner's, bound to the importer, who administers it).
pub(crate) async fn compare(
    conn: &mut PgConnection,
    workspace: i64,
    app: &str,
    bundle: &Value,
    importer: Uuid,
) -> Result<Comparison, Error> {
    let id = crate::structure::app_id(&mut *conn, workspace, app).await?;
    let here = Value::Object(crate::backup::app_rows(&mut *conn, workspace, id).await?);
    // The names the tables of other apps hold, and those in the trash.
    let others: Vec<String> = sqlx::query_scalar(
        "SELECT internal_name::text FROM meta.tbl WHERE workspace_id = $1 AND (app_id <> $2 OR state <> 'active')",
    )
    .bind(workspace)
    .bind(id)
    .fetch_all(&mut *conn)
    .await
    .map_err(internal)?;
    let roles = roles_here(conn, workspace, bundle).await?;
    Ok(compare_rows(bundle, &here, &others, &roles, importer))
}
