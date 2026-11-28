// SPDX-License-Identifier: MIT OR Apache-2.0

//! The DDL engine against PostgreSQL: after every change the catalog and the
//! real schema are compared, and the rights of the request role are tried
//! with real rows.
//!
//! The workspace of these tests ("Lab", created by Root, with the app `lab`)
//! has a real schema. Its members: Root and Alice are administrators, Olga
//! is editor, Bob is viewer. Carol is not a member.

mod common;

use common::*;
use no50kyear_auth::Principal;
use no50kyear_catalog::CatalogCache;
use no50kyear_catalog::testing::scalar_text;
use no50kyear_core::catalog::FieldType;
use no50kyear_core::catalog::{Action, OnDelete};
use no50kyear_core::error::ErrorKind;
use no50kyear_ddl::engine::{
    self, Change, Class, FieldInput, LinkInput, OptionInput, RuleInput, TableInput,
};
use no50kyear_ddl::followup::{self, Summary};
use no50kyear_ddl::structure::{self, AppInput, WorkspaceInput};
use serde_json::json;

struct Lab {
    w: World,
    /// Id of the workspace.
    ws: i64,
    schema: String,
}

async fn lab() -> Lab {
    let w = world().await;
    let made = structure::create_workspace(
        &w.t.db,
        &w.root,
        1,
        WorkspaceInput {
            name: "Lab".into(),
            main_locale: "en".into(),
            ..WorkspaceInput::default()
        },
    )
    .await
    .unwrap();
    w.t.owner_sql(&format!(
        "INSERT INTO meta.membership VALUES ({0}, '{1}', 'admin'), ({0}, '{2}', 'editor'), ({0}, '{3}', 'viewer')",
        made.id, w.alice.user_id, w.olga.user_id, w.bob.user_id
    ))
    .await;
    let app = AppInput {
        name: "Lab".into(),
        ..AppInput::default()
    };
    structure::create_app(&w.t.db, &w.alice, made.id, app)
        .await
        .unwrap();
    Lab {
        schema: format!("ws_{}", made.id),
        ws: made.id,
        w,
    }
}

impl Lab {
    async fn apply(&self, change: Change) -> engine::Applied {
        engine::apply(&self.w.t.db, &self.w.alice, self.ws, &change, true)
            .await
            .unwrap_or_else(|e| panic!("{change:?}: {e:?}"))
    }

    /// Creates a table and returns its physical name.
    async fn table(&self, name: &str) -> String {
        let done = self
            .apply(Change::CreateTable {
                app: "lab".into(),
                table: TableInput {
                    name: name.into(),
                    ..TableInput::default()
                },
            })
            .await;
        self.physical(&done.table.unwrap()).await
    }

    /// Adds a field and returns its column.
    async fn field(&self, table: &str, input: FieldInput) -> String {
        let done = self
            .apply(Change::AddField {
                table: table.into(),
                field: input,
            })
            .await;
        self.column(table, &done.field.unwrap()).await
    }

    async fn physical(&self, table: &str) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT physical_name FROM meta.tbl WHERE workspace_id = {} AND internal_name = '{table}'",
                self.ws
            ),
        )
        .await
    }

    async fn column(&self, table: &str, field: &str) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT f.physical_column FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id \
                 WHERE t.workspace_id = {} AND t.internal_name = '{table}' AND f.internal_name = '{field}'",
                self.ws
            ),
        )
        .await
    }

    /// The columns of a physical table: `name:type`, `!` for NOT NULL, `=default`.
    async fn columns(&self, physical: &str) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT coalesce(string_agg(a.attname || ':' || format_type(a.atttypid, a.atttypmod) \
                   || CASE WHEN a.attnotnull THEN '!' ELSE '' END \
                   || coalesce('=' || pg_get_expr(d.adbin, d.adrelid), ''), ' ' ORDER BY a.attnum), '') \
                 FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
                 WHERE a.attrelid = to_regclass('{}.{physical}') AND a.attnum > 9 AND NOT a.attisdropped",
                self.schema
            ),
        )
        .await
    }

    /// Indexes and constraints of the schema that belong to fields.
    async fn field_objects(&self) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT coalesce(string_agg(name, ' ' ORDER BY name), '') FROM ( \
                   SELECT 'index:' || indexname AS name FROM pg_indexes WHERE schemaname = '{0}' AND indexname ~ '^f_' \
                   UNION ALL SELECT 'constraint:' || conname FROM pg_constraint c JOIN pg_namespace n ON n.oid = c.connamespace \
                             WHERE n.nspname = '{0}' AND conname ~ '^f_') x",
                self.schema
            ),
        )
        .await
    }

    /// The columns of the readable view of a table.
    async fn view(&self, name: &str) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT coalesce(string_agg(column_name::text, ',' ORDER BY ordinal_position), '') \
                 FROM information_schema.columns WHERE table_schema = '{}_v' AND table_name = '{name}'",
                self.schema
            ),
        )
        .await
    }

    /// Everything a refused or failed change must leave as it was.
    async fn state(&self) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT (SELECT coalesce(jsonb_agg(to_jsonb(t) ORDER BY t.id), '[]') FROM meta.tbl t WHERE workspace_id = {0})::text \
                 || (SELECT coalesce(jsonb_agg(to_jsonb(f) ORDER BY f.id), '[]') FROM meta.field f WHERE workspace_id = {0})::text \
                 || (SELECT structure_rev FROM meta.workspace WHERE id = {0}) \
                 || (SELECT count(*) FROM meta.structure_migration) || '/' || (SELECT count(*) FROM meta.structure_followup) \
                 || (SELECT coalesce(string_agg(c.relname || '.' || a.attname, ',' ORDER BY c.relname, a.attnum), '') \
                     FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid JOIN pg_namespace n ON n.oid = c.relnamespace \
                     WHERE n.nspname IN ('{1}', '{1}_v') AND a.attnum > 0 AND NOT a.attisdropped AND c.relkind IN ('r', 'v'))",
                self.ws, self.schema
            ),
        )
        .await
    }

    /// Rows of a table the full-text search finds for a word.
    async fn hits(&self, physical: &str, word: &str) -> i64 {
        self.w
            .t
            .count(&format!(
                "SELECT count(*) FROM {}.{physical} WHERE search @@ to_tsquery('simple', '{word}')",
                self.schema
            ))
            .await
    }

    async fn followups(&self) -> Summary {
        followup::run_pending(&self.w.t.db, self.ws).await.unwrap()
    }

    /// Runs a statement as `no50kyear_app` in a request transaction of `who`.
    async fn as_user(&self, who: &Principal, sql: &str) -> Result<u64, String> {
        let mut tx = who.begin(&self.w.t.db).await.unwrap();
        let done = sqlx::query(sqlx::AssertSqlSafe(sql.to_string()))
            .execute(&mut *tx)
            .await;
        match done {
            Ok(done) => {
                tx.commit().await.unwrap();
                Ok(done.rows_affected())
            }
            Err(sqlx::Error::Database(e)) => Err(e.message().to_string()),
            Err(e) => Err(e.to_string()),
        }
    }

    async fn count_as(&self, who: &Principal, physical: &str) -> Result<i64, String> {
        let mut tx = who.begin(&self.w.t.db).await.unwrap();
        let sql = format!("SELECT count(*) FROM {}.{physical}", self.schema);
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| e.to_string())
    }
}

fn text(name: &str) -> FieldInput {
    FieldInput::new(name, FieldType::Text)
}

fn update(table: &str, field: &str, input: FieldInput) -> Change {
    Change::UpdateField {
        table: table.into(),
        field: field.into(),
        input,
    }
}

// ---------------------------------------------------------------- tables

#[tokio::test]
async fn a_new_table_has_system_columns_forced_row_security_a_view_and_its_rules() {
    let lab = lab().await;
    let db = &lab.w.t.db;
    let change = Change::CreateTable {
        app: "lab".into(),
        table: TableInput {
            name: "Stock Items".into(),
            internal_name: String::new(),
            icon: Some("📦".into()),
            display_field: None,
            attachments: None,
        },
    };
    // A dry run tells what would happen and leaves nothing behind.
    let before = lab.state().await;
    let planned = engine::plan(db, &lab.w.alice, lab.ws, &change)
        .await
        .unwrap();
    assert_eq!(planned.class, Class::Instant);
    assert!(
        planned.statements[0]
            .sql
            .starts_with(&format!("CREATE TABLE {}.t_", lab.schema))
    );
    assert!(planned.statements.iter().all(|s| !s.later));
    assert_eq!(lab.state().await, before);

    let done = engine::apply(db, &lab.w.alice, lab.ws, &change, false)
        .await
        .unwrap();
    assert_eq!(done.table.as_deref(), Some("stock_items"));
    assert_eq!(done.plan.statements.len(), planned.statements.len());
    let physical = lab.physical("stock_items").await;

    let shape = scalar_text(
        &lab.w.t,
        &format!(
            "SELECT string_agg(a.attname || ':' || format_type(a.atttypid, a.atttypmod) || CASE WHEN a.attnotnull THEN '!' ELSE '' END, ' ' ORDER BY a.attnum) \
               || ' rls=' || c.relrowsecurity || '/' || c.relforcerowsecurity \
               || ' owner=' || pg_get_userbyid(c.relowner) \
             FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 \
             WHERE c.oid = '{}.{physical}'::regclass GROUP BY c.oid",
            lab.schema
        ),
    )
    .await;
    assert_eq!(
        shape,
        "id:bigint! created_at:timestamp with time zone! created_by:uuid! updated_at:timestamp with time zone! \
         updated_by:uuid rev:bigint! search:tsvector search_text:text pos:jsonb rls=true/true owner=no50kyear_owner"
    );
    let policies = scalar_text(
        &lab.w.t,
        &format!(
            "SELECT string_agg(policyname || ':' || cmd || ':' || array_to_string(roles, ','), ' ' ORDER BY policyname) \
             FROM pg_policies WHERE schemaname = '{}' AND tablename = '{physical}'",
            lab.schema
        ),
    )
    .await;
    assert_eq!(
        policies,
        "nx_create:INSERT:no50kyear_app nx_delete:DELETE:no50kyear_app nx_edit:UPDATE:no50kyear_app nx_read:SELECT:no50kyear_app"
    );
    assert_eq!(
        lab.view("stock_items").await,
        "id,created_at,created_by,updated_at,updated_by,rev"
    );
    // The catalog: the table, its baseline rules, its first view, the log entry.
    let rules = scalar_text(
        &lab.w.t,
        "SELECT string_agg(action || '=' || array_to_string(roles, '+'), ' ' ORDER BY action) FROM meta.permission_rule r \
         JOIN meta.tbl t ON t.id = r.tbl_id WHERE t.internal_name = 'stock_items'",
    )
    .await;
    assert_eq!(
        rules,
        "create=editor delete=editor edit=editor read=editor+viewer"
    );
    let mut tx = lab.w.alice.begin(db).await.unwrap();
    let catalog = CatalogCache::new().get(&mut tx, lab.ws).await.unwrap();
    let table = catalog
        .table("stock_items")
        .expect("the table is in the catalog");
    assert_eq!(
        (table.name.as_str(), table.icon.as_deref()),
        ("Stock Items", Some("📦"))
    );
    assert_eq!(table.physical_name, physical);
    assert!(catalog.view(table.id, "all").is_some());
    drop(tx);
    let log = scalar_text(
        &lab.w.t,
        &format!(
            "SELECT class || ' ' || jsonb_array_length(statements) || ' ' || (before = 'null') || ' ' || (after->'tbl'->>'internal_name') \
             FROM meta.structure_migration WHERE id = {}",
            done.migration_id
        ),
    )
    .await;
    assert_eq!(
        log,
        format!("instant {} true stock_items", planned.statements.len())
    );

    // The same name again gets another internal name; a given one that is taken is refused.
    assert_eq!(
        lab.table("Stock Items").await,
        lab.physical("stock_items_2").await
    );
    let taken = Change::CreateTable {
        app: "lab".into(),
        table: TableInput {
            name: "Other".into(),
            internal_name: "stock_items".into(),
            icon: None,
            display_field: None,
            attachments: None,
        },
    };
    assert_eq!(
        fields(engine::apply(db, &lab.w.alice, lab.ws, &taken, true).await),
        one("internal_name", "structure.internal_name_taken")
    );
    let nowhere = Change::CreateTable {
        app: "nothing".into(),
        table: TableInput {
            name: "X".into(),
            ..TableInput::default()
        },
    };
    refused(
        engine::apply(db, &lab.w.alice, lab.ws, &nowhere, true).await,
        ErrorKind::NotFound,
        "app.not_found",
    );
}

#[tokio::test]
async fn the_request_role_reads_and_writes_rows_as_the_baseline_roles_allow() {
    let lab = lab().await;
    let t = lab.table("Items").await;
    let name = lab
        .field(
            "items",
            FieldInput {
                searchable: true,
                ..text("Name")
            },
        )
        .await;
    let s = &lab.schema;
    let (alice, olga, bob, carol) = (&lab.w.alice, &lab.w.olga, &lab.w.bob, &lab.w.carol);
    let insert = format!(
        "INSERT INTO {s}.{t} (created_by, {name}) VALUES ((SELECT meta.ctx_user()), 'Bolt M8')"
    );

    // Administrator and editor write; viewer and stranger do not.
    assert_eq!(lab.as_user(alice, &insert).await, Ok(1));
    assert_eq!(lab.as_user(olga, &insert).await, Ok(1));
    for who in [bob, carol] {
        let refusal = lab.as_user(who, &insert).await.unwrap_err();
        assert!(refusal.contains("row-level security"), "{refusal}");
    }
    // Nobody writes a row in another user's name.
    let forged = format!(
        "INSERT INTO {s}.{t} (created_by, {name}) VALUES ('{}', 'x')",
        bob.user_id
    );
    assert!(
        lab.as_user(alice, &forged)
            .await
            .unwrap_err()
            .contains("row-level security")
    );

    // Every member reads; a stranger sees an empty table.
    assert_eq!(lab.count_as(alice, &t).await, Ok(2));
    assert_eq!(lab.count_as(bob, &t).await, Ok(2));
    assert_eq!(lab.count_as(carol, &t).await, Ok(0));
    // The viewer's update and delete touch no row.
    assert_eq!(
        lab.as_user(bob, &format!("UPDATE {s}.{t} SET {name} = 'x'"))
            .await,
        Ok(0)
    );
    assert_eq!(
        lab.as_user(bob, &format!("DELETE FROM {s}.{t}")).await,
        Ok(0)
    );
    assert_eq!(
        lab.as_user(olga, &format!("UPDATE {s}.{t} SET {name} = 'Nut M8', rev = rev + 1, updated_at = now() WHERE id = 1")).await,
        Ok(1)
    );
    // What identifies a row, and who made it, cannot be changed by anyone.
    for column in [
        "id = DEFAULT",
        "created_at = now()",
        "created_by = created_by",
        "search = NULL",
    ] {
        let refusal = lab
            .as_user(alice, &format!("UPDATE {s}.{t} SET {column}"))
            .await
            .unwrap_err();
        assert!(refusal.contains("permission denied"), "{column}: {refusal}");
    }
    // An id cannot be chosen either (the column is an identity, and not granted).
    let chosen =
        format!("INSERT INTO {s}.{t} (id, created_by) VALUES (99, (SELECT meta.ctx_user()))");
    assert!(lab.as_user(alice, &chosen).await.is_err());
    // Nor can the request role change the table itself.
    for sql in [
        format!("ALTER TABLE {s}.{t} DISABLE ROW LEVEL SECURITY"),
        format!("DROP TABLE {s}.{t}"),
        format!("TRUNCATE {s}.{t}"),
    ] {
        assert!(lab.as_user(alice, &sql).await.is_err(), "{sql}");
    }

    // The trigger keeps the search column, from the searchable field.
    let found = lab
        .w
        .t
        .count(&format!(
            "SELECT count(*) FROM {s}.{t} WHERE search @@ to_tsquery('simple', 'nut')"
        ))
        .await;
    assert_eq!(found, 1);
    // The readable view shows the rows under the names builders gave.
    let seen = scalar_text(
        &lab.w.t,
        &format!("SELECT string_agg(name, ',' ORDER BY id) FROM {s}_v.items"),
    )
    .await;
    assert_eq!(seen, "Nut M8,Bolt M8");
    assert_eq!(
        lab.as_user(olga, &format!("DELETE FROM {s}.{t} WHERE id = 2"))
            .await,
        Ok(1)
    );
}

#[tokio::test]
async fn a_table_is_renamed_trashed_restored_and_purged() {
    let lab = lab().await;
    let db = &lab.w.t.db;
    let t = lab.table("Items").await;
    let name = lab.field("items", text("Name")).await;
    let s = &lab.schema;
    lab.as_user(
        &lab.w.alice,
        &format!(
            "INSERT INTO {s}.{t} (created_by, {name}) VALUES ((SELECT meta.ctx_user()), 'kept')"
        ),
    )
    .await
    .unwrap();

    // Renaming is catalog only, and moves the readable view.
    let done = lab
        .apply(Change::UpdateTable {
            table: "items".into(),
            input: TableInput {
                name: "Parts".into(),
                internal_name: "parts".into(),
                icon: None,
                display_field: None,
                attachments: None,
            },
        })
        .await;
    assert_eq!(
        (done.plan.class, done.table.as_deref()),
        (Class::Instant, Some("parts"))
    );
    assert_eq!(lab.physical("parts").await, t);
    assert_eq!(lab.view("items").await, "");
    assert!(lab.view("parts").await.ends_with(",name"));

    // Trashing needs confirmation; without it nothing happens.
    let trash = Change::TrashTable {
        table: "parts".into(),
    };
    let before = lab.state().await;
    refused(
        engine::apply(db, &lab.w.alice, lab.ws, &trash, false).await,
        ErrorKind::Conflict,
        "structure.confirmation_needed",
    );
    assert_eq!(lab.state().await, before);
    assert_eq!(
        engine::plan(db, &lab.w.alice, lab.ws, &trash)
            .await
            .unwrap()
            .class,
        Class::Destructive
    );
    lab.apply(trash.clone()).await;
    assert_eq!(lab.physical("parts").await, format!("_trash_{t}"));
    assert_eq!(lab.view("parts").await, "");
    // The rows are kept and closed to requests.
    assert_eq!(
        lab.w
            .t
            .count(&format!("SELECT count(*) FROM {s}._trash_{t}"))
            .await,
        1
    );
    assert!(
        lab.count_as(&lab.w.alice, &format!("_trash_{t}"))
            .await
            .unwrap_err()
            .contains("permission denied")
    );
    // A trashed table is not there for changes, and cannot be trashed twice.
    for change in [
        trash.clone(),
        Change::AddField {
            table: "parts".into(),
            field: text("X"),
        },
        Change::UpdateTable {
            table: "parts".into(),
            input: TableInput {
                name: "X".into(),
                ..TableInput::default()
            },
        },
    ] {
        refused(
            engine::apply(db, &lab.w.alice, lab.ws, &change, true).await,
            ErrorKind::NotFound,
            "table.not_found",
        );
    }
    // Its app cannot be deleted while it exists.
    refused(
        structure::delete_app(db, &lab.w.alice, lab.ws, "lab").await,
        ErrorKind::Conflict,
        "app.not_empty",
    );

    // Restored: as before, readable and writable.
    lab.apply(Change::RestoreTable {
        table: "parts".into(),
    })
    .await;
    assert_eq!(lab.physical("parts").await, t);
    assert_eq!(lab.count_as(&lab.w.bob, &t).await, Ok(1));
    assert_eq!(
        lab.as_user(
            &lab.w.olga,
            &format!("UPDATE {s}.{t} SET {name} = 'still kept'")
        )
        .await,
        Ok(1)
    );
    assert!(lab.view("parts").await.ends_with(",name"));
    refused(
        engine::apply(
            db,
            &lab.w.alice,
            lab.ws,
            &Change::RestoreTable {
                table: "parts".into(),
            },
            true,
        )
        .await,
        ErrorKind::NotFound,
        "table.not_found",
    );

    // Purging: only from the trash, only confirmed; then nothing is left.
    let purge = Change::PurgeTable {
        table: "parts".into(),
    };
    refused(
        engine::apply(db, &lab.w.alice, lab.ws, &purge, true).await,
        ErrorKind::Conflict,
        "table.not_trashed",
    );
    lab.apply(trash).await;
    refused(
        engine::apply(db, &lab.w.alice, lab.ws, &purge, false).await,
        ErrorKind::Conflict,
        "structure.confirmation_needed",
    );
    let done = lab.apply(purge).await;
    assert_eq!(done.table, None);
    let left = lab
        .w
        .t
        .count(&format!(
            "SELECT (SELECT count(*) FROM meta.tbl WHERE workspace_id = {0}) + (SELECT count(*) FROM meta.field WHERE workspace_id = {0}) \
             + (SELECT count(*) FROM meta.view WHERE workspace_id = {0}) + (SELECT count(*) FROM meta.permission_rule WHERE workspace_id = {0}) \
             + (SELECT count(*) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = '{1}' AND c.relname LIKE '%t\\_%' AND c.relname NOT LIKE 'comment%') \
             + (SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = '{1}')",
            lab.ws, lab.schema
        ))
        .await;
    assert_eq!(left, 0);
    structure::delete_app(db, &lab.w.alice, lab.ws, "lab")
        .await
        .unwrap();
}

// ---------------------------------------------------------------- fields

#[tokio::test]
async fn fields_of_every_type_get_their_column_default_and_place_in_the_view() {
    let lab = lab().await;
    let t = lab.table("Items").await;
    let add = |name: &str, ty, default: serde_json::Value| FieldInput {
        default: (!default.is_null()).then_some(default),
        ..FieldInput::new(name, ty)
    };
    let mut columns = Vec::new();
    for input in [
        add("Name", FieldType::Text, json!("new")),
        add("Notes", FieldType::Multiline, json!(null)),
        add("Stock", FieldType::Number, json!("0.50")),
        add("Active", FieldType::Bool, json!(true)),
        add("Since", FieldType::Date, json!("2026-11-22")),
        add("Opens", FieldType::Time, json!("08:30")),
        add(
            "Checked at",
            FieldType::Datetime,
            json!("2026-11-22T10:00:00Z"),
        ),
    ] {
        columns.push(lab.field("items", input).await);
    }
    let c = &columns;
    assert_eq!(
        lab.columns(&t).await,
        format!(
            "{}:text='new'::text {}:text {}:numeric=0.50 {}:boolean=true {}:date='2026-11-22'::date \
             {}:time without time zone='08:30:00'::time without time zone \
             {}:timestamp with time zone='2026-11-22 10:00:00+00'::timestamp with time zone",
            c[0], c[1], c[2], c[3], c[4], c[5], c[6]
        )
    );
    assert_eq!(
        lab.view("items").await,
        "id,created_at,created_by,updated_at,updated_by,rev,name,notes,stock,active,since,opens,checked_at"
    );
    // Physical names come from one sequence and are never reused.
    let mut numbers: Vec<i64> = c.iter().map(|n| n[2..].parse().unwrap()).collect();
    numbers.dedup();
    assert_eq!(numbers.len(), 7);
    assert!(numbers.windows(2).all(|p| p[0] < p[1]));
    // Positions follow the order of creation; a row written without values gets the defaults.
    assert_eq!(
        scalar_text(
            &lab.w.t,
            "SELECT string_agg(internal_name, ',' ORDER BY position) FROM meta.field WHERE workspace_id = 4"
        )
        .await,
        "name,notes,stock,active,since,opens,checked_at"
    );
    lab.as_user(
        &lab.w.olga,
        &format!(
            "INSERT INTO {}.{t} (created_by) VALUES ((SELECT meta.ctx_user()))",
            lab.schema
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!(
                "SELECT name || '|' || stock || '|' || active || '|' || since FROM {}_v.items",
                lab.schema
            )
        )
        .await,
        "new|0.50|true|2026-11-22"
    );
}

#[tokio::test]
async fn bad_input_for_a_field_is_named_and_nothing_is_created() {
    let lab = lab().await;
    lab.table("Items").await;
    let db = &lab.w.t.db;
    let before = lab.state().await;
    let add = |input: FieldInput| Change::AddField {
        table: "items".into(),
        field: input,
    };
    let cases: Vec<(FieldInput, &str, &'static str)> = vec![
        (text(""), "name", "structure.name_not_valid"),
        (
            FieldInput {
                internal_name: "Not Valid".into(),
                ..text("X")
            },
            "internal_name",
            "structure.internal_name_not_valid",
        ),
        (
            FieldInput {
                internal_name: "created_at".into(),
                ..text("X")
            },
            "internal_name",
            "structure.internal_name_reserved",
        ),
        // Every type is available now; a list of links needs the table it links to.
        (
            FieldInput::new("Status", FieldType::LinkMany),
            "target",
            "field.link_needs_target",
        ),
        (
            FieldInput {
                indexed: true,
                ..FieldInput::new("Where", FieldType::Location)
            },
            "type",
            "field.no_index_on_location",
        ),
        (
            FieldInput {
                default: Some(json!({"address": "Hall 3"})),
                ..FieldInput::new("Where", FieldType::Location)
            },
            "default",
            "field.default_not_valid",
        ),
        (
            FieldInput {
                unique: true,
                ..FieldInput::new("Body", FieldType::RichText)
            },
            "type",
            "field.no_index_on_long_text",
        ),
        (
            FieldInput {
                indexed: true,
                ..FieldInput::new("Notes", FieldType::Multiline)
            },
            "type",
            "field.no_index_on_long_text",
        ),
        (
            FieldInput {
                unique: true,
                ..FieldInput::new("Flag", FieldType::Bool)
            },
            "unique",
            "field.no_unique_on_yes_no",
        ),
        (
            FieldInput {
                default: Some(json!("abc")),
                ..FieldInput::new("Stock", FieldType::Number)
            },
            "default",
            "field.default_not_valid",
        ),
        (
            FieldInput {
                default: Some(json!("0; DROP TABLE x")),
                ..FieldInput::new("Stock", FieldType::Number)
            },
            "default",
            "field.default_not_valid",
        ),
        (
            FieldInput {
                default: Some(json!(5)),
                ..text("Name")
            },
            "default",
            "field.default_not_valid",
        ),
    ];
    for (input, field, code) in cases {
        let label = format!("{input:?}");
        assert_eq!(
            fields(engine::apply(db, &lab.w.alice, lab.ws, &add(input), true).await),
            one(field, code),
            "{label}"
        );
    }
    refused(
        engine::apply(
            db,
            &lab.w.alice,
            lab.ws,
            &Change::AddField {
                table: "nothing".into(),
                field: text("X"),
            },
            true,
        )
        .await,
        ErrorKind::NotFound,
        "table.not_found",
    );
    assert_eq!(lab.state().await, before);

    // Names: made from the label, numbered when taken, never a system column.
    assert_eq!(
        lab.apply(add(text("Name"))).await.field.as_deref(),
        Some("name")
    );
    assert_eq!(
        lab.apply(add(text("Name"))).await.field.as_deref(),
        Some("name_2")
    );
    assert_eq!(
        lab.apply(add(text("Id"))).await.field.as_deref(),
        Some("id_2")
    );
    assert_eq!(
        fields(
            engine::apply(
                db,
                &lab.w.alice,
                lab.ws,
                &add(FieldInput {
                    internal_name: "name".into(),
                    ..text("X")
                }),
                true
            )
            .await
        ),
        one("internal_name", "structure.internal_name_taken")
    );
    // A text default with a quote in it is a value, not SQL.
    let column = lab
        .field(
            "items",
            FieldInput {
                default: Some(json!("it's; DROP TABLE x; --")),
                ..text("Quoted")
            },
        )
        .await;
    assert!(
        lab.columns(&lab.physical("items").await)
            .await
            .contains(&format!("{column}:text='it''s; DROP TABLE x; --'::text"))
    );
}

#[tokio::test]
async fn a_required_field_is_added_at_once_or_made_required_without_blocking() {
    let lab = lab().await;
    let db = &lab.w.t.db;
    let t = lab.table("Items").await;
    let s = &lab.schema;
    // On an empty table a required field needs no default.
    let name = lab
        .field(
            "items",
            FieldInput {
                required: true,
                ..text("Name")
            },
        )
        .await;
    assert_eq!(lab.columns(&t).await, format!("{name}:text!"));
    for n in 1..=3 {
        lab.as_user(&lab.w.alice, &format!("INSERT INTO {s}.{t} (created_by, {name}) VALUES ((SELECT meta.ctx_user()), 'row {n}')")).await.unwrap();
    }
    // With rows it does: they would all break the rule.
    let add = |input: FieldInput| Change::AddField {
        table: "items".into(),
        field: input,
    };
    assert_eq!(
        fields(
            engine::apply(
                db,
                &lab.w.alice,
                lab.ws,
                &add(FieldInput {
                    required: true,
                    ..text("Code")
                }),
                true
            )
            .await
        ),
        one("default", "field.required_needs_default")
    );
    let done = lab
        .apply(add(FieldInput {
            required: true,
            default: Some(json!("-")),
            ..text("Code")
        }))
        .await;
    assert_eq!(done.plan.class, Class::Instant);
    let code = lab.column("items", "code").await;
    assert!(
        lab.columns(&t)
            .await
            .ends_with(&format!("{code}:text!='-'::text"))
    );
    assert_eq!(
        lab.w
            .t
            .count(&format!("SELECT count(*) FROM {s}.{t} WHERE {code} = '-'"))
            .await,
        3
    );

    // An existing field with empty values is made required: new writes must
    // obey at once, the rows there are get checked afterwards.
    let size = lab
        .field("items", FieldInput::new("Size", FieldType::Number))
        .await;
    let required = FieldInput {
        required: true,
        ..FieldInput::new("Size", FieldType::Number)
    };
    let done = lab.apply(update("items", "size", required.clone())).await;
    assert_eq!(done.plan.class, Class::Scan);
    let later: Vec<&str> = done
        .plan
        .statements
        .iter()
        .filter(|x| x.later)
        .map(|x| x.sql.as_str())
        .collect();
    assert_eq!(later.len(), 3);
    assert!(later[0].ends_with(&format!("VALIDATE CONSTRAINT {size}_nn")));
    let refusal = lab
        .as_user(
            &lab.w.alice,
            &format!(
                "INSERT INTO {s}.{t} (created_by, {name}) VALUES ((SELECT meta.ctx_user()), 'x')"
            ),
        )
        .await
        .unwrap_err();
    assert!(refusal.contains(&format!("{size}_nn")), "{refusal}");
    // The job that runs the follow-ups is queued for the workspace, in the name of the administrator.
    let queued = scalar_text(&lab.w.t, "SELECT string_agg(kind || ':' || workspace_id || ':' || (created_by IS NOT NULL), ',') FROM meta.job").await;
    assert_eq!(queued, format!("structure.followups:{}:true", lab.ws));

    // Three rows have no size: the check fails, says why, and holds back what builds on it.
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 0,
            failed: 1
        }
    );
    let states = || {
        scalar_text(
            &lab.w.t,
            "SELECT string_agg(kind || '=' || state || '/' || attempts, ' ' ORDER BY position) FROM meta.structure_followup",
        )
    };
    assert_eq!(
        states().await,
        "validate=failed/1 set_not_null=pending/0 set_not_null=pending/0"
    );
    let error = scalar_text(
        &lab.w.t,
        "SELECT error FROM meta.structure_followup WHERE state = 'failed'",
    )
    .await;
    assert!(error.contains("violated by some row"), "{error}");
    assert_eq!(lab.followups().await, Summary::default());

    // The values are filled in, the administrator tries again.
    lab.w
        .t
        .owner_sql(&format!("UPDATE {s}.{t} SET {size} = 1"))
        .await;
    refused(
        followup::retry_failed(db, &lab.w.olga, lab.ws).await,
        ErrorKind::Forbidden,
        "structure.forbidden",
    );
    refused(
        followup::retry_failed(db, &lab.w.carol, lab.ws).await,
        ErrorKind::NotFound,
        "workspace.not_found",
    );
    assert_eq!(
        followup::retry_failed(db, &lab.w.alice, lab.ws)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 3,
            failed: 0
        }
    );
    assert_eq!(
        states().await,
        "validate=ready/2 set_not_null=ready/1 set_not_null=ready/1"
    );
    assert!(lab.columns(&t).await.ends_with(&format!("{size}:numeric!")));
    assert_eq!(lab.field_objects().await, "");

    // Taken back: the column allows empty values again.
    let done = lab
        .apply(update(
            "items",
            "size",
            FieldInput::new("Size", FieldType::Number),
        ))
        .await;
    assert_eq!(done.plan.class, Class::Instant);
    assert!(lab.columns(&t).await.ends_with(&format!("{size}:numeric")));
    // Made required together with a default: the records without a value get
    // the default, as a change of theirs, and then the rule holds for all.
    let weight = lab
        .field("items", FieldInput::new("Weight", FieldType::Number))
        .await;
    lab.w
        .t
        .owner_sql(&format!("UPDATE {s}.{t} SET {weight} = 5 WHERE id = 1"))
        .await;
    let revs = scalar_text(
        &lab.w.t,
        &format!("SELECT string_agg(rev::text, ',' ORDER BY id) FROM {s}.{t}"),
    )
    .await;
    let done = lab
        .apply(update(
            "items",
            "weight",
            FieldInput {
                required: true,
                default: Some(json!("1.5")),
                ..FieldInput::new("Weight", FieldType::Number)
            },
        ))
        .await;
    assert_eq!(done.plan.class, Class::Rewrite);
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 4,
            failed: 0
        }
    );
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!("SELECT string_agg({weight}::text, ',' ORDER BY id) FROM {s}.{t}")
        )
        .await,
        "5,1.5,1.5"
    );
    assert!(
        lab.columns(&t)
            .await
            .ends_with(&format!("{weight}:numeric!=1.5"))
    );
    // The record that had a value is untouched; the others have a new revision and an entry in the history.
    let after = scalar_text(
        &lab.w.t,
        &format!("SELECT string_agg(rev::text, ',' ORDER BY id) FROM {s}.{t}"),
    )
    .await;
    let (before, after): (Vec<i64>, Vec<i64>) = (
        revs.split(',').map(|r| r.parse().unwrap()).collect(),
        after.split(',').map(|r| r.parse().unwrap()).collect(),
    );
    assert_eq!(after, [before[0], before[1] + 1, before[2] + 1]);
    let filled = lab
        .w
        .t
        .count(&format!(
            "SELECT count(*) FROM {s}.history WHERE op = 'update' AND diff ? '{weight}' AND diff->'{weight}'->>1 = '1.5'"
        ))
        .await;
    assert_eq!(filled, 2);

    // Made required and taken back before the follow-ups ran: they are gone with it.
    lab.apply(update("items", "size", required)).await;
    lab.apply(update(
        "items",
        "size",
        FieldInput::new("Size", FieldType::Number),
    ))
    .await;
    assert_eq!(
        lab.w
            .t
            .count("SELECT count(*) FROM meta.structure_followup WHERE state <> 'ready'")
            .await,
        0
    );
    assert_eq!(lab.followups().await, Summary::default());
    assert_eq!(lab.field_objects().await, "");
}

#[tokio::test]
async fn unique_and_indexed_are_built_afterwards_and_dropped_when_taken_back() {
    let lab = lab().await;
    let t = lab.table("Items").await;
    let s = &lab.schema;
    let code = lab.field("items", text("Code")).await;
    for value in ["A", "B", "B"] {
        lab.as_user(&lab.w.alice, &format!("INSERT INTO {s}.{t} (created_by, {code}) VALUES ((SELECT meta.ctx_user()), '{value}')")).await.unwrap();
    }
    let with = |unique, indexed| FieldInput {
        unique,
        indexed,
        ..text("Code")
    };

    // An index: one follow-up, built without blocking.
    let done = lab.apply(update("items", "code", with(false, true))).await;
    assert_eq!(done.plan.class, Class::Scan);
    assert_eq!(lab.field_objects().await, "");
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 1,
            failed: 0
        }
    );
    assert_eq!(lab.field_objects().await, format!("index:{code}_ix"));

    // Unique while two rows have the same value: the build fails and says so.
    lab.apply(update("items", "code", with(true, true))).await;
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 0,
            failed: 1
        }
    );
    let error = scalar_text(
        &lab.w.t,
        "SELECT error FROM meta.structure_followup WHERE state = 'failed'",
    )
    .await;
    assert!(error.contains("could not create unique index"), "{error}");
    // The value is corrected; the half-built index is removed before the next try.
    lab.w
        .t
        .owner_sql(&format!("UPDATE {s}.{t} SET {code} = 'C' WHERE id = 3"))
        .await;
    followup::retry_failed(&lab.w.t.db, &lab.w.alice, lab.ws)
        .await
        .unwrap();
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 2,
            failed: 0
        }
    );
    assert_eq!(
        lab.field_objects().await,
        format!("constraint:{code}_uq index:{code}_ix index:{code}_uq")
    );
    let refusal = lab
        .as_user(
            &lab.w.olga,
            &format!(
                "INSERT INTO {s}.{t} (created_by, {code}) VALUES ((SELECT meta.ctx_user()), 'A')"
            ),
        )
        .await
        .unwrap_err();
    assert!(refusal.contains(&format!("{code}_uq")), "{refusal}");

    // Both taken back, one after the other.
    lab.apply(update("items", "code", with(false, true))).await;
    assert_eq!(lab.field_objects().await, format!("index:{code}_ix"));
    let done = lab.apply(update("items", "code", with(false, false))).await;
    assert_eq!(done.plan.class, Class::Instant);
    assert_eq!(lab.field_objects().await, "");
    assert_eq!(
        lab.as_user(
            &lab.w.olga,
            &format!(
                "INSERT INTO {s}.{t} (created_by, {code}) VALUES ((SELECT meta.ctx_user()), 'A')"
            )
        )
        .await,
        Ok(1)
    );

    // Asked for and taken back before anything was built: nothing is built later.
    lab.apply(update("items", "code", with(true, true))).await;
    lab.apply(update("items", "code", with(false, false))).await;
    assert_eq!(lab.followups().await, Summary::default());
    assert_eq!(lab.field_objects().await, "");
    // A new field can ask for both from the start.
    let sku = lab
        .field(
            "items",
            FieldInput {
                unique: true,
                indexed: true,
                ..text("SKU")
            },
        )
        .await;
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 3,
            failed: 0
        }
    );
    assert_eq!(
        lab.field_objects().await,
        format!("constraint:{sku}_uq index:{sku}_ix index:{sku}_uq")
    );
}

#[tokio::test]
async fn name_default_search_and_type_of_a_field_are_changed() {
    let lab = lab().await;
    let db = &lab.w.t.db;
    let t = lab.table("Items").await;
    let s = &lab.schema;
    let name = lab.field("items", text("Name")).await;
    let stock = lab.field("items", text("Stock")).await;
    lab.as_user(&lab.w.alice, &format!("INSERT INTO {s}.{t} (created_by, {name}, {stock}) VALUES ((SELECT meta.ctx_user()), 'Hex bolt', '12')")).await.unwrap();

    // Renaming touches the catalog and the view, not the column.
    let done = lab
        .apply(update(
            "items",
            "name",
            FieldInput {
                internal_name: "title".into(),
                ..text("Title")
            },
        ))
        .await;
    assert_eq!(
        (done.plan.class, done.field.as_deref()),
        (Class::Instant, Some("title"))
    );
    assert_eq!(lab.column("items", "title").await, name);
    assert!(lab.view("items").await.ends_with(",title,stock"));
    assert_eq!(
        fields(
            engine::apply(
                db,
                &lab.w.alice,
                lab.ws,
                &update(
                    "items",
                    "title",
                    FieldInput {
                        internal_name: "stock".into(),
                        ..text("Title")
                    }
                ),
                true
            )
            .await
        ),
        one("internal_name", "structure.internal_name_taken")
    );
    refused(
        engine::apply(
            db,
            &lab.w.alice,
            lab.ws,
            &update("items", "name", text("X")),
            true,
        )
        .await,
        ErrorKind::NotFound,
        "field.not_found",
    );

    // A default is set and removed.
    lab.apply(update(
        "items",
        "title",
        FieldInput {
            default: Some(json!("unnamed")),
            ..text("Title")
        },
    ))
    .await;
    assert!(
        lab.columns(&t)
            .await
            .starts_with(&format!("{name}:text='unnamed'::text"))
    );
    lab.apply(update("items", "title", text("Title"))).await;
    assert!(
        lab.columns(&t)
            .await
            .starts_with(&format!("{name}:text {stock}"))
    );

    // Searchable: the trigger covers new rows at once, the row there is afterwards.
    let done = lab
        .apply(update(
            "items",
            "title",
            FieldInput {
                searchable: true,
                ..text("Title")
            },
        ))
        .await;
    assert_eq!(done.plan.class, Class::Rewrite);
    assert_eq!(lab.hits(&t, "bolt").await, 0);
    let rev_before = lab.w.t.count(&format!("SELECT rev FROM {s}.{t}")).await;
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 1,
            failed: 0
        }
    );
    assert_eq!(lab.hits(&t, "bolt").await, 1);
    // The refresh is no change of the record.
    assert_eq!(
        lab.w.t.count(&format!("SELECT rev FROM {s}.{t}")).await,
        rev_before
    );
    lab.apply(update("items", "title", text("Title"))).await;
    lab.followups().await;
    assert_eq!(lab.hits(&t, "bolt").await, 0);

    // Text to long text is the same column; text to a user has no way while there are rows.
    let done = lab
        .apply(update(
            "items",
            "stock",
            FieldInput::new("Stock", FieldType::Multiline),
        ))
        .await;
    assert_eq!(done.plan.class, Class::Instant);
    assert_eq!(
        scalar_text(
            &lab.w.t,
            "SELECT type FROM meta.field WHERE workspace_id = 4 AND internal_name = 'stock'"
        )
        .await,
        "multiline"
    );
    assert_eq!(
        fields(
            engine::apply(
                db,
                &lab.w.alice,
                lab.ws,
                &update("items", "stock", FieldInput::new("Stock", FieldType::User)),
                true
            )
            .await
        ),
        one("type", "field.type_change_needs_empty")
    );
    assert_eq!(
        scalar_text(&lab.w.t, &format!("SELECT {stock} FROM {s}.{t}")).await,
        "12"
    );
    // On an empty table the column is converted, with its new default.
    lab.w.t.owner_sql(&format!("DELETE FROM {s}.{t}")).await;
    lab.apply(update(
        "items",
        "stock",
        FieldInput {
            default: Some(json!("0")),
            indexed: true,
            ..FieldInput::new("Stock", FieldType::Number)
        },
    ))
    .await;
    assert!(
        lab.columns(&t)
            .await
            .ends_with(&format!("{stock}:numeric=0"))
    );
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 1,
            failed: 0
        }
    );
    assert_eq!(lab.field_objects().await, format!("index:{stock}_ix"));
}

#[tokio::test]
async fn a_field_is_trashed_restored_and_purged() {
    let lab = lab().await;
    let db = &lab.w.t.db;
    let t = lab.table("Items").await;
    let s = &lab.schema;
    let name = lab.field("items", text("Name")).await;
    let code = lab
        .field(
            "items",
            FieldInput {
                required: true,
                unique: true,
                indexed: true,
                searchable: true,
                default: Some(json!("x")),
                ..text("Code")
            },
        )
        .await;
    lab.followups().await;
    lab.as_user(&lab.w.alice, &format!("INSERT INTO {s}.{t} (created_by, {name}, {code}) VALUES ((SELECT meta.ctx_user()), 'a', 'K-1')")).await.unwrap();

    let trash = Change::TrashField {
        table: "items".into(),
        field: "code".into(),
    };
    let before = lab.state().await;
    refused(
        engine::apply(db, &lab.w.alice, lab.ws, &trash, false).await,
        ErrorKind::Conflict,
        "structure.confirmation_needed",
    );
    assert_eq!(lab.state().await, before);
    let done = lab.apply(trash.clone()).await;
    assert_eq!(done.plan.class, Class::Destructive);
    // The column keeps its values under another name; rules that would stop rows without it are gone.
    assert_eq!(
        lab.columns(&t).await,
        format!("{name}:text _trash_{code}:text")
    );
    assert_eq!(lab.field_objects().await, "");
    assert_eq!(
        scalar_text(&lab.w.t, &format!("SELECT _trash_{code} FROM {s}.{t}")).await,
        "K-1"
    );
    assert!(lab.view("items").await.ends_with(",rev,name"));
    assert_eq!(
        lab.as_user(
            &lab.w.olga,
            &format!(
                "INSERT INTO {s}.{t} (created_by, {name}) VALUES ((SELECT meta.ctx_user()), 'b')"
            )
        )
        .await,
        Ok(1)
    );
    assert!(
        lab.as_user(
            &lab.w.olga,
            &format!("UPDATE {s}.{t} SET _trash_{code} = 'y'")
        )
        .await
        .unwrap_err()
        .contains("permission denied")
    );
    assert_eq!(
        scalar_text(&lab.w.t, "SELECT state || required || unique_values || indexed || searchable || (trashed_at IS NOT NULL) FROM meta.field WHERE workspace_id = 4 AND internal_name = 'code'").await,
        "trashfalsefalsefalsefalsetrue"
    );
    // It was searchable: the search column is refreshed without it.
    lab.followups().await;
    assert_eq!(
        lab.w
            .t
            .count(&format!(
                "SELECT count(*) FROM {s}.{t} WHERE search @@ to_tsquery('simple', 'K-1')"
            ))
            .await,
        0
    );
    // A trashed field cannot be changed or trashed again; its name stays taken.
    refused(
        engine::apply(db, &lab.w.alice, lab.ws, &trash, true).await,
        ErrorKind::NotFound,
        "field.not_found",
    );
    refused(
        engine::apply(
            db,
            &lab.w.alice,
            lab.ws,
            &update("items", "code", text("X")),
            true,
        )
        .await,
        ErrorKind::NotFound,
        "field.not_found",
    );
    assert_eq!(
        lab.apply(Change::AddField {
            table: "items".into(),
            field: text("Code")
        })
        .await
        .field
        .as_deref(),
        Some("code_2")
    );

    // Restored as a plain field with its values.
    let restore = Change::RestoreField {
        table: "items".into(),
        field: "code".into(),
    };
    lab.apply(restore.clone()).await;
    assert!(lab.columns(&t).await.contains(&format!("{code}:text ")));
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!("SELECT code FROM {s}_v.items WHERE id = 1")
        )
        .await,
        "K-1"
    );
    assert_eq!(
        lab.as_user(
            &lab.w.olga,
            &format!("UPDATE {s}.{t} SET {code} = 'K-2' WHERE id = 1")
        )
        .await,
        Ok(1)
    );
    refused(
        engine::apply(db, &lab.w.alice, lab.ws, &restore, true).await,
        ErrorKind::NotFound,
        "field.not_found",
    );

    // Purged: from the trash only, confirmed only; the column and its catalog row are gone.
    let purge = Change::PurgeField {
        table: "items".into(),
        field: "code".into(),
    };
    refused(
        engine::apply(db, &lab.w.alice, lab.ws, &purge, true).await,
        ErrorKind::Conflict,
        "field.not_trashed",
    );
    lab.apply(trash).await;
    refused(
        engine::apply(db, &lab.w.alice, lab.ws, &purge, false).await,
        ErrorKind::Conflict,
        "structure.confirmation_needed",
    );
    lab.apply(purge.clone()).await;
    assert!(!lab.columns(&t).await.contains(&code));
    assert_eq!(
        lab.w
            .t
            .count(
                "SELECT count(*) FROM meta.field WHERE workspace_id = 4 AND internal_name = 'code'"
            )
            .await,
        0
    );
    refused(
        engine::apply(db, &lab.w.alice, lab.ws, &purge, true).await,
        ErrorKind::NotFound,
        "field.not_found",
    );
    assert_eq!(
        lab.w
            .t
            .count(&format!("SELECT count(*) FROM {s}.{t}"))
            .await,
        2
    );
}

// ---------------------------------------------------------------- rights, failures

fn every_change() -> Vec<Change> {
    let t = || "items".to_string();
    let f = || "name".to_string();
    vec![
        Change::CreateTable {
            app: "lab".into(),
            table: TableInput {
                name: "X".into(),
                ..TableInput::default()
            },
        },
        Change::UpdateTable {
            table: t(),
            input: TableInput {
                name: "X".into(),
                ..TableInput::default()
            },
        },
        Change::TrashTable { table: t() },
        Change::RestoreTable {
            table: "old".into(),
        },
        Change::PurgeTable {
            table: "old".into(),
        },
        Change::AddField {
            table: t(),
            field: text("X"),
        },
        Change::UpdateField {
            table: t(),
            field: f(),
            input: text("X"),
        },
        Change::TrashField {
            table: t(),
            field: f(),
        },
        Change::RestoreField {
            table: t(),
            field: "gone".into(),
        },
        Change::PurgeField {
            table: t(),
            field: "gone".into(),
        },
    ]
}

#[tokio::test]
async fn only_administrators_of_the_workspace_change_or_plan_its_structure() {
    let lab = lab().await;
    let db = &lab.w.t.db;
    lab.table("Items").await;
    lab.field("items", text("Name")).await;
    lab.field("items", text("Gone")).await;
    lab.apply(Change::TrashField {
        table: "items".into(),
        field: "gone".into(),
    })
    .await;
    lab.table("Old").await;
    lab.apply(Change::TrashTable {
        table: "old".into(),
    })
    .await;
    let before = lab.state().await;

    // Editor and viewer see the workspace; Carol is in another organization.
    let forbidden = (ErrorKind::Forbidden, "structure.forbidden");
    let not_found = (ErrorKind::NotFound, "workspace.not_found");
    for (who, (kind, code)) in [
        (&lab.w.olga, forbidden),
        (&lab.w.bob, forbidden),
        (&lab.w.carol, not_found),
    ] {
        for change in every_change() {
            refused(
                engine::apply(db, who, lab.ws, &change, true).await,
                kind,
                code,
            );
            refused(engine::plan(db, who, lab.ws, &change).await, kind, code);
        }
    }
    // Alice administers this workspace, not workspace 3, and not one that does not exist.
    for ws in [3, 999] {
        for change in every_change() {
            refused(
                engine::apply(db, &lab.w.alice, ws, &change, true).await,
                not_found.0,
                not_found.1,
            );
        }
    }
    assert_eq!(lab.state().await, before);
    // Every one of these changes is possible for her here (so the refusals above were about rights).
    for change in every_change() {
        engine::plan(db, &lab.w.alice, lab.ws, &change)
            .await
            .unwrap_or_else(|e| panic!("{change:?}: {e:?}"));
    }
    assert_eq!(lab.state().await, before);
}

#[tokio::test]
async fn a_change_that_fails_half_way_leaves_catalog_and_database_as_they_were() {
    let lab = lab().await;
    let db = &lab.w.t.db;
    let t = lab.table("Items").await;
    let s = &lab.schema;
    let name = lab.field("items", text("Name")).await;
    lab.field("items", text("Gone")).await;
    lab.apply(Change::TrashField {
        table: "items".into(),
        field: "gone".into(),
    })
    .await;
    lab.as_user(
        &lab.w.alice,
        &format!(
            "INSERT INTO {s}.{t} (created_by, {name}) VALUES ((SELECT meta.ctx_user()), 'kept')"
        ),
    )
    .await
    .unwrap();

    // Something outside the catalog is in the way of the last statement of each change.
    lab.w.t.owner_sql(&format!("CREATE VIEW {s}_v.parts AS SELECT 1 AS one; CREATE VIEW {s}.depends AS SELECT * FROM {s}.{t}")).await;
    let before = lab.state().await;
    let sequence = lab.w.t.count("SELECT last_value FROM meta.phys_seq").await;
    for change in [
        // The table and all its objects are created, then the readable view cannot be.
        Change::CreateTable {
            app: "lab".into(),
            table: TableInput {
                name: "Parts".into(),
                ..TableInput::default()
            },
        },
        // The catalog is updated and the old view dropped, then the new one cannot be created.
        Change::UpdateTable {
            table: "items".into(),
            input: TableInput {
                name: "Parts".into(),
                internal_name: "parts".into(),
                icon: None,
                display_field: None,
                attachments: None,
            },
        },
        // The catalog row is written, then the column of another view's table cannot be dropped.
        Change::PurgeField {
            table: "items".into(),
            field: "gone".into(),
        },
    ] {
        let failed = engine::apply(db, &lab.w.alice, lab.ws, &change, true)
            .await
            .expect_err("must fail");
        assert_eq!(failed.kind, ErrorKind::Internal, "{change:?}");
        assert_eq!(lab.state().await, before, "{change:?}");
    }
    // Physical names taken by a failed change are not handed out again.
    assert!(lab.w.t.count("SELECT last_value FROM meta.phys_seq").await > sequence);
    // The table still works, and with the obstacles gone so do the changes.
    assert_eq!(lab.count_as(&lab.w.bob, &t).await, Ok(1));
    assert!(lab.view("items").await.ends_with(",name"));
    lab.w
        .t
        .owner_sql(&format!("DROP VIEW {s}_v.parts; DROP VIEW {s}.depends"))
        .await;
    lab.apply(Change::PurgeField {
        table: "items".into(),
        field: "gone".into(),
    })
    .await;
    lab.table("Parts").await;
}

#[tokio::test]
async fn a_second_change_of_the_same_workspace_waits_and_then_gives_up() {
    let lab = lab().await;
    let db = &lab.w.t.db;
    // Another structure change holds the workspace.
    let mut holder = db.owner().begin().await.unwrap();
    sqlx::query("SELECT id FROM meta.workspace WHERE id = $1 FOR UPDATE")
        .bind(lab.ws)
        .execute(&mut *holder)
        .await
        .unwrap();
    let change = Change::CreateTable {
        app: "lab".into(),
        table: TableInput {
            name: "Items".into(),
            ..TableInput::default()
        },
    };
    let started = std::time::Instant::now();
    refused(
        engine::apply(db, &lab.w.alice, lab.ws, &change, true).await,
        ErrorKind::Busy,
        "structure.busy",
    );
    assert!(started.elapsed() >= std::time::Duration::from_millis(1900));
    holder.rollback().await.unwrap();
    engine::apply(db, &lab.w.alice, lab.ws, &change, true)
        .await
        .unwrap();
}

// ---------------------------------------------------------------- choices, addresses, users

impl Lab {
    /// The options of a field: `label[colour]`, `~` in front of an archived one, in their order.
    async fn options(&self, table: &str, field: &str) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT coalesce(string_agg(CASE WHEN o.archived THEN '~' ELSE '' END || o.label \
                   || coalesce('[' || o.color || ']', ''), ',' ORDER BY o.position), '') \
                 FROM meta.choice_option o JOIN meta.field f ON f.id = o.field_id JOIN meta.tbl t ON t.id = f.tbl_id \
                 WHERE t.workspace_id = {} AND t.internal_name = '{table}' AND f.internal_name = '{field}'",
                self.ws
            ),
        )
        .await
    }

    async fn option_id(&self, label: &str) -> i32 {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT id::text FROM meta.choice_option WHERE workspace_id = {} AND label = '{label}'",
                self.ws
            ),
        )
        .await
        .parse()
        .unwrap()
    }

    /// The options of a field as an input that changes nothing.
    async fn kept(&self, labels: &[&str]) -> Vec<OptionInput> {
        let mut all = Vec::new();
        for label in labels {
            all.push(OptionInput {
                id: Some(self.option_id(label).await),
                ..OptionInput::new(label)
            });
        }
        all
    }

    async fn try_apply(&self, change: Change) -> Result<engine::Applied, no50kyear_core::Error> {
        engine::apply(&self.w.t.db, &self.w.alice, self.ws, &change, true).await
    }
}

fn choice(name: &str, ty: FieldType, labels: &[&str]) -> FieldInput {
    FieldInput {
        options: Some(labels.iter().map(|l| OptionInput::new(l)).collect()),
        ..FieldInput::new(name, ty)
    }
}

#[tokio::test]
async fn the_new_field_types_get_their_columns() {
    let lab = lab().await;
    let t = lab.table("Contacts").await;
    let mut c = Vec::new();
    for input in [
        choice("Status", FieldType::Choice, &["Open", "Done"]),
        choice("Tags", FieldType::MultiChoice, &["Red", "Blue"]),
        FieldInput {
            default: Some(json!("info@example.org")),
            ..FieldInput::new("Mail", FieldType::Email)
        },
        FieldInput::new("Phone", FieldType::Phone),
        FieldInput::new("Site", FieldType::Url),
        FieldInput::new("Owner", FieldType::User),
    ] {
        c.push(lab.field("contacts", input).await);
    }
    assert_eq!(
        lab.columns(&t).await,
        format!(
            "{}:integer {}:integer[] {}:text='info@example.org'::text {}:text {}:text {}:uuid",
            c[0], c[1], c[2], c[3], c[4], c[5]
        )
    );
    assert_eq!(lab.options("contacts", "status").await, "Open,Done");
    assert_eq!(lab.options("contacts", "tags").await, "Red,Blue");
    // What the database itself holds them to (Q89 a): an option, a user, the
    // form of an address. A multiple choice is an array and has no such constraint.
    assert_eq!(
        lab.field_objects().await,
        "constraint:f_2_ref constraint:f_4_ck constraint:f_5_ck constraint:f_6_ck constraint:f_7_ref"
    );
    // The request role writes all of them.
    let open = lab.option_id("Open").await;
    let red = lab.option_id("Red").await;
    lab.as_user(
        &lab.w.olga,
        &format!(
            "INSERT INTO {}.{t} (created_by, {}, {}, {}) VALUES ((SELECT meta.ctx_user()), {open}, '{{{red}}}', (SELECT meta.ctx_user()))",
            lab.schema, c[0], c[1], c[5]
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!(
                "SELECT status || '|' || tags::text || '|' || mail || '|' || (owner IS NOT NULL) FROM {}_v.contacts",
                lab.schema
            )
        )
        .await,
        format!("{open}|{{{red}}}|info@example.org|true")
    );
    // An index on a multiple choice is an inverted one.
    lab.apply(update(
        "contacts",
        "tags",
        FieldInput {
            indexed: true,
            ..FieldInput::new("Tags", FieldType::MultiChoice)
        },
    ))
    .await;
    lab.followups().await;
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!(
                "SELECT (indexdef LIKE '%USING gin%')::text FROM pg_indexes WHERE schemaname = '{}' AND indexname = '{}_ix'",
                lab.schema, c[1]
            )
        )
        .await,
        "true"
    );
    // The options were left as they were: the change did not name them.
    assert_eq!(lab.options("contacts", "tags").await, "Red,Blue");

    // What the pages would refuse, the database refuses too — whoever writes it.
    for (column, bad) in [
        (&c[0], "999999".to_string()),
        (&c[2], "'nobody'".to_string()),
        (&c[2], "'a b@example.org'".to_string()),
        (&c[3], "'call me'".to_string()),
        (&c[3], "'030+123'".to_string()),
        (&c[4], "'ftp://example.org'".to_string()),
        (&c[4], "'https://exa mple.org'".to_string()),
        (&c[5], "'00000000-0000-4000-8000-000000000000'".to_string()),
    ] {
        let refused = lab
            .as_user(
                &lab.w.olga,
                &format!(
                    "INSERT INTO {}.{t} (created_by, {column}) VALUES ((SELECT meta.ctx_user()), {bad})",
                    lab.schema
                ),
            )
            .await;
        assert!(refused.is_err(), "{column} = {bad}");
    }
    for good in ["'+49 (0)30 1234-56'", "NULL"] {
        lab.as_user(
            &lab.w.olga,
            &format!(
                "INSERT INTO {}.{t} (created_by, {}) VALUES ((SELECT meta.ctx_user()), {good})",
                lab.schema, c[3]
            ),
        )
        .await
        .unwrap();
    }
    // The rows there were have been looked at.
    assert_eq!(
        lab.w
            .t
            .count(&format!(
                "SELECT count(*) FROM pg_constraint c JOIN pg_namespace n ON n.oid = c.connamespace \
                 WHERE n.nspname = '{}' AND c.conname ~ '_(ck|ref)$' AND NOT c.convalidated",
                lab.schema
            ))
            .await,
        0
    );
    // Tables made before the database held them to anything get the same
    // constraints from migration 9 — and a value that does not fit leaves
    // its constraint unvalidated instead of stopping the migration.
    let defined = format!(
        "SELECT string_agg(c.conname || ' ' || pg_get_constraintdef(c.oid), '; ' ORDER BY c.conname) \
         FROM pg_constraint c JOIN pg_namespace n ON n.oid = c.connamespace \
         WHERE n.nspname = '{}' AND c.conname ~ '_(ck|ref)$'",
        lab.schema
    );
    let by_engine = scalar_text(&lab.w.t, &defined).await;
    for name in ["f_2_ref", "f_4_ck", "f_5_ck", "f_6_ck", "f_7_ref"] {
        lab.w
            .t
            .owner_sql(&format!(
                "ALTER TABLE {}.{t} DROP CONSTRAINT {name}",
                lab.schema
            ))
            .await;
    }
    lab.w
        .t
        .owner_sql(&format!(
            "INSERT INTO {}.{t} (created_by, {}) SELECT id, 'no address' FROM meta.usr LIMIT 1",
            lab.schema, c[2]
        ))
        .await;
    lab.w
        .t
        .owner_sql(include_str!(
            "../../../migrations/0009_column_constraints.sql"
        ))
        .await;
    assert_eq!(
        scalar_text(&lab.w.t, &defined).await,
        by_engine.replacen("; f_5_ck", " NOT VALID; f_5_ck", 1)
    );

    // A field in the trash is held to nothing; back in use, it is again.
    lab.apply(Change::TrashField {
        table: "contacts".into(),
        field: "status".into(),
    })
    .await;
    assert_eq!(
        lab.field_objects().await,
        "constraint:f_4_ck constraint:f_5_ck constraint:f_6_ck constraint:f_7_ref index:f_3_ix"
    );
    lab.apply(Change::RestoreField {
        table: "contacts".into(),
        field: "status".into(),
    })
    .await;
    assert!(lab.field_objects().await.starts_with("constraint:f_2_ref "));
}

#[tokio::test]
async fn options_are_added_renamed_ordered_archived_and_deleted() {
    let lab = lab().await;
    let t = lab.table("Tasks").await;
    let status = lab
        .field(
            "tasks",
            choice("Status", FieldType::Choice, &["Open", "Done"]),
        )
        .await;
    let tags = lab
        .field(
            "tasks",
            choice("Tags", FieldType::MultiChoice, &["A", "B", "C"]),
        )
        .await;
    let open = lab.option_id("Open").await;
    let done = lab.option_id("Done").await;
    let (a, b) = (lab.option_id("A").await, lab.option_id("B").await);
    lab.as_user(
        &lab.w.olga,
        &format!(
            "INSERT INTO {}.{t} (created_by, {status}, {tags}) VALUES ((SELECT meta.ctx_user()), {open}, '{{{a},{b}}}')",
            lab.schema
        ),
    )
    .await
    .unwrap();

    // A new option in front, a colour and another name for an old one, a translation.
    let options = vec![
        OptionInput {
            color: Some("green".into()),
            ..OptionInput::new("New")
        },
        OptionInput {
            id: Some(open),
            translations: vec![("de".into(), "In Arbeit".into())],
            ..OptionInput::new("In progress")
        },
        OptionInput {
            id: Some(done),
            archived: true,
            ..OptionInput::new("Done")
        },
    ];
    lab.apply(update(
        "tasks",
        "status",
        FieldInput {
            options: Some(options),
            ..FieldInput::new("Status", FieldType::Choice)
        },
    ))
    .await;
    assert_eq!(
        lab.options("tasks", "status").await,
        "New[green],In progress,~Done"
    );
    assert_eq!(lab.option_id("In progress").await, open);
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!(
                "SELECT locale || ':' || label FROM meta.translation WHERE object_kind = 'choice_option' AND object_id = {open}"
            )
        )
        .await,
        "de:In Arbeit"
    );

    // An option a record holds is not deleted, neither of a choice nor of a multiple choice.
    let mut new = lab.kept(&["New"]).await;
    new[0].color = Some("green".into());
    let refused = lab
        .try_apply(update(
            "tasks",
            "status",
            FieldInput {
                options: Some(new.clone()),
                ..FieldInput::new("Status", FieldType::Choice)
            },
        ))
        .await;
    assert_eq!(fields(refused), one("options", "field.option_in_use"));
    let refused = lab
        .try_apply(update(
            "tasks",
            "tags",
            FieldInput {
                options: Some(lab.kept(&["A", "C"]).await),
                ..FieldInput::new("Tags", FieldType::MultiChoice)
            },
        ))
        .await;
    assert_eq!(fields(refused), one("options", "field.option_in_use"));
    assert_eq!(lab.options("tasks", "tags").await, "A,B,C");
    // One that no record holds goes, with its translation.
    lab.apply(update(
        "tasks",
        "tags",
        FieldInput {
            options: Some(lab.kept(&["B", "A"]).await),
            ..FieldInput::new("Tags", FieldType::MultiChoice)
        },
    ))
    .await;
    assert_eq!(lab.options("tasks", "tags").await, "B,A");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE {}.{t} SET {status} = NULL",
        lab.schema
    )))
    .execute(lab.w.t.db.owner())
    .await
    .unwrap();
    lab.apply(update(
        "tasks",
        "status",
        FieldInput {
            options: Some(new),
            ..FieldInput::new("Status", FieldType::Choice)
        },
    ))
    .await;
    assert_eq!(lab.options("tasks", "status").await, "New[green]");
    assert_eq!(
        lab.w
            .t
            .count(&format!(
                "SELECT count(*) FROM meta.translation WHERE object_kind = 'choice_option' AND workspace_id = {}",
                lab.ws
            ))
            .await,
        0
    );

    // Purging the field takes its options along.
    lab.apply(Change::TrashField {
        table: "tasks".into(),
        field: "tags".into(),
    })
    .await;
    lab.apply(Change::PurgeField {
        table: "tasks".into(),
        field: "tags".into(),
    })
    .await;
    assert_eq!(
        lab.w
            .t
            .count(&format!(
                "SELECT count(*) FROM meta.choice_option WHERE label IN ('A', 'B') AND workspace_id = {}",
                lab.ws
            ))
            .await,
        0
    );
}

#[tokio::test]
async fn bad_options_and_defaults_of_a_choice_are_named() {
    let lab = lab().await;
    lab.table("Tasks").await;
    let add = |options: Vec<OptionInput>| Change::AddField {
        table: "tasks".into(),
        field: FieldInput {
            options: Some(options),
            ..FieldInput::new("Status", FieldType::Choice)
        },
    };
    let before = lab.state().await;
    for (options, code) in [
        (
            vec![OptionInput::new("A"), OptionInput::new("a ")],
            "field.option_label_twice",
        ),
        (vec![OptionInput::new("  ")], "field.option_label_not_valid"),
        (
            vec![OptionInput::new("A; B")],
            "field.option_label_not_valid",
        ),
        (vec![OptionInput::new("#1")], "field.option_label_not_valid"),
        (
            vec![OptionInput::new(&"x".repeat(101))],
            "field.option_label_not_valid",
        ),
        (
            vec![OptionInput {
                color: Some("mauve".into()),
                ..OptionInput::new("A")
            }],
            "structure.color_not_valid",
        ),
        (
            vec![OptionInput {
                translations: vec![("fr".into(), "A".into())],
                ..OptionInput::new("A")
            }],
            "structure.locale_not_valid",
        ),
        (
            vec![OptionInput {
                id: Some(999_999),
                ..OptionInput::new("A")
            }],
            "field.option_not_found",
        ),
    ] {
        assert_eq!(
            fields(lab.try_apply(add(options)).await),
            one("options", code),
            "{code}"
        );
    }
    for (input, field, code) in [
        (
            FieldInput {
                unique: true,
                ..FieldInput::new("Tags", FieldType::MultiChoice)
            },
            "unique",
            "field.no_unique_on_multi_choice",
        ),
        (
            FieldInput {
                searchable: true,
                ..FieldInput::new("Owner", FieldType::User)
            },
            "searchable",
            "field.search_needs_text",
        ),
        (
            FieldInput {
                default: Some(json!("nobody")),
                ..FieldInput::new("Mail", FieldType::Email)
            },
            "default",
            "field.default_not_valid",
        ),
        (
            FieldInput {
                default: Some(json!("00000000-0000-4000-8000-000000000001")),
                ..FieldInput::new("Owner", FieldType::User)
            },
            "default",
            "field.default_not_valid",
        ),
        // A new field has no options yet that a default could name.
        (
            FieldInput {
                default: Some(json!(1)),
                ..choice("Status", FieldType::Choice, &["A"])
            },
            "default",
            "field.default_not_valid",
        ),
    ] {
        let refused = lab
            .try_apply(Change::AddField {
                table: "tasks".into(),
                field: input,
            })
            .await;
        assert_eq!(fields(refused), one(field, code), "{code}");
    }
    assert_eq!(lab.state().await, before);

    // The default of a choice is one of its options that is on offer.
    let status = lab
        .field(
            "tasks",
            choice("Status", FieldType::Choice, &["Open", "Done"]),
        )
        .await;
    let tags = lab
        .field("tasks", choice("Tags", FieldType::MultiChoice, &["A", "B"]))
        .await;
    let (open, done) = (lab.option_id("Open").await, lab.option_id("Done").await);
    let (a, b) = (lab.option_id("A").await, lab.option_id("B").await);
    lab.apply(update(
        "tasks",
        "status",
        FieldInput {
            default: Some(json!(open)),
            ..FieldInput::new("Status", FieldType::Choice)
        },
    ))
    .await;
    lab.apply(update(
        "tasks",
        "tags",
        FieldInput {
            default: Some(json!([a, b])),
            ..FieldInput::new("Tags", FieldType::MultiChoice)
        },
    ))
    .await;
    let t = lab.physical("tasks").await;
    assert_eq!(
        lab.columns(&t).await,
        format!("{status}:integer={open} {tags}:integer[]='{{{a},{b}}}'::integer[]")
    );
    // Not an option of another field, and not one that is archived with the same change.
    let refused = lab
        .try_apply(update(
            "tasks",
            "status",
            FieldInput {
                default: Some(json!(a)),
                ..FieldInput::new("Status", FieldType::Choice)
            },
        ))
        .await;
    assert_eq!(fields(refused), one("default", "field.default_not_valid"));
    let mut options = lab.kept(&["Open", "Done"]).await;
    options[0].archived = true;
    let refused = lab
        .try_apply(update(
            "tasks",
            "status",
            FieldInput {
                default: Some(json!(open)),
                options: Some(options),
                ..FieldInput::new("Status", FieldType::Choice)
            },
        ))
        .await;
    assert_eq!(fields(refused), one("default", "field.default_not_valid"));
    let _ = done;
}

#[tokio::test]
async fn a_type_with_a_form_or_with_options_is_taken_only_while_the_table_is_empty() {
    let lab = lab().await;
    let t = lab.table("Contacts").await;
    let note = lab.field("contacts", text("Note")).await;
    lab.field("contacts", choice("Status", FieldType::Choice, &["Open"]))
        .await;
    // Empty: text becomes an address, a choice becomes text and loses its options.
    lab.apply(update(
        "contacts",
        "note",
        FieldInput::new("Note", FieldType::Email),
    ))
    .await;
    lab.apply(update(
        "contacts",
        "status",
        FieldInput::new("Status", FieldType::Text),
    ))
    .await;
    assert_eq!(lab.options("contacts", "status").await, "");
    assert_eq!(
        lab.w
            .t
            .count(&format!(
                "SELECT count(*) FROM meta.choice_option WHERE workspace_id = {}",
                lab.ws
            ))
            .await,
        0
    );
    lab.as_user(
        &lab.w.olga,
        &format!(
            "INSERT INTO {}.{t} (created_by, {note}) VALUES ((SELECT meta.ctx_user()), 'ada@example.org')",
            lab.schema
        ),
    )
    .await
    .unwrap();
    // With records: an address becomes plain text, plain text no address.
    lab.apply(update(
        "contacts",
        "note",
        FieldInput::new("Note", FieldType::Text),
    ))
    .await;
    for ty in [FieldType::Email, FieldType::Url, FieldType::User] {
        let refused = lab
            .try_apply(update("contacts", "note", FieldInput::new("Note", ty)))
            .await;
        assert_eq!(
            fields(refused),
            one("type", "field.type_change_needs_empty"),
            "{ty:?}"
        );
    }
}

// ---------------------------------------------------------------- type changes with records

impl Lab {
    /// The fields of a table as the catalog has them: `name:type:state:column`, by id.
    async fn catalog_fields(&self, table: &str) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT string_agg(f.internal_name || ':' || f.type || ':' || f.state || ':' || f.physical_column, ' ' ORDER BY f.id) \
                 FROM meta.field f JOIN meta.tbl t ON t.id = f.tbl_id \
                 WHERE t.workspace_id = {} AND t.internal_name = '{table}'",
                self.ws
            ),
        )
        .await
    }

    /// Triggers of a physical table; the history trigger with the columns it leaves out.
    async fn triggers(&self, physical: &str) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT string_agg(tgname || CASE WHEN tgname = 'nx_history' \
                   THEN coalesce('-' || substring(pg_get_triggerdef(oid) from ', ''([^'']*)''\\)$'), '') ELSE '' END, \
                   ' ' ORDER BY tgname) \
                 FROM pg_trigger WHERE tgrelid = to_regclass('{}.{physical}') AND NOT tgisinternal",
                self.schema
            ),
        )
        .await
    }

    async fn insert(&self, physical: &str, column: &str, value: &str) {
        self.as_user(
            &self.w.olga,
            &format!(
                "INSERT INTO {}.{physical} (created_by, {column}) VALUES ((SELECT meta.ctx_user()), {value})",
                self.schema
            ),
        )
        .await
        .unwrap();
    }

    /// A row without values, written by an editor.
    async fn row(&self, physical: &str) {
        self.as_user(
            &self.w.olga,
            &format!(
                "INSERT INTO {}.{physical} (created_by) VALUES ((SELECT meta.ctx_user()))",
                self.schema
            ),
        )
        .await
        .unwrap();
    }

    /// `id=value` of a column for every row, by id; `-` for no value.
    async fn values(&self, physical: &str, column: &str) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT string_agg(id || '=' || coalesce({column}::text, '-'), ' ' ORDER BY id) FROM {}.{physical}",
                self.schema
            ),
        )
        .await
    }

    async fn history_rows(&self) -> i64 {
        self.w
            .t
            .count(&format!("SELECT count(*) FROM {}.history", self.schema))
            .await
    }
}

#[tokio::test]
async fn a_type_changes_beside_the_field_and_takes_its_place_when_all_rows_are_done() {
    let lab = lab().await;
    let t = lab.table("Items").await;
    let old = lab
        .field(
            "items",
            FieldInput {
                indexed: true,
                searchable: true,
                ..text("Stock")
            },
        )
        .await;
    lab.followups().await;
    for value in ["'12.50'", "' 7 '", "'many'", "NULL", "'-3'"] {
        lab.insert(&t, &old, value).await;
    }
    let history = lab.history_rows().await;
    let to_number = || {
        update(
            "items",
            "stock",
            FieldInput {
                default: Some(json!("0")),
                indexed: true,
                ..FieldInput::new("Stock", FieldType::Number)
            },
        )
    };

    // One value has no form as a number: the plan says so, and the change wants to be confirmed.
    let plan = engine::plan(&lab.w.t.db, &lab.w.alice, lab.ws, &to_number())
        .await
        .unwrap();
    assert_eq!((plan.class, plan.unconvertible), (Class::Destructive, 1));
    let unconfirmed = engine::apply(&lab.w.t.db, &lab.w.alice, lab.ws, &to_number(), false).await;
    refused(
        unconfirmed,
        ErrorKind::Conflict,
        "structure.confirmation_needed",
    );
    assert_eq!(
        lab.catalog_fields("items").await,
        format!("stock:text:active:{old}")
    );

    // Expand: the field is as it was; beside it a pending column that a trigger keeps in step.
    let applied = lab.apply(to_number()).await;
    let new = scalar_text(
        &lab.w.t,
        "SELECT physical_column FROM meta.field WHERE state = 'pending' AND workspace_id = 4",
    )
    .await;
    assert_eq!(
        lab.catalog_fields("items").await,
        format!("stock:text:active:{old} stock:number:pending:{new}")
    );
    assert_eq!(lab.columns(&t).await, format!("{old}:text {new}:numeric"));
    assert_eq!(
        lab.triggers(&t).await,
        format!("nx_history-{new} nx_search nx_sync_{new}")
    );
    let kinds: Vec<String> = applied
        .plan
        .statements
        .iter()
        .filter(|s| s.later)
        .map(|s| {
            s.sql
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    assert_eq!(
        kinds,
        [
            format!("UPDATE {}.{t}", lab.schema),
            format!("CONTRACT {}.{t}", lab.schema),
            "CREATE INDEX".to_string(),
            format!("UPDATE {}.{t}", lab.schema),
        ]
    );
    // The view still shows the text; nothing was converted yet.
    assert_eq!(
        lab.view("items").await,
        "id,created_at,created_by,updated_at,updated_by,rev,stock"
    );
    assert_eq!(lab.values(&t, &new).await, "1=- 2=- 3=- 4=- 5=-");

    // While it runs: writes go to the old column and are carried over; the
    // history has the old column only; the field can neither change again nor go.
    lab.insert(&t, &old, "'40'").await;
    lab.as_user(
        &lab.w.olga,
        &format!(
            "UPDATE {}.{t} SET {old} = '8', rev = rev + 1 WHERE id = 2",
            lab.schema
        ),
    )
    .await
    .unwrap();
    assert_eq!(lab.values(&t, &new).await, "1=- 2=8 3=- 4=- 5=- 6=40");
    assert_eq!(lab.history_rows().await, history + 2);
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!("SELECT string_agg(diff::text, ' ' ORDER BY seq) FROM (SELECT * FROM {}.history ORDER BY seq DESC LIMIT 2) h", lab.schema)
        )
        .await,
        format!("{{\"{old}\": \"40\"}} {{\"{old}\": [\" 7 \", \"8\"]}}")
    );
    // The request role cannot write the new column itself.
    let direct = lab
        .as_user(
            &lab.w.olga,
            &format!("UPDATE {}.{t} SET {new} = 1 WHERE id = 1", lab.schema),
        )
        .await;
    assert!(direct.unwrap_err().contains("permission denied"));
    for change in [
        update("items", "stock", text("Stock")),
        Change::TrashField {
            table: "items".into(),
            field: "stock".into(),
        },
        Change::TrashTable {
            table: "items".into(),
        },
    ] {
        refused(
            lab.try_apply(change).await,
            ErrorKind::Conflict,
            "field.type_change_running",
        );
    }

    // Backfill and contract: the field is a number now; no revision changed, no history written.
    let revs = lab.values(&t, "rev").await;
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 4,
            failed: 0
        }
    );
    let kept = scalar_text(
        &lab.w.t,
        "SELECT internal_name FROM meta.field WHERE state = 'trash' AND workspace_id = 4",
    )
    .await;
    assert_eq!(kept, "stock_old");
    assert_eq!(
        lab.catalog_fields("items").await,
        format!("stock:number:active:{new} stock_old:text:trash:_trash_{old}")
    );
    assert_eq!(
        lab.columns(&t).await,
        format!("_trash_{old}:text {new}:numeric=0")
    );
    assert_eq!(lab.values(&t, &new).await, "1=12.50 2=8 3=- 4=- 5=-3 6=40");
    assert_eq!(
        lab.values(&t, &format!("_trash_{old}")).await,
        "1=12.50 2=8 3=many 4=- 5=-3 6=40"
    );
    assert_eq!(lab.values(&t, "rev").await, revs);
    assert_eq!(lab.history_rows().await, history + 2);
    assert_eq!(lab.triggers(&t).await, "nx_history nx_search");
    assert_eq!(
        lab.w
            .t
            .count(&format!(
                "SELECT count(*) FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE n.nspname = '{}' AND p.proname LIKE '%_sync_%'",
                lab.schema
            ))
            .await,
        0
    );
    // The index is on the new column, the old one's is gone.
    assert_eq!(lab.field_objects().await, format!("index:{new}_ix"));
    assert_eq!(
        scalar_text(
            &lab.w.t,
            "SELECT default_value::text || indexed::text || searchable::text FROM meta.field WHERE state = 'active' AND workspace_id = 4"
        )
        .await,
        "\"0\"truefalse"
    );
    // The request role writes numbers, reads them through the view, and gets the default.
    lab.insert(&t, &new, "2.5").await;
    lab.as_user(
        &lab.w.olga,
        &format!(
            "INSERT INTO {}.{t} (created_by) VALUES ((SELECT meta.ctx_user()))",
            lab.schema
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!(
                "SELECT string_agg(coalesce(stock::text, '-'), ' ' ORDER BY id) FROM {}_v.items",
                lab.schema
            )
        )
        .await,
        "12.50 8 - - -3 40 2.5 0"
    );
    assert_eq!(lab.history_rows().await, history + 4);
    // It is not searched any more: the search column of the old rows was emptied.
    assert_eq!(lab.hits(&t, "many").await, 0);

    // The contract again changes nothing (a worker can die after the work).
    let state = lab.state().await;
    lab.w
        .t
        .owner_sql("UPDATE meta.structure_followup SET state = 'pending' WHERE kind = 'contract'")
        .await;
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 1,
            failed: 0
        }
    );
    assert_eq!(
        lab.state().await.replace("/5", "/4"),
        state.replace("/5", "/4")
    );

    // The old column comes back as a field of its own, or goes for good.
    lab.apply(Change::RestoreField {
        table: "items".into(),
        field: "stock_old".into(),
    })
    .await;
    assert_eq!(
        lab.view("items").await,
        "id,created_at,created_by,updated_at,updated_by,rev,stock,stock_old"
    );
    // The field can change its type again.
    lab.apply(update("items", "stock", text("Stock"))).await;
    lab.followups().await;
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!(
                "SELECT string_agg(coalesce(stock, '-'), ' ' ORDER BY id) FROM {}_v.items",
                lab.schema
            )
        )
        .await,
        "12.50 8 - - -3 40 2.5 0"
    );
}

#[tokio::test]
async fn text_becomes_a_choice_with_an_option_for_each_value_and_back() {
    let lab = lab().await;
    let t = lab.table("Tasks").await;
    let old = lab.field("tasks", text("Status")).await;
    for value in ["'Open'", "'done'", "' open '", "'Done'", "NULL", "'a; b'"] {
        lab.insert(&t, &old, value).await;
    }
    // One value cannot be a label.
    let to_choice = update(
        "tasks",
        "status",
        FieldInput::new("State", FieldType::Choice),
    );
    let plan = engine::plan(&lab.w.t.db, &lab.w.alice, lab.ws, &to_choice)
        .await
        .unwrap();
    assert_eq!(plan.unconvertible, 1);
    lab.apply(to_choice).await;
    // The name changed at once; the options belong to the column that is coming.
    assert_eq!(
        scalar_text(
            &lab.w.t,
            "SELECT name FROM meta.field WHERE state = 'active' AND workspace_id = 4"
        )
        .await,
        "State"
    );
    assert_eq!(lab.options("tasks", "status").await, "Done,Open");
    // A value typed meanwhile is matched like the others.
    lab.insert(&t, &old, "'OPEN'").await;
    lab.followups().await;
    let (open, done) = (lab.option_id("Open").await, lab.option_id("Done").await);
    let new = lab.column("tasks", "status").await;
    assert_eq!(
        lab.values(&t, &new).await,
        format!("1={open} 2={done} 3={open} 4={done} 5=- 6=- 7={open}")
    );
    assert_eq!(
        scalar_text(
            &lab.w.t,
            "SELECT string_agg(f.internal_name || ':' || f.type || ':' || (SELECT count(*) FROM meta.choice_option o WHERE o.field_id = f.id), ' ' ORDER BY f.id) \
             FROM meta.field f WHERE f.workspace_id = 4"
        )
        .await,
        "status:choice:2 status_old:text:0"
    );

    // Several: the one option each record has.
    lab.apply(update(
        "tasks",
        "status",
        FieldInput::new("State", FieldType::MultiChoice),
    ))
    .await;
    lab.followups().await;
    let multi = lab.column("tasks", "status").await;
    assert_eq!(
        lab.values(&t, &multi).await,
        format!("1={{{open}}} 2={{{done}}} 3={{{open}}} 4={{{done}}} 5=- 6=- 7={{{open}}}")
    );
    assert_eq!(lab.options("tasks", "status").await, "Done,Open");
    lab.as_user(
        &lab.w.olga,
        &format!(
            "UPDATE {}.{t} SET {multi} = '{{{open},{done}}}' WHERE id = 1",
            lab.schema
        ),
    )
    .await
    .unwrap();

    // And text again: the labels, in the order of the options; the options go with the old column.
    let to_text = update("tasks", "status", text("State"));
    let plan = engine::plan(&lab.w.t.db, &lab.w.alice, lab.ws, &to_text)
        .await
        .unwrap();
    assert_eq!((plan.class, plan.unconvertible), (Class::Rewrite, 0));
    lab.apply(to_text).await;
    lab.followups().await;
    let again = lab.column("tasks", "status").await;
    assert_eq!(
        lab.values(&t, &again).await,
        "1=Done; Open 2=Done 3=Open 4=Done 5=- 6=- 7=Open"
    );
    assert_eq!(lab.options("tasks", "status").await, "");
    assert_eq!(lab.options("tasks", "status_old_3").await, "Done,Open");
}

#[tokio::test]
async fn a_type_change_that_cannot_be_done_with_records_says_so() {
    let lab = lab().await;
    let t = lab.table("Items").await;
    let since = lab
        .field("items", FieldInput::new("Since", FieldType::Date))
        .await;
    let code = lab
        .field(
            "items",
            FieldInput {
                required: true,
                default: Some(json!("x")),
                ..text("Code")
            },
        )
        .await;
    lab.insert(&t, &since, "'2026-11-22'").await;
    let before = lab.state().await;
    // No way from a date to a number, nor from text to a user.
    for (field, ty) in [("since", FieldType::Number), ("code", FieldType::User)] {
        let refused = lab
            .try_apply(update("items", field, FieldInput::new("X", ty)))
            .await;
        assert_eq!(
            fields(refused),
            one("type", "field.type_change_needs_empty"),
            "{field}"
        );
    }
    // A required field cannot lose values.
    let refused = lab
        .try_apply(update(
            "items",
            "code",
            FieldInput {
                required: true,
                ..FieldInput::new("Code", FieldType::Number)
            },
        ))
        .await;
    assert_eq!(
        fields(refused),
        one("required", "field.type_change_empties_required")
    );
    assert_eq!(lab.state().await, before);

    // With values that all convert, a required and unique field stays one.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE {}.{t} SET {code} = '17'",
        lab.schema
    )))
    .execute(lab.w.t.db.owner())
    .await
    .unwrap();
    lab.apply(update(
        "items",
        "code",
        FieldInput {
            required: true,
            unique: true,
            ..FieldInput::new("Code", FieldType::Number)
        },
    ))
    .await;
    assert_eq!(lab.followups().await.failed, 0);
    let new = lab.column("items", "code").await;
    assert_eq!(
        lab.columns(&t).await,
        format!("{since}:date _trash_{code}:text {new}:numeric!")
    );
    assert_eq!(
        lab.field_objects().await,
        format!("constraint:{new}_uq index:{new}_uq")
    );
    // A date as text is written the one way everywhere.
    lab.apply(update("items", "since", text("Since"))).await;
    lab.followups().await;
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!("SELECT since FROM {}_v.items", lab.schema)
        )
        .await,
        "2026-11-22"
    );
    // And read back: what is a date becomes one, what is none is left out.
    lab.insert(
        &t,
        &format!("{new}, {}", lab.column("items", "since").await),
        "1, '31.12.2026'",
    )
    .await;
    lab.apply(update(
        "items",
        "since",
        FieldInput::new("Since", FieldType::Date),
    ))
    .await;
    lab.followups().await;
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!(
                "SELECT string_agg(coalesce(since::text, '-'), ' ' ORDER BY id) FROM {}_v.items",
                lab.schema
            )
        )
        .await,
        "2026-11-22 -"
    );
}

// ---------------------------------------------------------------- links

impl Lab {
    /// The relations of the workspace: `kind/on_delete: table.field(type) -> table.field(type)`, by id.
    async fn relations(&self) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT coalesce(string_agg(r.kind || '/' || r.on_delete || ': ' || \
                   (SELECT ta.internal_name || '.' || a.internal_name || '(' || a.type || ',' || a.state || ')' \
                    FROM meta.field a JOIN meta.tbl ta ON ta.id = a.tbl_id WHERE a.relation_id = r.id AND a.relation_side = 'a') \
                   || ' -> ' || \
                   (SELECT tb.internal_name || '.' || b.internal_name || '(' || b.type || ',' || b.state || ')' \
                    FROM meta.field b JOIN meta.tbl tb ON tb.id = b.tbl_id WHERE b.relation_id = r.id AND b.relation_side = 'b'), \
                   ' | ' ORDER BY r.id), '') FROM meta.relation r WHERE r.workspace_id = {}",
                self.ws
            ),
        )
        .await
    }

    /// Foreign keys of the schema: `name:validated:action`.
    async fn foreign_keys(&self) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT coalesce(string_agg(conname || ':' || convalidated::text || ':' || confdeltype::text, ' ' ORDER BY conname), '') \
                 FROM pg_constraint c JOIN pg_namespace n ON n.oid = c.connamespace \
                 WHERE n.nspname = '{}' AND c.contype = 'f' AND conname ~ '^f_'",
                self.schema
            ),
        )
        .await
    }
}

fn link(name: &str, ty: FieldType, target: &str) -> FieldInput {
    FieldInput {
        link: Some(LinkInput::to(target)),
        ..FieldInput::new(name, ty)
    }
}

#[tokio::test]
async fn a_link_to_one_record_is_a_checked_column_and_a_list_on_the_other_table() {
    let lab = lab().await;
    let items = lab.table("Items").await;
    let categories = lab.table("Categories").await;
    lab.field("items", text("Name")).await;
    lab.field("categories", text("Name")).await;
    for name in ["Screws", "Nuts"] {
        lab.row(&categories).await;
        let _ = name;
    }
    lab.row(&items).await;

    let done = lab
        .apply(Change::AddField {
            table: "items".into(),
            field: FieldInput {
                link: Some(LinkInput {
                    reverse_name: "Items in it".into(),
                    ..LinkInput::to("categories")
                }),
                ..FieldInput::new("Category", FieldType::LinkOne)
            },
        })
        .await;
    assert_eq!(done.field.as_deref(), Some("category"));
    let column = lab.column("items", "category").await;
    assert_eq!(
        lab.relations().await,
        "one/restrict: items.category(link_one,active) -> categories.items_in_it(link_many,active)"
    );
    assert!(
        lab.columns(&items)
            .await
            .ends_with(&format!("{column}:bigint"))
    );
    // The key is there at once, unchecked; checked and indexed afterwards.
    assert_eq!(lab.foreign_keys().await, format!("{column}_fk:false:r"));
    assert_eq!(
        lab.followups().await,
        Summary {
            ready: 2,
            failed: 0
        }
    );
    assert_eq!(lab.foreign_keys().await, format!("{column}_fk:true:r"));
    assert_eq!(
        lab.field_objects().await,
        format!("constraint:{column}_fk index:{column}_ix")
    );
    assert_eq!(
        scalar_text(
            &lab.w.t,
            "SELECT indexed::text || (physical_column IS NULL)::text FROM meta.field WHERE workspace_id = 4 AND internal_name = 'category'"
        )
        .await,
        "truefalse"
    );
    assert_eq!(
        lab.view("items").await,
        "id,created_at,created_by,updated_at,updated_by,rev,name,category"
    );
    // The list has no column and is not in the view.
    assert_eq!(
        lab.view("categories").await,
        "id,created_at,created_by,updated_at,updated_by,rev,name"
    );

    // The request role links to a record that is there, not to one that is not.
    let s = &lab.schema;
    lab.as_user(
        &lab.w.olga,
        &format!("UPDATE {s}.{items} SET {column} = 1 WHERE id = 1"),
    )
    .await
    .unwrap();
    let missing = lab
        .as_user(
            &lab.w.olga,
            &format!("UPDATE {s}.{items} SET {column} = 99 WHERE id = 1"),
        )
        .await;
    // The policy says it first: a record cannot point at one its author does not see.
    assert!(missing.unwrap_err().contains("row-level security"));
    // A record that is linked to stays.
    let held = lab
        .as_user(
            &lab.w.olga,
            &format!("DELETE FROM {s}.{categories} WHERE id = 1"),
        )
        .await;
    assert!(held.unwrap_err().contains("foreign key"));

    // What happens on deletion changes: the key is made again.
    let change = |on_delete, required| {
        update(
            "items",
            "category",
            FieldInput {
                required,
                link: Some(LinkInput {
                    on_delete,
                    ..LinkInput::to("categories")
                }),
                ..FieldInput::new("Category", FieldType::LinkOne)
            },
        )
    };
    lab.apply(change(OnDelete::SetNull, false)).await;
    assert_eq!(lab.foreign_keys().await, format!("{column}_fk:false:n"));
    lab.followups().await;
    assert_eq!(lab.foreign_keys().await, format!("{column}_fk:true:n"));
    // The index of the key stays whatever the form says.
    assert_eq!(
        lab.field_objects().await,
        format!("constraint:{column}_fk index:{column}_ix")
    );
    lab.as_user(
        &lab.w.olga,
        &format!("DELETE FROM {s}.{categories} WHERE id = 1"),
    )
    .await
    .unwrap();
    assert_eq!(lab.values(&items, &column).await, "1=-");
    // A required link cannot be emptied by a deletion.
    let not_both = lab.try_apply(change(OnDelete::SetNull, true)).await;
    assert_eq!(
        fields(not_both),
        one("on_delete", "field.link_required_cannot_empty")
    );
    lab.apply(change(OnDelete::Cascade, false)).await;
    lab.followups().await;
    lab.as_user(
        &lab.w.olga,
        &format!("UPDATE {s}.{items} SET {column} = 2 WHERE id = 1"),
    )
    .await
    .unwrap();
    lab.as_user(
        &lab.w.olga,
        &format!("DELETE FROM {s}.{categories} WHERE id = 2"),
    )
    .await
    .unwrap();
    assert_eq!(
        lab.w
            .t
            .count(&format!("SELECT count(*) FROM {s}.{items}"))
            .await,
        0
    );

    // The list is renamed; nothing else about it can change. A link stays a link.
    lab.apply(update(
        "categories",
        "items_in_it",
        FieldInput::new("Its items", FieldType::LinkMany),
    ))
    .await;
    assert_eq!(
        scalar_text(
            &lab.w.t,
            "SELECT name || '/' || internal_name FROM meta.field WHERE workspace_id = 4 AND type = 'link_many'"
        )
        .await,
        "Its items/items_in_it"
    );
    for (table, field, input, on, code) in [
        (
            "items",
            "category",
            text("Category"),
            "type",
            "field.link_type_fixed",
        ),
        (
            "items",
            "name",
            link("Name", FieldType::LinkOne, "categories"),
            "type",
            "field.link_type_fixed",
        ),
        (
            "categories",
            "items_in_it",
            FieldInput {
                required: true,
                ..FieldInput::new("Its items", FieldType::LinkMany)
            },
            "required",
            "field.link_many_has_no_rules",
        ),
        (
            "items",
            "category",
            FieldInput {
                searchable: true,
                ..link("Category", FieldType::LinkOne, "categories")
            },
            "searchable",
            "field.search_needs_text",
        ),
    ] {
        let answer = lab.try_apply(update(table, field, input)).await;
        assert_eq!(fields(answer), one(on, code), "{table}.{field}");
    }
    // A table with links does not go to the trash.
    for table in ["items", "categories"] {
        refused(
            lab.try_apply(Change::TrashTable {
                table: table.into(),
            })
            .await,
            ErrorKind::Conflict,
            "table.has_links",
        );
    }
}

#[tokio::test]
async fn a_link_asked_for_from_the_other_side_and_one_between_many_and_many() {
    let lab = lab().await;
    let orders = lab.table("Orders").await;
    let lines = lab.table("Lines").await;
    let tags = lab.table("Tags").await;
    for t in [&orders, &lines, &tags] {
        for _ in 0..2 {
            lab.row(t).await;
        }
    }
    // "Lines" of an order: the link itself is a field of the lines.
    let done = lab
        .apply(Change::AddField {
            table: "orders".into(),
            field: FieldInput {
                link: Some(LinkInput {
                    reverse_name: "Order".into(),
                    on_delete: OnDelete::Cascade,
                    ..LinkInput::to("lines")
                }),
                ..FieldInput::new("Lines", FieldType::LinkMany)
            },
        })
        .await;
    assert_eq!(done.field.as_deref(), Some("lines"));
    assert_eq!(
        lab.relations().await,
        "one/cascade: lines.order(link_one,active) -> orders.lines(link_many,active)"
    );
    let order = lab.column("lines", "order").await;
    assert!(
        lab.columns(&lines)
            .await
            .ends_with(&format!("{order}:bigint"))
    );

    // Tags of an order, orders of a tag: a table between them.
    lab.apply(Change::AddField {
        table: "orders".into(),
        field: FieldInput {
            link: Some(LinkInput {
                many_to_many: true,
                ..LinkInput::to("tags")
            }),
            ..FieldInput::new("Tags", FieldType::LinkMany)
        },
    })
    .await;
    let junction = scalar_text(
        &lab.w.t,
        "SELECT junction_name FROM meta.relation WHERE workspace_id = 4 AND kind = 'many_to_many'",
    )
    .await;
    assert!(lab.relations().await.ends_with(
        "many_to_many/restrict: orders.tags(link_many,active) -> tags.orders(link_many,active)"
    ));
    let s = &lab.schema;
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!(
                "SELECT relrowsecurity::text || relforcerowsecurity::text || \
                   (SELECT count(*) FROM pg_policies WHERE schemaname = '{s}' AND tablename = '{junction}') \
                 FROM pg_class WHERE oid = '{s}.{junction}'::regclass"
            )
        )
        .await,
        "truetrue3"
    );
    // An editor joins and parts; a viewer reads; a stranger sees nothing.
    let join =
        |a: i64, b: i64| format!("INSERT INTO {s}.{junction} (a_id, b_id) VALUES ({a}, {b})");
    lab.as_user(&lab.w.olga, &join(1, 1)).await.unwrap();
    lab.as_user(&lab.w.olga, &join(1, 2)).await.unwrap();
    assert!(lab.as_user(&lab.w.bob, &join(2, 1)).await.is_err());
    assert_eq!(lab.count_as(&lab.w.bob, &junction).await, Ok(2));
    assert_eq!(lab.count_as(&lab.w.carol, &junction).await, Ok(0));
    assert!(lab.as_user(&lab.w.carol, &join(2, 2)).await.is_err());
    // A record that does not exist cannot be joined; the same pair not twice.
    assert!(lab.as_user(&lab.w.olga, &join(1, 99)).await.is_err());
    assert!(lab.as_user(&lab.w.olga, &join(1, 1)).await.is_err());
    assert_eq!(
        lab.as_user(
            &lab.w.olga,
            &format!("DELETE FROM {s}.{junction} WHERE a_id = 1 AND b_id = 2")
        )
        .await,
        Ok(1)
    );
    // Deleting a record takes its joins along.
    lab.as_user(&lab.w.olga, &format!("DELETE FROM {s}.{tags} WHERE id = 1"))
        .await
        .unwrap();
    assert_eq!(
        lab.w
            .t
            .count(&format!("SELECT count(*) FROM {s}.{junction}"))
            .await,
        0
    );

    // In the trash both fields go, from either side; the rows stay and come back.
    lab.as_user(&lab.w.olga, &join(2, 2)).await.unwrap();
    lab.apply(Change::TrashField {
        table: "tags".into(),
        field: "orders".into(),
    })
    .await;
    assert!(
        lab.relations()
            .await
            .ends_with("orders.tags(link_many,trash) -> tags.orders(link_many,trash)")
    );
    assert!(lab.count_as(&lab.w.olga, &junction).await.is_err());
    lab.apply(Change::RestoreField {
        table: "orders".into(),
        field: "tags".into(),
    })
    .await;
    assert_eq!(lab.count_as(&lab.w.olga, &junction).await, Ok(1));
    // Purged: the table between them is gone, and both fields.
    lab.apply(Change::TrashField {
        table: "orders".into(),
        field: "tags".into(),
    })
    .await;
    lab.apply(Change::PurgeField {
        table: "tags".into(),
        field: "orders".into(),
    })
    .await;
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!("SELECT (to_regclass('{s}.{junction}') IS NULL)::text")
        )
        .await,
        "true"
    );
    assert_eq!(
        lab.relations().await,
        "one/cascade: lines.order(link_one,active) -> orders.lines(link_many,active)"
    );

    // The link to one record in the trash: the column keeps its values, the
    // key goes, so the order can be deleted; restored, the link to it is emptied.
    lab.followups().await;
    lab.as_user(&lab.w.olga, &format!("UPDATE {s}.{lines} SET {order} = id"))
        .await
        .unwrap();
    lab.apply(Change::TrashField {
        table: "orders".into(),
        field: "lines".into(),
    })
    .await;
    assert_eq!(lab.foreign_keys().await, "");
    assert!(
        lab.columns(&lines)
            .await
            .ends_with(&format!("_trash_{order}:bigint"))
    );
    lab.as_user(
        &lab.w.olga,
        &format!("DELETE FROM {s}.{orders} WHERE id = 1"),
    )
    .await
    .unwrap();
    lab.apply(Change::RestoreField {
        table: "lines".into(),
        field: "order".into(),
    })
    .await;
    assert_eq!(lab.followups().await.failed, 0);
    assert_eq!(lab.values(&lines, &order).await, "1=- 2=2");
    assert_eq!(lab.foreign_keys().await, format!("{order}_fk:true:c"));
    assert_eq!(
        lab.field_objects().await,
        format!("constraint:{order}_fk index:{order}_ix")
    );
    lab.apply(Change::TrashField {
        table: "lines".into(),
        field: "order".into(),
    })
    .await;
    lab.apply(Change::PurgeField {
        table: "orders".into(),
        field: "lines".into(),
    })
    .await;
    assert_eq!(lab.relations().await, "");
    assert_eq!(lab.columns(&lines).await, "");
    // Without links the table can go.
    lab.apply(Change::TrashTable {
        table: "lines".into(),
    })
    .await;
}

#[tokio::test]
async fn bad_input_for_a_link_is_named_and_a_table_names_its_display_field() {
    let lab = lab().await;
    let items = lab.table("Items").await;
    lab.table("Categories").await;
    lab.field("items", text("Name")).await;
    lab.field("items", FieldInput::new("Notes", FieldType::Multiline))
        .await;
    lab.row(&items).await;
    let before = lab.state().await;
    for (input, on, code) in [
        (
            FieldInput::new("Category", FieldType::LinkOne),
            "target",
            "field.link_needs_target",
        ),
        (
            link("Category", FieldType::LinkOne, "nowhere"),
            "target",
            "field.link_target_not_found",
        ),
        (
            FieldInput {
                default: Some(json!(1)),
                ..link("Category", FieldType::LinkOne, "categories")
            },
            "default",
            "field.default_not_valid",
        ),
        // The records there are would have no link.
        (
            FieldInput {
                required: true,
                ..link("Category", FieldType::LinkOne, "categories")
            },
            "required",
            "field.link_required_later",
        ),
        (
            FieldInput {
                unique: true,
                ..link("Categories", FieldType::LinkMany, "categories")
            },
            "required",
            "field.link_many_has_no_rules",
        ),
    ] {
        let refused = lab
            .try_apply(Change::AddField {
                table: "items".into(),
                field: input,
            })
            .await;
        assert_eq!(fields(refused), one(on, code), "{code}");
    }
    assert_eq!(lab.state().await, before);
    // A record may link to one of its own table.
    lab.apply(Change::AddField {
        table: "items".into(),
        field: FieldInput {
            link: Some(LinkInput {
                reverse_name: "Parts".into(),
                ..LinkInput::to("items")
            }),
            ..FieldInput::new("Part of", FieldType::LinkOne)
        },
    })
    .await;
    assert_eq!(
        lab.relations().await,
        "one/restrict: items.part_of(link_one,active) -> items.parts(link_many,active)"
    );

    // The field that stands for a record.
    let table = |display: Option<&str>| Change::UpdateTable {
        table: "items".into(),
        input: TableInput {
            name: "Items".into(),
            display_field: display.map(String::from),
            ..TableInput::default()
        },
    };
    let display = || async {
        scalar_text(
            &lab.w.t,
            "SELECT coalesce((SELECT f.internal_name::text FROM meta.field f WHERE f.id = t.display_field_id), '-') \
             FROM meta.tbl t WHERE t.workspace_id = 4 AND t.internal_name = 'items'",
        )
        .await
    };
    lab.apply(table(Some("name"))).await;
    assert_eq!(display().await, "name");
    // Left as it is when the change does not speak of it.
    lab.apply(table(None)).await;
    assert_eq!(display().await, "name");
    for bad in ["notes", "part_of", "parts", "nothing"] {
        let refused = lab.try_apply(table(Some(bad))).await;
        assert_eq!(
            fields(refused),
            one("display_field", "table.display_field_not_valid"),
            "{bad}"
        );
    }
    lab.apply(table(Some(""))).await;
    assert_eq!(display().await, "-");
}

// ---------------------------------------------------------------- rules and policies

fn rule(action: Action, roles: &[&str], condition: Option<serde_json::Value>) -> RuleInput {
    RuleInput {
        action,
        roles: roles.iter().map(|r| r.to_string()).collect(),
        condition,
        after_condition: None,
    }
}

fn f(name: &str) -> serde_json::Value {
    json!({ "op": "field", "name": name })
}

impl Lab {
    /// What a user sees of a column: its values in the order of the ids, or the error.
    async fn sees(&self, who: &Principal, physical: &str, column: &str) -> String {
        let mut tx = who.begin(&self.w.t.db).await.unwrap();
        let sql = format!(
            "SELECT coalesce(string_agg({column}::text, ',' ORDER BY id), '') FROM {}.{physical}",
            self.schema
        );
        sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql))
            .fetch_one(&mut *tx)
            .await
            .unwrap_or_else(|e| format!("error: {e}"))
    }

    async fn policies(&self, physical: &str) -> String {
        scalar_text(
            &self.w.t,
            &format!(
                "SELECT string_agg(policyname || ' ' || coalesce(qual, '-') || ' / ' || coalesce(with_check, '-'), E'\n' ORDER BY policyname) \
                 FROM pg_policies WHERE schemaname = '{}' AND tablename = '{physical}'",
                self.schema
            ),
        )
        .await
    }
}

#[tokio::test]
async fn rules_decide_who_reads_creates_edits_and_deletes_which_records() {
    let lab = lab().await;
    let t = lab.table("Tasks").await;
    let title = lab.field("tasks", text("Title")).await;
    let owner = lab
        .field("tasks", FieldInput::new("Owner", FieldType::User))
        .await;
    let state = lab
        .field(
            "tasks",
            choice("State", FieldType::Choice, &["Draft", "Sent"]),
        )
        .await;
    let amount = lab
        .field("tasks", FieldInput::new("Amount", FieldType::Number))
        .await;
    let (draft, sent) = (lab.option_id("Draft").await, lab.option_id("Sent").await);
    let s = &lab.schema;
    let (olga, bob) = (lab.w.olga.user_id, lab.w.bob.user_id);
    // Four tasks, written past the rules: two of Olga's, two of Bob's, one of each sent.
    lab.w
        .t
        .owner_sql(&format!(
            "INSERT INTO {s}.{t} (created_by, {title}, {owner}, {state}, {amount}) VALUES \
             ('{olga}', 'o-draft', '{olga}', {draft}, 10), ('{olga}', 'o-sent', '{olga}', {sent}, 20), \
             ('{bob}', 'b-draft', '{bob}', {draft}, 30), ('{bob}', 'b-sent', '{bob}', {sent}, 40)"
        ))
        .await;
    // The baseline: every member reads everything.
    assert_eq!(
        lab.sees(&lab.w.bob, &t, &title).await,
        "o-draft,o-sent,b-draft,b-sent"
    );

    let mine = json!({ "op": "eq", "left": f("owner"), "right": { "op": "current_user" } });
    let is_draft = json!({ "op": "eq", "left": f("state"),
                           "right": { "op": "lit", "type": "choice", "value": draft } });
    let small = json!({ "op": "le", "left": f("amount"),
                        "right": { "op": "lit", "type": "number", "value": "100" } });
    let rules = vec![
        // Viewers read what is theirs, editors everything.
        rule(
            Action::Read,
            &["editor", "viewer"],
            Some(
                json!({ "op": "or", "args": [mine.clone(), { "op": "has_role", "roles": ["editor"] }] }),
            ),
        ),
        // Whoever creates a task owns it.
        rule(Action::Create, &["editor", "viewer"], Some(mine.clone())),
        // Drafts are edited; afterwards the amount is no more than 100.
        RuleInput {
            after_condition: Some(small),
            ..rule(Action::Edit, &["editor", "viewer"], Some(is_draft.clone()))
        },
        // Editors delete drafts.
        rule(Action::Delete, &["editor"], Some(is_draft)),
    ];
    let set = Change::SetRules {
        table: "tasks".into(),
        rules: rules.clone(),
    };
    // The plan shows the policies with their conditions.
    let plan = engine::plan(&lab.w.t.db, &lab.w.alice, lab.ws, &set)
        .await
        .unwrap();
    assert_eq!(plan.class, Class::Instant);
    let read = plan
        .statements
        .iter()
        .find(|st| st.sql.starts_with("CREATE POLICY nx_read"))
        .unwrap();
    assert_eq!(
        read.sql,
        format!(
            "CREATE POLICY nx_read ON {s}.{t} FOR SELECT TO no50kyear_app USING \
             ((((SELECT meta.ctx_roles({ws})) && ARRAY['admin']::text[]) OR \
             (((SELECT meta.ctx_roles({ws})) && ARRAY['editor', 'viewer']::text[]) AND \
             (({owner} = (SELECT meta.ctx_user()) OR \
             coalesce((SELECT meta.ctx_roles({ws})) && ARRAY['editor']::text[], false))))))",
            ws = lab.ws
        )
    );
    lab.apply(set).await;
    assert_eq!(
        scalar_text(
            &lab.w.t,
            "SELECT string_agg(action || ':' || array_to_string(roles::text[], '+') || ':' || (condition IS NOT NULL) || (after_condition IS NOT NULL), ' ' ORDER BY action) \
             FROM meta.permission_rule WHERE workspace_id = 4"
        )
        .await,
        "create:editor+viewer:truefalse delete:editor:truefalse edit:editor+viewer:truetrue read:editor+viewer:truefalse"
    );

    // Reading.
    assert_eq!(
        lab.sees(&lab.w.olga, &t, &title).await,
        "o-draft,o-sent,b-draft,b-sent"
    );
    assert_eq!(lab.sees(&lab.w.bob, &t, &title).await, "b-draft,b-sent");
    assert_eq!(
        lab.sees(&lab.w.alice, &t, &title).await,
        "o-draft,o-sent,b-draft,b-sent"
    );
    assert_eq!(lab.sees(&lab.w.carol, &t, &title).await, "");

    // Creating: for oneself only.
    let insert = |who: uuid::Uuid, title_text: &str| {
        format!(
            "INSERT INTO {s}.{t} (created_by, {title}, {owner}, {state}, {amount}) VALUES ((SELECT meta.ctx_user()), '{title_text}', '{who}', {draft}, 5)"
        )
    };
    assert_eq!(lab.as_user(&lab.w.bob, &insert(bob, "b-new")).await, Ok(1));
    assert!(
        lab.as_user(&lab.w.bob, &insert(olga, "b-for-o"))
            .await
            .is_err()
    );
    assert!(
        lab.as_user(&lab.w.carol, &insert(lab.w.carol.user_id, "c"))
            .await
            .is_err()
    );

    // Editing: drafts only, the amount stays small, and the record stays one's own.
    let change =
        |set: &str, which: &str| format!("UPDATE {s}.{t} SET {set} WHERE {title} = '{which}'");
    assert_eq!(
        lab.as_user(&lab.w.bob, &change(&format!("{amount} = 50"), "b-draft"))
            .await,
        Ok(1)
    );
    // A sent task is not found by the update: nothing happens.
    assert_eq!(
        lab.as_user(&lab.w.bob, &change(&format!("{amount} = 50"), "b-sent"))
            .await,
        Ok(0)
    );
    // Olga's draft is not Bob's to see, so not his to edit.
    assert_eq!(
        lab.as_user(&lab.w.bob, &change(&format!("{amount} = 1"), "o-draft"))
            .await,
        Ok(0)
    );
    // The condition for afterwards.
    let too_much = lab
        .as_user(&lab.w.bob, &change(&format!("{amount} = 500"), "b-draft"))
        .await;
    assert!(too_much.unwrap_err().contains("row-level security"));
    // Giving the task away would hide it from him.
    let hidden = lab
        .as_user(
            &lab.w.bob,
            &change(&format!("{owner} = '{olga}'"), "b-draft"),
        )
        .await;
    assert!(hidden.unwrap_err().contains("row-level security"));
    // "Editable while a draft, then sent": the change itself is allowed.
    assert_eq!(
        lab.as_user(&lab.w.bob, &change(&format!("{state} = {sent}"), "b-new"))
            .await,
        Ok(1)
    );
    assert_eq!(
        lab.as_user(&lab.w.bob, &change(&format!("{amount} = 2"), "b-new"))
            .await,
        Ok(0)
    );
    // An editor edits the drafts of others; an administrator anything.
    assert_eq!(
        lab.as_user(&lab.w.olga, &change(&format!("{amount} = 60"), "b-draft"))
            .await,
        Ok(1)
    );
    assert_eq!(
        lab.as_user(&lab.w.alice, &change(&format!("{amount} = 5000"), "b-sent"))
            .await,
        Ok(1)
    );

    // Deleting: editors, drafts.
    let delete = |which: &str| format!("DELETE FROM {s}.{t} WHERE {title} = '{which}'");
    assert_eq!(lab.as_user(&lab.w.bob, &delete("b-draft")).await, Ok(0));
    assert_eq!(lab.as_user(&lab.w.olga, &delete("b-sent")).await, Ok(0));
    assert_eq!(lab.as_user(&lab.w.olga, &delete("b-draft")).await, Ok(1));
    assert_eq!(lab.as_user(&lab.w.alice, &delete("b-sent")).await, Ok(1));
    assert_eq!(
        lab.sees(&lab.w.alice, &t, &title).await,
        "o-draft,o-sent,b-new"
    );

    // A field a rule names stays as it is until the rule lets go of it.
    for change in [
        Change::TrashField {
            table: "tasks".into(),
            field: "owner".into(),
        },
        update_field_type("tasks", "amount"),
        update(
            "tasks",
            "state",
            FieldInput {
                internal_name: "status".into(),
                ..FieldInput::new("State", FieldType::Choice)
            },
        ),
    ] {
        refused(
            lab.try_apply(change).await,
            ErrorKind::Conflict,
            "field.used_in_rule",
        );
    }
    // A field no rule names can go, and the policies still hold.
    lab.apply(Change::TrashField {
        table: "tasks".into(),
        field: "title".into(),
    })
    .await;
    assert_eq!(lab.sees(&lab.w.bob, &t, "id").await, "5");

    // A role of the organization: Bob gets it, and the rule names it instead of "viewer".
    lab.w
        .t
        .owner_sql(&format!(
            "INSERT INTO meta.role (organization_id, name) VALUES (1, 'Auditors'); \
             INSERT INTO meta.role_assignment (workspace_id, user_id, role_id) \
             SELECT {}, '{bob}', id FROM meta.role WHERE name = 'Auditors'",
            lab.ws
        ))
        .await;
    let auditors = format!(
        "r{}",
        scalar_text(
            &lab.w.t,
            "SELECT id::text FROM meta.role WHERE name = 'Auditors'"
        )
        .await
    );
    lab.apply(Change::SetRules {
        table: "tasks".into(),
        rules: vec![rule(Action::Read, &[&auditors], None)],
    })
    .await;
    assert_eq!(lab.sees(&lab.w.bob, &t, "id").await, "1,2,5");
    // Olga is editor, which the rule does not name any more; nothing but reading is left.
    assert_eq!(lab.sees(&lab.w.olga, &t, "id").await, "");
    assert_eq!(
        lab.as_user(&lab.w.bob, &format!("DELETE FROM {s}.{t}"))
            .await,
        Ok(0)
    );
    // Without a rule for an action only administrators may.
    lab.apply(Change::SetRules {
        table: "tasks".into(),
        rules: vec![],
    })
    .await;
    assert_eq!(lab.sees(&lab.w.bob, &t, "id").await, "");
    assert_eq!(lab.sees(&lab.w.alice, &t, "id").await, "1,2,5");
    // Now the field can go.
    lab.apply(Change::TrashField {
        table: "tasks".into(),
        field: "owner".into(),
    })
    .await;
}

/// A change of a field's type to text, for a field that is something else.
fn update_field_type(table: &str, field: &str) -> Change {
    update(table, field, text("Amount"))
}

#[tokio::test]
async fn rules_that_do_not_fit_or_lead_in_a_circle_are_refused() {
    let lab = lab().await;
    lab.table("Orders").await;
    lab.table("Lines").await;
    lab.field("orders", text("Customer")).await;
    lab.field("lines", FieldInput::new("Amount", FieldType::Number))
        .await;
    lab.apply(Change::AddField {
        table: "lines".into(),
        field: link("Order", FieldType::LinkOne, "orders"),
    })
    .await;
    lab.apply(Change::AddField {
        table: "orders".into(),
        field: FieldInput {
            link: Some(LinkInput {
                reverse_name: "Follow-ups".into(),
                ..LinkInput::to("orders")
            }),
            ..FieldInput::new("Follows", FieldType::LinkOne)
        },
    })
    .await;
    let before = lab.state().await;
    let policies_before = lab.policies(&lab.physical("orders").await).await;
    let set = |table: &str, rules: Vec<RuleInput>| Change::SetRules {
        table: table.into(),
        rules,
    };
    let always = json!({ "op": "const", "value": true });
    for (change, on, code) in [
        (
            set("orders", vec![rule(Action::Read, &["boss"], None)]),
            "read",
            "rule.role_not_valid",
        ),
        (
            set("orders", vec![rule(Action::Read, &["r999999"], None)]),
            "roles",
            "rule.role_not_valid",
        ),
        (
            set(
                "orders",
                vec![
                    rule(Action::Read, &["viewer"], None),
                    rule(Action::Read, &["editor"], None),
                ],
            ),
            "read",
            "rule.action_twice",
        ),
        (
            set(
                "orders",
                vec![RuleInput {
                    after_condition: Some(always.clone()),
                    ..rule(Action::Delete, &["editor"], None)
                }],
            ),
            "delete",
            "rule.after_only_for_edit",
        ),
        // A condition about a field that is not there, of the wrong type, no expression at all.
        (
            set(
                "orders",
                vec![rule(
                    Action::Edit,
                    &["editor"],
                    Some(json!({ "op": "is_empty", "arg": f("nothing") })),
                )],
            ),
            "edit",
            "rule.condition_not_valid",
        ),
        (
            set(
                "orders",
                vec![rule(
                    Action::Create,
                    &["editor"],
                    Some(json!({ "op": "eq", "left": f("customer"),
                                 "right": { "op": "lit", "type": "number", "value": "1" } })),
                )],
            ),
            "create",
            "rule.condition_not_valid",
        ),
        (
            set(
                "orders",
                vec![rule(
                    Action::Read,
                    &["editor"],
                    Some(json!("customer = 'x'")),
                )],
            ),
            "read",
            "rule.condition_not_valid",
        ),
        // An order that is visible if the order it follows is: the table reads itself.
        (
            set(
                "orders",
                vec![rule(
                    Action::Read,
                    &["viewer"],
                    Some(json!({ "op": "linked", "via": "follows", "where": always })),
                )],
            ),
            "read",
            "rule.leads_back",
        ),
        // An edit rule that looks at other rows of the same table.
        (
            set(
                "orders",
                vec![rule(
                    Action::Edit,
                    &["editor"],
                    Some(
                        json!({ "op": "any_linking", "table": "orders", "via": "follows", "where": always }),
                    ),
                )],
            ),
            "read",
            "rule.leads_back",
        ),
    ] {
        let label = format!("{change:?}");
        assert_eq!(
            fields(lab.try_apply(change).await),
            one(on, code),
            "{label}"
        );
    }
    assert_eq!(lab.state().await, before);
    assert_eq!(
        lab.policies(&lab.physical("orders").await).await,
        policies_before
    );

    // One direction is fine: a line is visible if its order is.
    lab.apply(set(
        "lines",
        vec![rule(
            Action::Read,
            &["viewer", "editor"],
            Some(json!({ "op": "linked", "via": "order", "where": always })),
        )],
    ))
    .await;
    // The other direction on top closes the circle, and is refused with its way.
    let circle = lab
        .try_apply(set(
            "orders",
            vec![rule(
                Action::Read,
                &["viewer"],
                Some(json!({ "op": "any_linking", "table": "lines", "via": "order", "where": always })),
            )],
        ))
        .await
        .expect_err("a circle");
    assert_eq!(circle.fields[0].code, "rule.leads_back");
    assert!(
        format!("{:?}", circle.fields[0]).contains("Orders → Lines → Orders"),
        "{:?}",
        circle.fields[0]
    );
    // As an edit rule it closes the same circle: editing an order would read
    // its lines, and reading a line reads its order.
    let also = lab
        .try_apply(set(
            "orders",
            vec![
                rule(Action::Read, &["viewer", "editor"], None),
                rule(
                    Action::Edit,
                    &["editor"],
                    Some(json!({ "op": "any_linking", "table": "lines", "via": "order",
                                 "where": { "op": "gt", "left": f("amount"),
                                            "right": { "op": "lit", "type": "number", "value": "0" } } })),
                ),
            ],
        ))
        .await;
    assert_eq!(fields(also), one("read", "rule.leads_back"));
    lab.apply(set(
        "orders",
        vec![
            rule(Action::Read, &["viewer", "editor"], None),
            rule(Action::Edit, &["editor"], None),
        ],
    ))
    .await;
    // And PostgreSQL agrees with all of it: the tables can be read and written.
    let (orders, lines) = (lab.physical("orders").await, lab.physical("lines").await);
    let s = &lab.schema;
    let customer = lab.column("orders", "customer").await;
    let (amount, order) = (
        lab.column("lines", "amount").await,
        lab.column("lines", "order").await,
    );
    lab.w
        .t
        .owner_sql(&format!(
            "INSERT INTO {s}.{orders} (created_by, {customer}) VALUES ('{0}', 'with a line'), ('{0}', 'without'); \
             INSERT INTO {s}.{lines} (created_by, {amount}, {order}) VALUES ('{0}', 5, 1)",
            lab.w.olga.user_id
        ))
        .await;
    assert_eq!(lab.sees(&lab.w.bob, &lines, &amount).await, "5");
    assert_eq!(
        lab.as_user(
            &lab.w.olga,
            &format!("UPDATE {s}.{orders} SET {customer} = 'changed'")
        )
        .await,
        Ok(2)
    );
    assert_eq!(
        lab.sees(&lab.w.bob, &orders, &customer).await,
        "changed,changed"
    );
    // A hostile literal in a condition is text in the policy, nothing more.
    lab.apply(set(
        "orders",
        vec![rule(
            Action::Read,
            &["viewer"],
            Some(json!({ "op": "ne", "left": f("customer"),
                         "right": { "op": "lit", "type": "text", "value": "x'); DROP TABLE meta.usr; --\\" } })),
        )],
    ))
    .await;
    assert_eq!(
        lab.sees(&lab.w.bob, &orders, &customer).await,
        "changed,changed"
    );
    assert!(lab.w.t.count("SELECT count(*) FROM meta.usr").await > 0);
}

#[tokio::test]
async fn a_field_is_made_with_its_role_limits_and_a_file_field_with_its_index() {
    use no50kyear_ddl::engine::FieldRoles;
    let lab = lab().await;
    lab.table("Categories").await;
    lab.table("Items").await;
    let limits = Some(FieldRoles {
        readable: Some(vec!["editor".into()]),
        writable: Some(Vec::new()),
    });
    // A scalar field, a link and a file: each is limited from the start.
    lab.field(
        "items",
        FieldInput {
            roles: limits.clone(),
            ..text("Cost")
        },
    )
    .await;
    lab.field(
        "items",
        FieldInput {
            roles: limits.clone(),
            link: Some(LinkInput::to("categories")),
            ..FieldInput::new("Category", FieldType::LinkOne)
        },
    )
    .await;
    let scan = lab
        .field(
            "items",
            FieldInput {
                roles: limits,
                ..FieldInput::new("Scan", FieldType::File)
            },
        )
        .await;
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!(
                "SELECT string_agg(internal_name || readable_roles::text || writable_roles::text, ' ' ORDER BY internal_name) \
                 FROM meta.field WHERE workspace_id = {} AND readable_roles IS NOT NULL",
                lab.ws
            )
        )
        .await,
        "category{editor}{} cost{editor}{} scan{editor}{}"
    );
    // The other side of the link has no limit: nobody asked for one.
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!(
                "SELECT count(*)::text FROM meta.field WHERE workspace_id = {} AND type = 'link_many' AND readable_roles IS NULL",
                lab.ws
            )
        )
        .await,
        "1"
    );
    // A role that does not exist is refused, and no field is made.
    let refused = engine::apply(
        &lab.w.t.db,
        &lab.w.alice,
        lab.ws,
        &Change::AddField {
            table: "items".into(),
            field: FieldInput {
                roles: Some(FieldRoles {
                    readable: Some(vec!["r999".into()]),
                    writable: None,
                }),
                ..text("Other")
            },
        },
        true,
    )
    .await
    .unwrap_err();
    assert_eq!(refused.fields[0].code, "rule.role_not_valid");
    // The file is a bigint with an index nobody asked for; it cannot be searched.
    followup::run_pending(&lab.w.t.db, lab.ws).await.unwrap();
    assert_eq!(
        scalar_text(
            &lab.w.t,
            &format!(
                "SELECT (SELECT data_type FROM information_schema.columns WHERE table_schema = '{0}' AND column_name = '{1}') \
                        || ' ' || (SELECT count(*) FROM pg_indexes WHERE schemaname = '{0}' AND indexname = '{1}_ix')",
                lab.schema, scan
            )
        )
        .await,
        "bigint 1"
    );
    let refused = engine::apply(
        &lab.w.t.db,
        &lab.w.alice,
        lab.ws,
        &Change::AddField {
            table: "items".into(),
            field: FieldInput {
                searchable: true,
                ..FieldInput::new("Found", FieldType::File)
            },
        },
        true,
    )
    .await
    .unwrap_err();
    assert_eq!(refused.fields[0].code, "field.search_needs_text");
}
