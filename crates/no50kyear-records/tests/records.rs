// SPDX-License-Identifier: MIT OR Apache-2.0

//! The record service against PostgreSQL, on tables made by the DDL engine.
//!
//! The workspace "Lab" has the table `items`. Root is its administrator,
//! Alice editor, Bob viewer; Carol is not a member. A second workspace,
//! "Other lab", has a table of the same name and Carol as its administrator.

use chrono::{NaiveDate, NaiveTime};
use no50kyear_auth::{Auth, NewUser, Principal, Settings, create_user};
use no50kyear_catalog::CatalogCache;
use no50kyear_catalog::testing::{TestDb, scalar_text};
use no50kyear_core::catalog::{FieldType, WorkspaceCatalog};
use no50kyear_core::error::{Error, ErrorKind};
use no50kyear_core::value::Value;
use no50kyear_ddl::engine::{
    self, Change, FieldInput, LinkInput, OptionInput, RuleInput, TableInput,
};
use no50kyear_ddl::structure::{self, AppInput, WorkspaceInput};
use no50kyear_records::{PageRequest, Record, Records, SEARCH_IDS_MAX};
use serde_json::json;
use sqlx::{Postgres, Transaction};
use std::sync::Arc;

struct Lab {
    t: TestDb,
    root: Principal,
    alice: Principal,
    bob: Principal,
    carol: Principal,
    /// Id of "Lab".
    ws: i64,
    /// Id of "Other lab".
    other: i64,
}

async fn apply(t: &TestDb, who: &Principal, ws: i64, change: Change) {
    engine::apply(&t.db, who, ws, &change, true)
        .await
        .unwrap_or_else(|e| panic!("{change:?}: {e:?}"));
}

async fn table_with(t: &TestDb, who: &Principal, ws: i64, fields: Vec<FieldInput>) {
    let app = AppInput {
        name: "Lab".into(),
        ..AppInput::default()
    };
    structure::create_app(&t.db, who, ws, app).await.unwrap();
    let table = TableInput {
        name: "Items".into(),
        ..TableInput::default()
    };
    apply(
        t,
        who,
        ws,
        Change::CreateTable {
            app: "lab".into(),
            table,
        },
    )
    .await;
    for field in fields {
        apply(
            t,
            who,
            ws,
            Change::AddField {
                table: "items".into(),
                field,
            },
        )
        .await;
    }
    no50kyear_ddl::followup::run_pending(&t.db, ws)
        .await
        .unwrap();
}

fn fields() -> Vec<FieldInput> {
    vec![
        FieldInput {
            required: true,
            ..FieldInput::new("Name", FieldType::Text)
        },
        FieldInput::new("Stock", FieldType::Number),
        FieldInput {
            default: Some(json!(true)),
            ..FieldInput::new("Active", FieldType::Bool)
        },
        FieldInput::new("Since", FieldType::Date),
        FieldInput::new("Opens", FieldType::Time),
        FieldInput::new("Seen", FieldType::Datetime),
        FieldInput {
            unique: true,
            ..FieldInput::new("Code", FieldType::Text)
        },
        FieldInput::new("Notes", FieldType::Multiline),
    ]
}

async fn lab() -> Lab {
    let t = TestDb::migrated().await.with_inventory().await;
    let auth = Auth::new(t.db.clone(), Settings::default());
    create_user(
        t.db.auth(),
        NewUser {
            email: "root@example.org".into(),
            display_name: "Root".into(),
            password: "correct horse battery".into(),
            locale: "en".into(),
            time_zone: "UTC".into(),
            instance_admin: true,
        },
    )
    .await
    .unwrap();
    let login = auth
        .login("root@example.org", "correct horse battery", None, None)
        .await
        .unwrap();
    let root = auth.authenticate(&login.token).await.unwrap().unwrap();
    let sample = |token: &'static str| {
        let auth = &auth;
        async move { auth.authenticate(token).await.unwrap().unwrap() }
    };
    let (alice, bob, carol) = (
        sample("tok-alice").await,
        sample("tok-bob").await,
        sample("tok-carol").await,
    );
    let workspace = |name: &str| WorkspaceInput {
        name: name.into(),
        main_locale: "en".into(),
        ..WorkspaceInput::default()
    };
    let ws = structure::create_workspace(&t.db, &root, 1, workspace("Lab"))
        .await
        .unwrap()
        .id;
    let other = structure::create_workspace(&t.db, &root, 2, workspace("Other lab"))
        .await
        .unwrap()
        .id;
    t.owner_sql(&format!(
        "INSERT INTO meta.membership VALUES ({ws}, '{}', 'editor'), ({ws}, '{}', 'viewer'), ({other}, '{}', 'admin')",
        alice.user_id, bob.user_id, carol.user_id
    ))
    .await;
    table_with(&t, &root, ws, fields()).await;
    table_with(
        &t,
        &carol,
        other,
        vec![FieldInput::new("Name", FieldType::Text)],
    )
    .await;
    Lab {
        t,
        root,
        alice,
        bob,
        carol,
        ws,
        other,
    }
}

impl Lab {
    /// All rows of the history of "Lab", as its owner sees them.
    async fn history_rows(&self) -> i64 {
        self.t
            .count(&format!("SELECT count(*) FROM ws_{}.history", self.ws))
            .await
    }

    /// A number that changes when a record of "Lab" is added, removed or changed.
    async fn rows(&self) -> i64 {
        self.t
            .count(&format!(
                "SELECT (count(*) * 100 + coalesce(sum(rev), 0))::bigint FROM ws_{}_v.items",
                self.ws
            ))
            .await
    }

    /// A request transaction of `who` and the catalog of a workspace as they see it.
    async fn session(
        &self,
        who: &Principal,
        ws: i64,
    ) -> (Transaction<'static, Postgres>, Arc<WorkspaceCatalog>) {
        let mut tx = who.begin(&self.t.db).await.unwrap();
        let catalog = match CatalogCache::new().get(&mut tx, ws).await {
            Ok(catalog) => catalog,
            // Not a member: the catalog as its owner sees it, to try the service with it.
            Err(_) => {
                let mut owner = self.t.db.owner().acquire().await.unwrap();
                CatalogCache::new().get(&mut owner, ws).await.unwrap()
            }
        };
        (tx, catalog)
    }
}

fn named(pairs: &[(&str, Value)]) -> Vec<(String, Value)> {
    pairs
        .iter()
        .map(|(n, v)| (n.to_string(), v.clone()))
        .collect()
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn number(s: &str) -> Value {
    Value::Number(s.into())
}

#[track_caller]
fn refused<T: std::fmt::Debug>(result: Result<T, Error>, kind: ErrorKind, code: &str) -> Error {
    let e = result.expect_err("must be refused");
    assert_eq!((e.kind, e.code), (kind, code), "{e:?}");
    e
}

#[track_caller]
fn problems<T: std::fmt::Debug>(result: Result<T, Error>) -> Vec<(String, &'static str)> {
    let e = result.expect_err("must be refused");
    assert_eq!(e.kind, ErrorKind::NotValid, "{e:?}");
    e.fields.iter().map(|f| (f.field.clone(), f.code)).collect()
}

fn one(field: &str, code: &'static str) -> Vec<(String, &'static str)> {
    vec![(field.to_string(), code)]
}

/// The value of a field by its internal name.
fn value<'r>(records: &Records, record: &'r Record, field: &str) -> &'r Value {
    record.value(records.table().field(field).unwrap().id)
}

// ---------------------------------------------------------------- create, read

#[tokio::test]
async fn a_record_keeps_every_kind_of_value_exactly() {
    let lab = lab().await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let since = NaiveDate::from_ymd_opt(2026, 2, 3).unwrap();
    let opens = NaiveTime::from_hms_opt(8, 30, 0).unwrap();
    let seen = "2026-07-15T12:00:00.250Z".parse().unwrap();
    let made = records
        .create(
            &mut tx,
            &named(&[
                ("name", text("Hex bolt M8")),
                ("stock", number("-12.50")),
                ("active", Value::Bool(false)),
                ("since", Value::Date(since)),
                ("opens", Value::Time(opens)),
                ("seen", Value::Instant(seen)),
                ("code", text("K-1")),
                ("notes", text("line one\nline two")),
            ]),
        )
        .await
        .unwrap();
    assert_eq!((made.id, made.rev), (1, 1));
    assert_eq!(
        (made.created_by, made.updated_by),
        (lab.alice.user_id, None)
    );
    let read = records.get(&mut tx, made.id).await.unwrap();
    assert_eq!(read, made);
    assert_eq!(value(&records, &read, "name"), &text("Hex bolt M8"));
    // The number is the one that was written, digit by digit.
    assert_eq!(value(&records, &read, "stock"), &number("-12.50"));
    assert_eq!(value(&records, &read, "active"), &Value::Bool(false));
    assert_eq!(value(&records, &read, "since"), &Value::Date(since));
    assert_eq!(value(&records, &read, "opens"), &Value::Time(opens));
    assert_eq!(value(&records, &read, "seen"), &Value::Instant(seen));
    assert_eq!(value(&records, &read, "notes"), &text("line one\nline two"));
    // The values are in the order of the table's fields.
    let order: Vec<i64> = read.values.iter().map(|(id, _)| *id).collect();
    let fields: Vec<i64> = records.readable().iter().map(|f| f.id).collect();
    assert_eq!(order, fields);

    // Fields that are not named are empty, or have their default.
    let plain = records
        .create(&mut tx, &named(&[("name", text("Nut"))]))
        .await
        .unwrap();
    assert_eq!(value(&records, &plain, "active"), &Value::Bool(true));
    assert_eq!(value(&records, &plain, "stock"), &Value::Null);
    assert_eq!(value(&records, &plain, "code"), &Value::Null);
    // A very long number survives as it is.
    let big = "123456789012345678901234567890.123456789012345678901234567890";
    let precise = records
        .create(
            &mut tx,
            &named(&[("name", text("Big")), ("stock", number(big))]),
        )
        .await
        .unwrap();
    assert_eq!(value(&records, &precise, "stock"), &number(big));
    refused(
        records.get(&mut tx, 99).await,
        ErrorKind::NotFound,
        "record.not_found",
    );
    tx.commit().await.unwrap();
    assert_eq!(
        lab.t
            .count(&format!("SELECT count(*) FROM ws_{}_v.items", lab.ws))
            .await,
        3
    );
}

#[tokio::test]
async fn values_that_are_not_valid_are_named_and_the_transaction_stays_usable() {
    let lab = lab().await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    // A required field: not named, or named as empty.
    assert_eq!(
        problems(
            records
                .create(&mut tx, &named(&[("stock", number("1"))]))
                .await
        ),
        one("name", "field.required")
    );
    assert_eq!(
        problems(
            records
                .create(&mut tx, &named(&[("name", Value::Null)]))
                .await
        ),
        one("name", "field.required")
    );
    // Several problems at once, each with its field.
    let many = records
        .create(
            &mut tx,
            &named(&[
                ("name", text(&"x".repeat(10_001))),
                ("stock", text("twelve")),
                ("since", number("5")),
                ("nothing", text("x")),
                ("stock", number("1,5")),
            ]),
        )
        .await;
    assert_eq!(
        problems(many),
        [
            ("name".to_string(), "field.too_long"),
            ("stock".to_string(), "field.wrong_kind_of_value"),
            ("since".to_string(), "field.wrong_kind_of_value"),
            ("nothing".to_string(), "field.not_found"),
            ("stock".to_string(), "field.not_a_number"),
        ]
    );
    // A value that must be unique and is taken: the database says so, the service names the field.
    records
        .create(
            &mut tx,
            &named(&[("name", text("A")), ("code", text("K-1"))]),
        )
        .await
        .unwrap();
    assert_eq!(
        problems(
            records
                .create(
                    &mut tx,
                    &named(&[("name", text("B")), ("code", text("K-1"))])
                )
                .await
        ),
        one("code", "field.not_unique")
    );
    // The refused writes left the transaction as it was: the next one works, and all of it commits.
    let b = records
        .create(
            &mut tx,
            &named(&[("name", text("B")), ("code", text("K-2"))]),
        )
        .await
        .unwrap();
    assert_eq!(
        problems(
            records
                .update(&mut tx, b.id, b.rev, &named(&[("code", text("K-1"))]))
                .await
        ),
        one("code", "field.not_unique")
    );
    assert_eq!(
        problems(
            records
                .update(&mut tx, b.id, b.rev, &named(&[("name", Value::Null)]))
                .await
        ),
        one("name", "field.required")
    );
    assert_eq!(records.get(&mut tx, b.id).await.unwrap(), b);
    tx.commit().await.unwrap();
    assert_eq!(
        scalar_text(
            &lab.t,
            &format!(
                "SELECT string_agg(name || ':' || code, ',' ORDER BY id) FROM ws_{}_v.items",
                lab.ws
            )
        )
        .await,
        "A:K-1,B:K-2"
    );
}

// ---------------------------------------------------------------- update, delete

#[tokio::test]
async fn an_update_needs_the_current_revision_and_bumps_it() {
    let lab = lab().await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let made = records
        .create(
            &mut tx,
            &named(&[("name", text("Bolt")), ("stock", number("5"))]),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();

    // Root changes it.
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let as_root = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let changed = as_root
        .update(
            &mut tx,
            made.id,
            1,
            &named(&[("stock", number("7")), ("name", text("Bolt"))]),
        )
        .await
        .unwrap();
    assert_eq!(
        (changed.rev, changed.updated_by),
        (2, Some(lab.root.user_id))
    );
    assert_eq!(value(&as_root, &changed, "stock"), &number("7"));
    assert!(changed.updated_at >= changed.created_at);
    assert_eq!(changed.created_by, lab.alice.user_id);
    // The same values again are no change: no new revision.
    let same = as_root
        .update(&mut tx, made.id, 2, &named(&[("stock", number("7"))]))
        .await
        .unwrap();
    assert_eq!(same, changed);
    assert_eq!(
        as_root.update(&mut tx, made.id, 2, &[]).await.unwrap().rev,
        2
    );
    tx.commit().await.unwrap();

    // Alice still has revision 1 on her screen.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let stale = refused(
        records
            .update(&mut tx, made.id, 1, &named(&[("stock", number("9"))]))
            .await,
        ErrorKind::Conflict,
        "record.conflict",
    );
    assert_eq!(stale.params, vec![("rev", "2".to_string())]);
    // Even a change that would change nothing is told that the record moved on.
    refused(
        records
            .update(&mut tx, made.id, 1, &named(&[("stock", number("7"))]))
            .await,
        ErrorKind::Conflict,
        "record.conflict",
    );
    refused(
        records
            .update(&mut tx, 99, 1, &named(&[("stock", number("9"))]))
            .await,
        ErrorKind::NotFound,
        "record.not_found",
    );
    // With the current revision it works, also back to empty.
    let emptied = records
        .update(&mut tx, made.id, 2, &named(&[("stock", Value::Null)]))
        .await
        .unwrap();
    assert_eq!(
        (emptied.rev, value(&records, &emptied, "stock")),
        (3, &Value::Null)
    );

    // Deleting: a stale revision is a conflict, the current one deletes, then it is gone.
    refused(
        records.delete(&mut tx, made.id, Some(2)).await,
        ErrorKind::Conflict,
        "record.conflict",
    );
    records.delete(&mut tx, made.id, Some(3)).await.unwrap();
    refused(
        records.delete(&mut tx, made.id, Some(3)).await,
        ErrorKind::NotFound,
        "record.not_found",
    );
    refused(
        records.get(&mut tx, made.id).await,
        ErrorKind::NotFound,
        "record.not_found",
    );
    // Without a revision it deletes whatever state the record is in.
    let other = records
        .create(&mut tx, &named(&[("name", text("Nut"))]))
        .await
        .unwrap();
    records.delete(&mut tx, other.id, None).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        lab.t
            .count(&format!("SELECT count(*) FROM ws_{}_v.items", lab.ws))
            .await,
        0
    );
}

// ---------------------------------------------------------------- rights

#[tokio::test]
async fn roles_decide_what_a_member_may_do_and_strangers_find_nothing() {
    let lab = lab().await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let made = records
        .create(
            &mut tx,
            &named(&[("name", text("Bolt")), ("stock", number("5"))]),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let before = lab.rows().await;

    // The viewer reads and changes nothing.
    let (mut tx, catalog) = lab.session(&lab.bob, lab.ws).await;
    let as_bob = Records::open(&mut tx, &catalog, "items").await.unwrap();
    assert_eq!(as_bob.get(&mut tx, made.id).await.unwrap(), made);
    assert_eq!(
        as_bob
            .page(&mut tx, &PageRequest::default())
            .await
            .unwrap()
            .records,
        vec![made.clone()]
    );
    refused(
        as_bob.create(&mut tx, &named(&[("name", text("x"))])).await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
    refused(
        as_bob
            .update(&mut tx, made.id, 1, &named(&[("name", text("x"))]))
            .await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
    refused(
        as_bob.delete(&mut tx, made.id, None).await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
    tx.commit().await.unwrap();

    // Carol is not a member of this workspace: the table is not there for her,
    // whatever catalog her request is given.
    let (mut tx, catalog) = lab.session(&lab.carol, lab.ws).await;
    refused(
        Records::open(&mut tx, &catalog, "items").await.map(|_| ()),
        ErrorKind::NotFound,
        "table.not_found",
    );
    drop(tx);
    // In her own workspace the table of the same name has her records only.
    let (mut tx, catalog) = lab.session(&lab.carol, lab.other).await;
    let hers = Records::open(&mut tx, &catalog, "items").await.unwrap();
    assert!(
        hers.page(&mut tx, &PageRequest::default())
            .await
            .unwrap()
            .records
            .is_empty()
    );
    let own = hers
        .create(&mut tx, &named(&[("name", text("Carol's"))]))
        .await
        .unwrap();
    assert_eq!(own.id, 1);
    refused(
        Records::open(&mut tx, &catalog, "nothing")
            .await
            .map(|_| ()),
        ErrorKind::NotFound,
        "table.not_found",
    );
    tx.commit().await.unwrap();
    // And Alice, who is not a member there, finds no table in it.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.other).await;
    refused(
        Records::open(&mut tx, &catalog, "items").await.map(|_| ()),
        ErrorKind::NotFound,
        "table.not_found",
    );
    drop(tx);
    assert_eq!(lab.rows().await, before);

    // Rules of the table: reading taken from viewers; a field only editors
    // read; a field only administrators write.
    lab.t
        .owner_sql(&format!(
            "UPDATE meta.field SET readable_roles = '{{editor}}' WHERE workspace_id = {0} AND internal_name = 'stock'; \
             UPDATE meta.field SET writable_roles = '{{admin}}' WHERE workspace_id = {0} AND internal_name = 'code'; \
             UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = {0}",
            lab.ws
        ))
        .await;
    let (mut tx, catalog) = lab.session(&lab.bob, lab.ws).await;
    let as_bob = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let seen = as_bob.get(&mut tx, made.id).await.unwrap();
    let stock = catalog.table("items").unwrap().field("stock").unwrap().id;
    assert!(seen.values.iter().all(|(id, _)| *id != stock));
    assert_eq!(seen.value(stock), &Value::Null);
    // He cannot order by what he cannot read.
    let by_stock = PageRequest {
        sort: Some("stock".into()),
        ..PageRequest::default()
    };
    refused(
        as_bob.page(&mut tx, &by_stock).await.map(|_| ()),
        ErrorKind::BadRequest,
        "request.not_valid",
    );
    drop(tx);
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    assert_eq!(
        value(
            &records,
            &records.get(&mut tx, made.id).await.unwrap(),
            "stock"
        ),
        &number("5")
    );
    assert_eq!(
        problems(
            records
                .update(
                    &mut tx,
                    made.id,
                    1,
                    &named(&[("code", text("K-9")), ("name", text("New"))])
                )
                .await
        ),
        one("code", "field.not_writable")
    );
    drop(tx);
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let as_root = Records::open(&mut tx, &catalog, "items").await.unwrap();
    as_root
        .update(&mut tx, made.id, 1, &named(&[("code", text("K-9"))]))
        .await
        .unwrap();
    tx.rollback().await.unwrap();

    lab.t
        .owner_sql(&format!(
            "UPDATE meta.permission_rule SET roles = '{{editor}}' WHERE workspace_id = {0} AND action = 'read'; \
             UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = {0}",
            lab.ws
        ))
        .await;
    let (mut tx, catalog) = lab.session(&lab.bob, lab.ws).await;
    refused(
        Records::open(&mut tx, &catalog, "items").await.map(|_| ()),
        ErrorKind::Forbidden,
        "record.forbidden",
    );
}

#[tokio::test]
async fn the_database_has_the_last_word_when_the_catalog_would_allow_more() {
    let lab = lab().await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let made = records
        .create(&mut tx, &named(&[("name", text("Bolt"))]))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    // The catalog is made to say that viewers may write; the policies of the
    // table were built for editors and still say no.
    lab.t
        .owner_sql(&format!(
            "UPDATE meta.permission_rule SET roles = '{{editor,viewer}}' WHERE workspace_id = {0}; \
             UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = {0}",
            lab.ws
        ))
        .await;
    let (mut tx, catalog) = lab.session(&lab.bob, lab.ws).await;
    let as_bob = Records::open(&mut tx, &catalog, "items").await.unwrap();
    assert!(as_bob.may(no50kyear_core::catalog::Action::Create));
    // The policy refuses the row as it would be, and that is what is said.
    refused(
        as_bob.create(&mut tx, &named(&[("name", text("x"))])).await,
        ErrorKind::Forbidden,
        "record.not_allowed_afterwards",
    );
    refused(
        as_bob
            .update(&mut tx, made.id, 1, &named(&[("name", text("x"))]))
            .await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
    refused(
        as_bob.delete(&mut tx, made.id, Some(1)).await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
    // Reading still works after the refusals, in the same transaction.
    assert_eq!(as_bob.get(&mut tx, made.id).await.unwrap(), made);
    tx.commit().await.unwrap();
    assert_eq!(
        scalar_text(
            &lab.t,
            &format!("SELECT name || rev FROM ws_{}_v.items", lab.ws)
        )
        .await,
        "Bolt1"
    );
}

// ---------------------------------------------------------------- paging

/// Reads every page of an order and returns the ids in the order read,
/// with the number of pages.
async fn walk(
    records: &Records<'_>,
    tx: &mut Transaction<'static, Postgres>,
    sort: Option<&str>,
    descending: bool,
    limit: u32,
) -> (Vec<i64>, u32) {
    let mut request = PageRequest {
        sort: sort.map(String::from),
        descending,
        then: Vec::new(),
        filter: None,
        after: None,
        limit,
    };
    let (mut ids, mut pages) = (Vec::new(), 0);
    loop {
        let page = records.page(tx, &request).await.unwrap();
        pages += 1;
        assert!(page.records.len() <= limit as usize);
        ids.extend(page.records.iter().map(|r| r.id));
        match page.next {
            Some(next) => request.after = Some(next),
            None => return (ids, pages),
        }
        assert!(pages < 100, "the paging does not end");
    }
}

#[tokio::test]
async fn pages_follow_the_order_with_empty_values_last_and_lose_no_record() {
    let lab = lab().await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    // 23 records: stock repeats, and every fourth has none.
    let mut expected: Vec<(Option<i64>, i64)> = Vec::new();
    for n in 1..=23i64 {
        let stock = (n % 4 != 0).then_some((n * 7) % 5);
        let mut input = vec![("name", text(&format!("Item {:02}", 24 - n)))];
        if let Some(stock) = stock {
            input.push(("stock", number(&stock.to_string())));
        }
        let made = records.create(&mut tx, &named(&input)).await.unwrap();
        expected.push((stock, made.id));
    }
    let ascending: Vec<i64> = {
        let mut with: Vec<_> = expected
            .iter()
            .filter(|(s, _)| s.is_some())
            .cloned()
            .collect();
        with.sort();
        let without = expected.iter().filter(|(s, _)| s.is_none()).cloned();
        with.into_iter().chain(without).map(|(_, id)| id).collect()
    };
    let descending: Vec<i64> = {
        let mut with: Vec<_> = expected
            .iter()
            .filter(|(s, _)| s.is_some())
            .cloned()
            .collect();
        with.sort();
        with.reverse();
        let without = expected.iter().filter(|(s, _)| s.is_none()).cloned();
        with.into_iter().chain(without).map(|(_, id)| id).collect()
    };
    // Every page size, among them those where a page ends exactly where the values end (17 have one).
    for limit in [1, 4, 5, 6, 17, 22, 23, 24, 500] {
        let (ids, pages) = walk(&records, &mut tx, Some("stock"), false, limit).await;
        assert_eq!(ids, ascending, "ascending by {limit}");
        assert_eq!(pages, 23u32.div_ceil(limit).max(1), "pages of {limit}");
        let (ids, _) = walk(&records, &mut tx, Some("stock"), true, limit).await;
        assert_eq!(ids, descending, "descending by {limit}");
    }
    // By id, both ways; by a text field (names were given in reverse).
    let all: Vec<i64> = (1..=23).collect();
    assert_eq!(
        walk(&records, &mut tx, None, false, 10).await,
        (all.clone(), 3)
    );
    let reversed: Vec<i64> = all.iter().rev().cloned().collect();
    assert_eq!(walk(&records, &mut tx, None, true, 10).await.0, reversed);
    assert_eq!(
        walk(&records, &mut tx, Some("name"), false, 7).await.0,
        reversed
    );
    assert_eq!(walk(&records, &mut tx, Some("name"), true, 7).await.0, all);
    // The default page has 50; more than 500 are not given at once.
    let page = records
        .page(&mut tx, &PageRequest::default())
        .await
        .unwrap();
    assert_eq!((page.records.len(), page.next), (23, None));
    let page = records
        .page(
            &mut tx,
            &PageRequest {
                limit: 100_000,
                ..PageRequest::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(page.records.len(), 23);

    // A record added or removed between two pages moves nothing that was read.
    let first = records
        .page(
            &mut tx,
            &PageRequest {
                sort: Some("stock".into()),
                limit: 5,
                ..PageRequest::default()
            },
        )
        .await
        .unwrap();
    records
        .delete(&mut tx, first.records[4].id, None)
        .await
        .unwrap();
    records
        .create(
            &mut tx,
            &named(&[("name", text("New")), ("stock", number("0"))]),
        )
        .await
        .unwrap();
    let second = records
        .page(
            &mut tx,
            &PageRequest {
                sort: Some("stock".into()),
                limit: 5,
                after: first.next.clone(),
                ..PageRequest::default()
            },
        )
        .await
        .unwrap();
    let second: Vec<i64> = second.records.iter().map(|r| r.id).collect();
    assert_eq!(second, ascending[5..10]);

    // A cursor belongs to its order; anything else is refused.
    let cursor = first.next.unwrap();
    for request in [
        PageRequest {
            sort: Some("name".into()),
            after: Some(cursor.clone()),
            ..PageRequest::default()
        },
        PageRequest {
            sort: Some("stock".into()),
            descending: true,
            after: Some(cursor.clone()),
            ..PageRequest::default()
        },
        PageRequest {
            after: Some(cursor.clone()),
            ..PageRequest::default()
        },
        PageRequest {
            sort: Some("stock".into()),
            after: Some("not a cursor".into()),
            ..PageRequest::default()
        },
        PageRequest {
            sort: Some("stock".into()),
            after: Some("e30".into()),
            ..PageRequest::default()
        },
        PageRequest {
            sort: Some("nothing".into()),
            ..PageRequest::default()
        },
    ] {
        refused(
            records.page(&mut tx, &request).await.map(|_| ()),
            ErrorKind::BadRequest,
            "request.not_valid",
        );
    }
}

#[tokio::test]
async fn a_page_can_be_filtered_by_one_test_of_one_field() {
    let lab = lab().await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    for (name, stock, code) in [
        ("Hex bolt", Some("5"), Some("K-1")),
        ("hex nut", Some("12.50"), None),
        ("Washer 100%", None, Some("K-3")),
        ("Spring_washer", Some("0"), None),
    ] {
        let mut input = vec![("name", text(name))];
        if let Some(stock) = stock {
            input.push(("stock", number(stock)));
        }
        if let Some(code) = code {
            input.push(("code", text(code)));
        }
        records.create(&mut tx, &named(&input)).await.unwrap();
    }
    let field = |name: &str| json!({ "op": "field", "name": name });
    let lit =
        |ty: &str, value: serde_json::Value| json!({ "op": "lit", "type": ty, "value": value });
    let cases: Vec<(serde_json::Value, Vec<i64>)> = vec![
        (
            json!({ "op": "eq", "left": field("name"), "right": lit("text", json!("Hex bolt")) }),
            vec![1],
        ),
        (
            json!({ "op": "contains", "left": field("name"), "right": lit("text", json!("hex")) }),
            vec![2],
        ),
        (
            json!({ "op": "contains", "left": field("name"), "right": lit("text", json!("hex")), "ci": true }),
            vec![1, 2],
        ),
        // The characters of LIKE are ordinary characters here.
        (
            json!({ "op": "contains", "left": field("name"), "right": lit("text", json!("%")) }),
            vec![3],
        ),
        (
            json!({ "op": "contains", "left": field("name"), "right": lit("text", json!("_")) }),
            vec![4],
        ),
        (
            json!({ "op": "starts_with", "left": field("name"), "right": lit("text", json!("Washer")) }),
            vec![3],
        ),
        // Numbers compare as numbers: 12.5 is 12.50.
        (
            json!({ "op": "eq", "left": field("stock"), "right": lit("number", json!("12.5")) }),
            vec![2],
        ),
        (
            json!({ "op": "gt", "left": field("stock"), "right": lit("number", json!("4")) }),
            vec![1, 2],
        ),
        // "is not 5" holds for a record without a stock; "less than" does not.
        (
            json!({ "op": "ne", "left": field("stock"), "right": lit("number", json!("5")) }),
            vec![2, 3, 4],
        ),
        (
            json!({ "op": "lt", "left": field("stock"), "right": lit("number", json!("5")) }),
            vec![4],
        ),
        (
            json!({ "op": "is_empty", "arg": field("code") }),
            vec![2, 4],
        ),
        (
            json!({ "op": "not", "arg": { "op": "is_empty", "arg": field("code") } }),
            vec![1, 3],
        ),
        (
            json!({ "op": "eq", "left": field("active"), "right": lit("bool", json!(true)) }),
            vec![1, 2, 3, 4],
        ),
    ];
    for (filter, expected) in cases {
        let request = PageRequest {
            filter: Some(filter.clone()),
            ..PageRequest::default()
        };
        let found: Vec<i64> = records
            .page(&mut tx, &request)
            .await
            .unwrap()
            .records
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(found, expected, "{filter}");
    }
    // Filter, order and paging together.
    let ci = json!({ "op": "ne", "left": field("stock"), "right": lit("number", json!("5")) });
    let mut request = PageRequest {
        filter: Some(ci),
        sort: Some("stock".into()),
        descending: true,
        limit: 2,
        ..PageRequest::default()
    };
    let first = records.page(&mut tx, &request).await.unwrap();
    request.after = first.next.clone();
    let second = records.page(&mut tx, &request).await.unwrap();
    let ids: Vec<i64> = first
        .records
        .iter()
        .chain(&second.records)
        .map(|r| r.id)
        .collect();
    assert_eq!((ids, second.next), (vec![2, 4, 3], None));

    // Whole expressions are conditions too: groups, the session, a field against a field.
    let count = |filter: serde_json::Value| PageRequest {
        filter: Some(filter),
        ..PageRequest::default()
    };
    let everything = records
        .page(&mut tx, &count(json!({ "op": "and", "args": [] })))
        .await
        .unwrap();
    let nothing = records
        .page(&mut tx, &count(json!({ "op": "or", "args": [] })))
        .await
        .unwrap();
    assert!(!everything.records.is_empty() && nothing.records.is_empty());
    for (filter, all) in [
        // Alice is editor, not administrator.
        (json!({ "op": "has_role", "roles": ["admin"] }), false),
        (
            json!({ "op": "has_role", "roles": ["admin", "editor"] }),
            true,
        ),
        (
            json!({ "op": "or", "args": [
                { "op": "eq", "left": field("name"), "right": field("name") },
                { "op": "has_role", "roles": ["admin"] } ] }),
            true,
        ),
        (
            json!({ "op": "not", "arg": { "op": "eq", "left": field("name"), "right": field("name") } }),
            false,
        ),
    ] {
        let found = records.page(&mut tx, &count(filter.clone())).await.unwrap();
        let expected = if all { everything.records.len() } else { 0 };
        assert_eq!(found.records.len(), expected, "{filter}");
    }

    // What is no expression over fields the caller may read is refused, with the reason.
    for (filter, code) in [
        (
            json!({ "op": "eq", "left": field("name"), "right": lit("text", json!("x")), "extra": 1 }),
            "view.filter_not_valid",
        ),
        (json!("name = x"), "view.filter_not_valid"),
        (
            json!({ "op": "regex", "left": field("name"), "right": lit("text", json!("x")) }),
            "view.filter_not_valid",
        ),
        (
            json!({ "op": "linked", "via": "name", "where": { "op": "const", "value": true } }),
            "view.filter_not_valid",
        ),
        (
            json!({ "op": "eq", "left": field("nothing"), "right": lit("text", json!("x")) }),
            "view.filter_field_unknown",
        ),
        (
            json!({ "op": "eq", "left": field("stock"), "right": lit("text", json!("5")) }),
            "view.filter_not_valid",
        ),
        (
            json!({ "op": "eq", "left": field("stock"), "right": lit("number", json!("five")) }),
            "view.filter_not_valid",
        ),
        (
            json!({ "op": "contains", "left": field("stock"), "right": lit("number", json!("5")) }),
            "view.filter_not_valid",
        ),
        (
            json!({ "op": "lt", "left": field("name"), "right": lit("text", json!("x")) }),
            "view.filter_not_valid",
        ),
        (
            json!({ "op": "eq", "left": field("name"), "right": lit("text", json!("")) }),
            "view.filter_not_valid",
        ),
        (
            json!({ "op": "eq", "left": field("stock"), "right": lit("number", json!("5")), "ci": true }),
            "view.filter_not_valid",
        ),
    ] {
        let request = PageRequest {
            filter: Some(filter.clone()),
            ..PageRequest::default()
        };
        refused(
            records.page(&mut tx, &request).await.map(|_| ()),
            ErrorKind::BadRequest,
            code,
        );
    }
}

#[tokio::test]
async fn a_large_table_is_sorted_only_by_a_field_with_an_index() {
    let lab = lab().await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    records
        .create(
            &mut tx,
            &named(&[("name", text("Bolt")), ("code", text("K-1"))]),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    // The planner's statistics are made to say that the table is large.
    let table = scalar_text(
        &lab.t,
        &format!(
            "SELECT physical_name FROM meta.tbl WHERE workspace_id = {}",
            lab.ws
        ),
    )
    .await;
    lab.t
        .superuser_sql(&format!(
            "UPDATE pg_class SET reltuples = 250000 WHERE oid = 'ws_{}.{table}'::regclass",
            lab.ws
        ))
        .await;

    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let by = |field: &str| PageRequest {
        sort: Some(field.into()),
        ..PageRequest::default()
    };
    let e = refused(
        records.page(&mut tx, &by("name")).await.map(|_| ()),
        ErrorKind::BadRequest,
        "view.sort_needs_index",
    );
    assert_eq!(e.params, vec![("field", "Name".to_string())]);
    // `code` is unique, so it has an index; and the order by id needs none.
    assert_eq!(
        records
            .page(&mut tx, &by("code"))
            .await
            .unwrap()
            .records
            .len(),
        1
    );
    assert_eq!(
        records
            .page(&mut tx, &PageRequest::default())
            .await
            .unwrap()
            .records
            .len(),
        1
    );
    drop(tx);
    // Once the field is indexed, it can be sorted by.
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::UpdateField {
            table: "items".into(),
            field: "name".into(),
            input: FieldInput {
                required: true,
                indexed: true,
                ..FieldInput::new("Name", FieldType::Text)
            },
        },
    )
    .await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    // The index is asked for and not built yet: still refused.
    refused(
        records.page(&mut tx, &by("name")).await.map(|_| ()),
        ErrorKind::BadRequest,
        "view.sort_needs_index",
    );
    drop(tx);
    no50kyear_ddl::followup::run_pending(&lab.t.db, lab.ws)
        .await
        .unwrap();
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    assert_eq!(
        records
            .page(&mut tx, &by("name"))
            .await
            .unwrap()
            .records
            .len(),
        1
    );
}

// ---------------------------------------------------------------- history

#[tokio::test]
async fn every_change_of_a_field_is_in_the_history_and_can_be_put_back() {
    use no50kyear_records::history::Op;
    let lab = lab().await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let field = |name: &str| catalog.table("items").unwrap().field(name).unwrap().id;
    let made = records
        .create(
            &mut tx,
            &named(&[("name", text("Bolt")), ("stock", number("12.50"))]),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();

    // Root changes two fields in one save; the same values again change nothing.
    let (mut tx, catalog_root) = lab.session(&lab.root, lab.ws).await;
    let as_root = Records::open(&mut tx, &catalog_root, "items")
        .await
        .unwrap();
    let changed = as_root
        .update(
            &mut tx,
            made.id,
            1,
            &named(&[("stock", number("7")), ("code", text("K-1"))]),
        )
        .await
        .unwrap();
    as_root
        .update(&mut tx, made.id, 2, &named(&[("stock", number("7"))]))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let (mut tx, _) = lab.session(&lab.alice, lab.ws).await;
    let history = records.history(&mut tx, made.id, 50).await.unwrap();
    assert_eq!(history.len(), 2, "{history:?}");
    // Newest first: the change by Root, then the creation by Alice.
    let (change, creation) = (&history[0], &history[1]);
    assert_eq!(
        (change.op, change.by, change.by_name.as_deref()),
        (Op::Changed, Some(lab.root.user_id), Some("Root"))
    );
    let pairs: Vec<(i64, &Value, &Value)> = change
        .fields
        .iter()
        .map(|f| (f.field_id, &f.old, &f.new))
        .collect();
    assert_eq!(
        pairs,
        [
            (field("stock"), &number("12.50"), &number("7")),
            (field("code"), &Value::Null, &text("K-1")),
        ]
    );
    assert_eq!(
        (creation.op, creation.by_name.as_deref()),
        (Op::Created, Some("Alice"))
    );
    let created: Vec<(i64, &Value)> = creation
        .fields
        .iter()
        .map(|f| (f.field_id, &f.new))
        .collect();
    // The default of `active` is part of what was created.
    assert_eq!(
        created,
        [
            (field("name"), &text("Bolt")),
            (field("stock"), &number("12.50")),
            (field("active"), &Value::Bool(true))
        ]
    );
    assert!(creation.seq < change.seq && creation.at <= change.at);

    // Putting the old stock back is an update like any other.
    let nothing = (ErrorKind::NotFound, "history.nothing_to_restore");
    refused(
        records
            .restore(&mut tx, made.id, changed.rev, change.seq, "name")
            .await,
        nothing.0,
        nothing.1,
    );
    refused(
        records
            .restore(&mut tx, made.id, changed.rev, creation.seq, "stock")
            .await,
        nothing.0,
        nothing.1,
    );
    refused(
        records
            .restore(&mut tx, made.id, changed.rev, 999, "stock")
            .await,
        nothing.0,
        nothing.1,
    );
    refused(
        records
            .restore(&mut tx, made.id, 1, change.seq, "stock")
            .await,
        ErrorKind::Conflict,
        "record.conflict",
    );
    let restored = records
        .restore(&mut tx, made.id, changed.rev, change.seq, "stock")
        .await
        .unwrap();
    assert_eq!(
        (restored.rev, value(&records, &restored, "stock")),
        (3, &number("12.50"))
    );
    assert_eq!(value(&records, &restored, "code"), &text("K-1"));
    let history = records.history(&mut tx, made.id, 50).await.unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history[0].by_name.as_deref(), Some("Alice"));
    assert_eq!(
        (&history[0].fields[0].old, &history[0].fields[0].new),
        (&number("7"), &number("12.50"))
    );
    tx.commit().await.unwrap();

    // The viewer reads the history and restores nothing; a field he may not read is not in it.
    lab.t
        .owner_sql(&format!(
            "UPDATE meta.field SET readable_roles = '{{editor}}' WHERE workspace_id = {0} AND internal_name = 'stock'; \
             UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = {0}",
            lab.ws
        ))
        .await;
    let (mut tx, catalog_bob) = lab.session(&lab.bob, lab.ws).await;
    let as_bob = Records::open(&mut tx, &catalog_bob, "items").await.unwrap();
    let seen = as_bob.history(&mut tx, made.id, 50).await.unwrap();
    assert_eq!(seen.len(), 3);
    assert!(
        seen.iter()
            .flat_map(|e| &e.fields)
            .all(|f| f.field_id != field("stock"))
    );
    refused(
        as_bob
            .restore(&mut tx, made.id, 3, change.seq, "code")
            .await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
    refused(
        as_bob.history(&mut tx, 99, 50).await,
        ErrorKind::NotFound,
        "record.not_found",
    );
    drop(tx);
    // Carol, with a session of her own in another workspace, gets no row of this history out of the database.
    let mut tx = lab.carol.begin(&lab.t.db).await.unwrap();
    let rows: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM ws_{}.history",
        lab.ws
    )))
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(rows, 0);
    drop(tx);

    // Deleted: the last entry has what the record was. Only administrators still see it.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    records.delete(&mut tx, made.id, None).await.unwrap();
    refused(
        records.history(&mut tx, made.id, 50).await,
        ErrorKind::NotFound,
        "record.not_found",
    );
    tx.commit().await.unwrap();
    let (mut tx, catalog_root) = lab.session(&lab.root, lab.ws).await;
    let as_root = Records::open(&mut tx, &catalog_root, "items")
        .await
        .unwrap();
    let history = as_root.history(&mut tx, made.id, 50).await.unwrap();
    assert_eq!(history.len(), 4);
    assert_eq!(history[0].op, Op::Deleted);
    let last: Vec<&Value> = history[0].fields.iter().map(|f| &f.old).collect();
    assert_eq!(
        last,
        [
            &text("Bolt"),
            &number("12.50"),
            &Value::Bool(true),
            &text("K-1")
        ]
    );
}

#[tokio::test]
async fn history_is_not_written_for_bookkeeping_and_survives_structure_changes() {
    let lab = lab().await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let made = records
        .create(
            &mut tx,
            &named(&[("name", text("Bolt")), ("notes", text("old note"))]),
        )
        .await
        .unwrap();
    records
        .update(&mut tx, made.id, 1, &named(&[("notes", text("new note"))]))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(lab.history_rows().await, 2);

    // Making a field searchable refreshes the search column of every row: no change of a field, no entry.
    let searchable = FieldInput {
        required: true,
        searchable: true,
        ..FieldInput::new("Name", FieldType::Text)
    };
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::UpdateField {
            table: "items".into(),
            field: "name".into(),
            input: searchable,
        },
    )
    .await;
    no50kyear_ddl::followup::run_pending(&lab.t.db, lab.ws)
        .await
        .unwrap();
    assert_eq!(lab.history_rows().await, 2);

    // A field in the trash keeps its past: the history still names what it was.
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::TrashField {
            table: "items".into(),
            field: "notes".into(),
        },
    )
    .await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let history = records.history(&mut tx, made.id, 50).await.unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(
        (&history[0].fields[0].old, &history[0].fields[0].new),
        (&text("old note"), &text("new note"))
    );
    drop(tx);

    // The partition of the month is made when it is missing (a workspace not written to for a while).
    let partition = scalar_text(
        &lab.t,
        &format!("SELECT inhrelid::regclass::text FROM pg_inherits WHERE inhparent = 'ws_{}.history'::regclass", lab.ws),
    )
    .await;
    lab.t.owner_sql(&format!("DROP TABLE {partition}")).await;
    assert_eq!(lab.history_rows().await, 0);
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    records
        .update(&mut tx, made.id, 2, &named(&[("name", text("Nut"))]))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(lab.history_rows().await, 1);

    // A table in the trash: reading the history of the workspace still works for the request role.
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::TrashTable {
            table: "items".into(),
        },
    )
    .await;
    let mut tx = lab.alice.begin(&lab.t.db).await.unwrap();
    let rows: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT count(*) FROM ws_{}.history",
        lab.ws
    )))
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(rows, 0);
    drop(tx);
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::RestoreTable {
            table: "items".into(),
        },
    )
    .await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    assert_eq!(
        records.history(&mut tx, made.id, 50).await.unwrap().len(),
        1
    );
    // Nobody writes the history by hand.
    let forged = format!(
        "INSERT INTO ws_{}.history (tbl, rec_id, op, diff) VALUES (1, 1, 'insert', '{{}}')",
        lab.ws
    );
    assert!(
        sqlx::query(sqlx::AssertSqlSafe(forged))
            .execute(&mut *tx)
            .await
            .is_err()
    );
}

// ---------------------------------------------------------------- choices, addresses, users

impl Lab {
    async fn option(&self, label: &str) -> i32 {
        scalar_text(
            &self.t,
            &format!(
                "SELECT id::text FROM meta.choice_option WHERE workspace_id = {} AND label = '{label}'",
                self.ws
            ),
        )
        .await
        .parse()
        .unwrap()
    }

    /// Adds a choice, a multiple choice, the three kinds of address and a user field to `items`.
    async fn with_more_fields(&self) {
        let options = |labels: &[&str]| Some(labels.iter().map(|l| OptionInput::new(l)).collect());
        for field in [
            FieldInput {
                options: options(&["Open", "Done", "Old"]),
                ..FieldInput::new("Status", FieldType::Choice)
            },
            FieldInput {
                options: options(&["Red", "Green", "Blue"]),
                indexed: true,
                ..FieldInput::new("Tags", FieldType::MultiChoice)
            },
            FieldInput::new("Mail", FieldType::Email),
            FieldInput::new("Phone", FieldType::Phone),
            FieldInput::new("Site", FieldType::Url),
            FieldInput::new("Owner", FieldType::User),
        ] {
            apply(
                &self.t,
                &self.root,
                self.ws,
                Change::AddField {
                    table: "items".into(),
                    field,
                },
            )
            .await;
        }
        no50kyear_ddl::followup::run_pending(&self.t.db, self.ws)
            .await
            .unwrap();
    }

    /// Archives the option "Old" of the status field.
    async fn archive_old(&self) {
        let mut options = Vec::new();
        for label in ["Open", "Done", "Old"] {
            options.push(OptionInput {
                id: Some(self.option(label).await),
                archived: label == "Old",
                ..OptionInput::new(label)
            });
        }
        apply(
            &self.t,
            &self.root,
            self.ws,
            Change::UpdateField {
                table: "items".into(),
                field: "status".into(),
                input: FieldInput {
                    options: Some(options),
                    ..FieldInput::new("Status", FieldType::Choice)
                },
            },
        )
        .await;
    }
}

#[tokio::test]
async fn options_addresses_and_users_are_kept_checked_and_found() {
    let lab = lab().await;
    lab.with_more_fields().await;
    let (open, done, old) = (
        lab.option("Open").await,
        lab.option("Done").await,
        lab.option("Old").await,
    );
    let (red, green, blue) = (
        lab.option("Red").await,
        lab.option("Green").await,
        lab.option("Blue").await,
    );
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();

    let made = records
        .create(
            &mut tx,
            &named(&[
                ("name", text("Bolt")),
                ("status", Value::Choice(old)),
                ("tags", Value::Choices(vec![red, blue])),
                ("mail", text("ada@example.org")),
                ("phone", text("+49 30 1234")),
                ("site", text("https://example.org/a")),
                ("owner", Value::User(lab.bob.user_id)),
            ]),
        )
        .await
        .unwrap();
    let read = records.get(&mut tx, made.id).await.unwrap();
    assert_eq!(value(&records, &read, "status"), &Value::Choice(old));
    assert_eq!(
        value(&records, &read, "tags"),
        &Value::Choices(vec![red.min(blue), red.max(blue)])
    );
    assert_eq!(value(&records, &read, "mail"), &text("ada@example.org"));
    assert_eq!(
        value(&records, &read, "owner"),
        &Value::User(lab.bob.user_id)
    );
    // The people a user field can name: the members, not the stranger.
    let people = records.people(&mut tx).await.unwrap();
    assert!(people.iter().any(|p| p.id == lab.bob.user_id));
    assert!(people.iter().all(|p| p.id != lab.carol.user_id));
    // The options as a reader names them.
    let status = catalog.table("items").unwrap().field("status").unwrap();
    let names: Vec<String> = records
        .options(status, no50kyear_core::catalog::Locale::En)
        .into_iter()
        .map(|o| o.label)
        .collect();
    assert_eq!(names, ["Open", "Done", "Old"]);

    // What is not a value of the field, not an option of it, not a member.
    for (field, bad, code) in [
        ("mail", text("nobody"), "field.not_an_email"),
        ("phone", text("call me"), "field.not_a_phone_number"),
        ("site", text("javascript:alert(1)"), "field.not_a_url"),
        ("status", Value::Choice(red), "field.not_an_option"),
        ("status", Value::Choice(999_999), "field.not_an_option"),
        ("status", text("Open"), "field.wrong_kind_of_value"),
        ("tags", Value::Choices(vec![open]), "field.not_an_option"),
        ("tags", Value::Choices(vec![]), "field.wrong_kind_of_value"),
        ("tags", Value::Choice(red), "field.wrong_kind_of_value"),
        (
            "owner",
            Value::User(lab.carol.user_id),
            "field.not_a_member",
        ),
    ] {
        let label = format!("{field} {bad:?}");
        let changed = records
            .update(&mut tx, made.id, 1, &named(&[(field, bad.clone())]))
            .await;
        assert_eq!(problems(changed), one(field, code), "{label}");
        let created = records
            .create(&mut tx, &named(&[("name", text("X")), (field, bad)]))
            .await;
        assert_eq!(problems(created), one(field, code), "{label}");
    }
    assert_eq!(records.get(&mut tx, made.id).await.unwrap().rev, 1);
    tx.commit().await.unwrap();

    // An archived option stays where it is, and is not chosen again.
    lab.archive_old().await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let kept = records
        .update(
            &mut tx,
            made.id,
            1,
            &named(&[("status", Value::Choice(old)), ("name", text("Bolt M8"))]),
        )
        .await
        .unwrap();
    assert_eq!(value(&records, &kept, "status"), &Value::Choice(old));
    let other = records
        .create(&mut tx, &named(&[("name", text("Nut"))]))
        .await
        .unwrap();
    let again = records
        .update(
            &mut tx,
            other.id,
            1,
            &named(&[("status", Value::Choice(old))]),
        )
        .await;
    assert_eq!(problems(again), one("status", "field.option_archived"));
    records
        .update(
            &mut tx,
            other.id,
            1,
            &named(&[
                ("status", Value::Choice(done)),
                ("tags", Value::Choices(vec![green])),
            ]),
        )
        .await
        .unwrap();
    // Emptying a multiple choice is no value at all.
    let emptied = records
        .update(&mut tx, made.id, 2, &named(&[("tags", Value::Null)]))
        .await
        .unwrap();
    assert_eq!(value(&records, &emptied, "tags"), &Value::Null);
    records
        .update(
            &mut tx,
            made.id,
            3,
            &named(&[("tags", Value::Choices(vec![red, blue]))]),
        )
        .await
        .unwrap();

    // Filters: one option, one of several, any, all and none of a list.
    let lit = |id: i32| json!({"op": "lit", "type": "choice", "value": id});
    let field = |name: &str| json!({"op": "field", "name": name});
    let found = |filter: serde_json::Value| PageRequest {
        filter: Some(filter),
        ..PageRequest::default()
    };
    let mut names = Vec::new();
    for filter in [
        json!({"op": "eq", "left": field("status"), "right": lit(done)}),
        json!({"op": "ne", "left": field("status"), "right": lit(done)}),
        json!({"op": "in", "value": field("status"), "list": [lit(old), lit(done)]}),
        json!({"op": "has_any", "value": field("tags"), "list": [lit(green), lit(blue)]}),
        json!({"op": "has_all", "value": field("tags"), "list": [lit(red), lit(blue)]}),
        json!({"op": "not", "arg": {"op": "has_any", "value": field("tags"), "list": [lit(red)]}}),
        json!({"op": "is_empty", "arg": field("owner")}),
        json!({"op": "eq", "left": field("owner"),
               "right": {"op": "lit", "type": "user", "value": lab.bob.user_id.to_string()}}),
        json!({"op": "contains", "left": field("mail"),
               "right": {"op": "lit", "type": "text", "value": "EXAMPLE"}, "ci": true}),
    ] {
        let page = records.page(&mut tx, &found(filter)).await.unwrap();
        let mut found: Vec<String> = page
            .records
            .iter()
            .map(|r| match value(&records, r, "name") {
                Value::Text(name) => name.clone(),
                _ => String::new(),
            })
            .collect();
        found.sort();
        names.push(found.join("+"));
    }
    assert_eq!(
        names,
        [
            "Nut",
            "Bolt M8",
            "Bolt M8+Nut",
            "Bolt M8+Nut",
            "Bolt M8",
            "Nut",
            "Nut",
            "Bolt M8",
            "Bolt M8"
        ]
    );
    // A test that is not for the type, and an order by ids, are refused.
    let wrong = records
        .page(
            &mut tx,
            &found(json!({"op": "has_any", "value": field("status"), "list": [lit(done)]})),
        )
        .await;
    refused(wrong, ErrorKind::BadRequest, "view.filter_not_valid");
    // Several options have no order; one option and a user have (by the
    // place of the option, by the name).
    for (by, ordered) in [("status", true), ("tags", false), ("owner", true)] {
        let sorted = records
            .page(
                &mut tx,
                &PageRequest {
                    sort: Some(by.into()),
                    ..PageRequest::default()
                },
            )
            .await;
        if ordered {
            assert!(sorted.is_ok(), "{by}: {sorted:?}");
            // And the other way round, the records without a value last both times.
            let back = records
                .page(
                    &mut tx,
                    &PageRequest {
                        sort: Some(by.into()),
                        descending: true,
                        ..PageRequest::default()
                    },
                )
                .await;
            assert!(back.is_ok(), "{by}: {back:?}");
        } else {
            refused(sorted, ErrorKind::BadRequest, "view.sort_not_for_type");
        }
    }
    let by_mail = records
        .page(
            &mut tx,
            &PageRequest {
                sort: Some("mail".into()),
                ..PageRequest::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(by_mail.records.len(), 2);

    // The history reads the values back as what they are, and puts one back.
    let history = records.history(&mut tx, made.id, 50).await.unwrap();
    let tags = catalog.table("items").unwrap().field("tags").unwrap().id;
    let changes: Vec<(Value, Value)> = history
        .iter()
        .flat_map(|e| e.fields.iter())
        .filter(|f| f.field_id == tags)
        .map(|f| (f.old.clone(), f.new.clone()))
        .collect();
    let both = Value::Choices(vec![red.min(blue), red.max(blue)]);
    assert_eq!(
        changes,
        [
            (Value::Null, both.clone()),
            (both.clone(), Value::Null),
            (Value::Null, both.clone())
        ]
    );
    let creation = history.last().unwrap();
    let owner = catalog.table("items").unwrap().field("owner").unwrap().id;
    assert!(
        creation
            .fields
            .iter()
            .any(|f| f.field_id == owner && f.new == Value::User(lab.bob.user_id)),
        "{creation:?}"
    );
    assert!(
        creation
            .fields
            .iter()
            .any(|f| f.field_id == status.id && f.new == Value::Choice(old))
    );
    let emptying = history
        .iter()
        .find(|e| {
            e.fields
                .iter()
                .any(|f| f.field_id == tags && f.new == Value::Null)
        })
        .unwrap();
    let restored = records
        .restore(&mut tx, made.id, 4, emptying.seq, "tags")
        .await;
    // The record holds that value already: nothing changes.
    assert_eq!(restored.unwrap().rev, 4);
    tx.commit().await.unwrap();

    // A viewer reads the options and the people, and writes nothing.
    let (mut tx, catalog) = lab.session(&lab.bob, lab.ws).await;
    let as_bob = Records::open(&mut tx, &catalog, "items").await.unwrap();
    assert!(!as_bob.people(&mut tx).await.unwrap().is_empty());
    let denied = as_bob
        .update(
            &mut tx,
            made.id,
            4,
            &named(&[("status", Value::Choice(open))]),
        )
        .await;
    refused(denied, ErrorKind::Forbidden, "record.forbidden");
    // A stranger gets no list of members of a workspace that is not theirs.
    let (mut tx, catalog) = lab.session(&lab.carol, lab.other).await;
    let as_carol = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let people = as_carol.people(&mut tx).await.unwrap();
    assert!(
        people.iter().all(|p| p.id != lab.alice.user_id),
        "{people:?}"
    );
}

// ---------------------------------------------------------------- links

#[tokio::test]
async fn links_are_named_chosen_listed_and_joined_as_the_caller_may() {
    use no50kyear_core::i18n::Locale;
    let lab = lab().await;
    let zone: chrono_tz::Tz = "UTC".parse().unwrap();
    // A second table, and from `items` a link to it and a set of its records.
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::CreateTable {
            app: "lab".into(),
            table: TableInput {
                name: "Shelves".into(),
                ..TableInput::default()
            },
        },
    )
    .await;
    for (table, field) in [
        ("shelves", FieldInput::new("Label", FieldType::Text)),
        (
            "items",
            FieldInput {
                link: Some(LinkInput::to("shelves")),
                ..FieldInput::new("Shelf", FieldType::LinkOne)
            },
        ),
        (
            "items",
            FieldInput {
                link: Some(LinkInput {
                    many_to_many: true,
                    reverse_name: "Also holds".into(),
                    ..LinkInput::to("shelves")
                }),
                ..FieldInput::new("Also on", FieldType::LinkMany)
            },
        ),
    ] {
        apply(
            &lab.t,
            &lab.root,
            lab.ws,
            Change::AddField {
                table: table.into(),
                field,
            },
        )
        .await;
    }
    no50kyear_ddl::followup::run_pending(&lab.t.db, lab.ws)
        .await
        .unwrap();

    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let items = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let shelves = Records::open(&mut tx, &catalog, "shelves").await.unwrap();
    let mut shelf = Vec::new();
    for label in ["A1", "A2", "B1"] {
        shelf.push(
            shelves
                .create(&mut tx, &named(&[("label", text(label))]))
                .await
                .unwrap()
                .id,
        );
    }
    let bolt = items
        .create(
            &mut tx,
            &named(&[("name", text("Bolt")), ("shelf", Value::Link(shelf[0]))]),
        )
        .await
        .unwrap();
    let nut = items
        .create(
            &mut tx,
            &named(&[("name", text("Nut")), ("shelf", Value::Link(shelf[0]))]),
        )
        .await
        .unwrap();
    assert_eq!(value(&items, &bolt, "shelf"), &Value::Link(shelf[0]));
    // A link to nothing is refused, by the service and with its field.
    let missing = items
        .update(&mut tx, bolt.id, 1, &named(&[("shelf", Value::Link(999))]))
        .await;
    assert_eq!(problems(missing), one("shelf", "field.link_missing"));
    let wrong = items
        .update(&mut tx, bolt.id, 1, &named(&[("shelf", text("A1"))]))
        .await;
    assert_eq!(problems(wrong), one("shelf", "field.wrong_kind_of_value"));

    // What the linked records are called, and which ones a picker offers.
    let link = catalog.table("items").unwrap().field("shelf").unwrap();
    let target = items.linked_table(link).unwrap();
    let mut names = target
        .names(&mut tx, &[shelf[0], shelf[2], 999], Locale::En, zone)
        .await
        .unwrap();
    names.sort();
    assert_eq!(
        names,
        [(shelf[0], "A1".to_string()), (shelf[2], "B1".to_string())]
    );
    let offered = |found: Vec<(i64, String)>| {
        found
            .into_iter()
            .map(|(_, l)| l)
            .collect::<Vec<_>>()
            .join(",")
    };
    let all = target
        .choose(&mut tx, "", false, 50, Locale::En, zone)
        .await
        .unwrap();
    assert_eq!(offered(all), "A1,A2,B1");
    let some = target
        .choose(&mut tx, "a", false, 50, Locale::En, zone)
        .await
        .unwrap();
    assert_eq!(offered(some), "A1,A2");
    let exact = target
        .choose(&mut tx, "b1", true, 2, Locale::En, zone)
        .await
        .unwrap();
    assert_eq!(offered(exact), "B1");
    let none = target
        .choose(&mut tx, "a", true, 2, Locale::En, zone)
        .await
        .unwrap();
    assert_eq!(offered(none), "");

    // The other side lists the records that link to it.
    let lists: Vec<&str> = shelves
        .link_lists()
        .iter()
        .map(|f| f.internal_name.as_str())
        .collect();
    assert_eq!(lists, ["items", "also_holds"]);
    let holds = catalog.table("shelves").unwrap().field("items").unwrap();
    assert!(!shelves.is_set(holds));
    let listed = shelves
        .linked(&mut tx, holds, shelf[0], 50, Locale::En, zone)
        .await
        .unwrap();
    assert_eq!(offered(listed), "Bolt,Nut");
    let empty = shelves
        .linked(&mut tx, holds, shelf[1], 50, Locale::En, zone)
        .await
        .unwrap();
    assert!(empty.is_empty());

    // A set of records on each side of a relation of many to many.
    let also_on = catalog.table("items").unwrap().field("also_on").unwrap();
    let also_holds = catalog
        .table("shelves")
        .unwrap()
        .field("also_holds")
        .unwrap();
    assert!(items.is_set(also_on));
    items
        .set_linked(&mut tx, also_on, bolt.id, &[shelf[1], shelf[2]])
        .await
        .unwrap();
    items
        .set_linked(&mut tx, also_on, nut.id, &[shelf[2]])
        .await
        .unwrap();
    let on = items
        .linked(&mut tx, also_on, bolt.id, 50, Locale::En, zone)
        .await
        .unwrap();
    assert_eq!(offered(on), "A2,B1");
    let holds_also = shelves
        .linked(&mut tx, also_holds, shelf[2], 50, Locale::En, zone)
        .await
        .unwrap();
    assert_eq!(offered(holds_also), "Bolt,Nut");
    // Set again from the other side: exactly what is given stays.
    shelves
        .set_linked(&mut tx, also_holds, shelf[2], &[nut.id])
        .await
        .unwrap();
    let on = items
        .linked(&mut tx, also_on, bolt.id, 50, Locale::En, zone)
        .await
        .unwrap();
    assert_eq!(offered(on), "A2");
    let missing = items
        .set_linked(&mut tx, also_on, bolt.id, &[shelf[1], 999])
        .await;
    assert_eq!(problems(missing), one("also_on", "field.link_missing"));
    // Joining changes no revision of the record.
    assert_eq!(items.get(&mut tx, bolt.id).await.unwrap().rev, 1);
    // A record that is linked to cannot be deleted; one that is only joined can.
    refused(
        shelves.delete(&mut tx, shelf[0], None).await,
        ErrorKind::Conflict,
        "record.in_use",
    );
    shelves.delete(&mut tx, shelf[1], None).await.unwrap();
    let on = items
        .linked(&mut tx, also_on, bolt.id, 50, Locale::En, zone)
        .await
        .unwrap();
    assert!(on.is_empty());
    tx.commit().await.unwrap();

    // A viewer reads names and lists and joins nothing.
    let (mut tx, catalog) = lab.session(&lab.bob, lab.ws).await;
    let as_bob = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let also_on = catalog.table("items").unwrap().field("also_on").unwrap();
    let seen = as_bob
        .linked(&mut tx, also_on, nut.id, 50, Locale::En, zone)
        .await
        .unwrap();
    assert_eq!(offered(seen), "B1");
    refused(
        as_bob.set_linked(&mut tx, also_on, nut.id, &[]).await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
    drop(tx);
    // Someone from another workspace gets nothing out of this one's tables.
    let (mut tx, catalog) = lab.session(&lab.carol, lab.ws).await;
    assert!(Records::open(&mut tx, &catalog, "shelves").await.is_err());
}

// ---------------------------------------------------------------- several sort keys, groups, saved views

#[tokio::test]
async fn pages_follow_several_keys_and_groups_are_counted_and_summed() {
    use no50kyear_core::catalog::Aggregate;
    let lab = lab().await;
    lab.with_more_fields().await;
    let (open, done) = (lab.option("Open").await, lab.option("Done").await);
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    // name, stock, status, since — in an order that is none of the wanted ones.
    let day = |d: u32| Value::Date(NaiveDate::from_ymd_opt(2026, 3, d).unwrap());
    for (name, stock, status, since) in [
        ("e", Some("5"), Some(open), Some(day(2))),
        ("b", Some("5"), Some(done), None),
        ("g", None, Some(open), Some(day(1))),
        ("a", Some("7"), None, Some(day(1))),
        ("d", Some("5"), Some(open), Some(day(1))),
        ("f", None, None, None),
        ("c", Some("7"), Some(done), Some(day(3))),
    ] {
        let mut values = vec![("name", text(name))];
        if let Some(stock) = stock {
            values.push(("stock", number(stock)));
        }
        if let Some(status) = status {
            values.push(("status", Value::Choice(status)));
        }
        if let Some(since) = since {
            values.push(("since", since));
        }
        records.create(&mut tx, &named(&values)).await.unwrap();
    }

    // Stock ascending, then since descending, then name: page by page, no
    // record lost or twice; no value comes last in each key.
    let order = |first: (&str, bool), then: &[(&str, bool)]| PageRequest {
        sort: Some(first.0.into()),
        descending: first.1,
        then: then.iter().map(|(n, d)| (n.to_string(), *d)).collect(),
        limit: 3,
        ..PageRequest::default()
    };
    let names = |page: &no50kyear_records::Page| -> String {
        page.records
            .iter()
            .map(|r| match value(&records, r, "name") {
                Value::Text(name) => name.clone(),
                _ => String::new(),
            })
            .collect()
    };
    let mut seen = String::new();
    let mut request = order(("stock", false), &[("since", true), ("name", false)]);
    loop {
        let page = records.page(&mut tx, &request).await.unwrap();
        seen.push_str(&names(&page));
        match page.next {
            Some(next) => request.after = Some(next),
            None => break,
        }
    }
    // 5: since 2, 1, none; 7: since 3, 1; no stock: since 1, none.
    assert_eq!(seen, "edbcagf");
    let mut seen = String::new();
    let mut request = order(("stock", true), &[("name", true)]);
    loop {
        let page = records.page(&mut tx, &request).await.unwrap();
        seen.push_str(&names(&page));
        match page.next {
            Some(next) => request.after = Some(next),
            None => break,
        }
    }
    assert_eq!(seen, "caedbgf");
    // A cursor belongs to its order; a field that has no order is no key.
    let first = records
        .page(&mut tx, &order(("stock", false), &[("name", false)]))
        .await
        .unwrap();
    let other = PageRequest {
        after: first.next,
        ..order(("stock", false), &[("since", false)])
    };
    refused(
        records.page(&mut tx, &other).await.map(|_| ()),
        ErrorKind::BadRequest,
        "request.not_valid",
    );
    refused(
        records
            .page(&mut tx, &order(("stock", false), &[("tags", false)]))
            .await
            .map(|_| ()),
        ErrorKind::BadRequest,
        "view.sort_not_for_type",
    );
    // A choice is ordered by the place of its option among the options —
    // "Open" before "Done" — page by page, the records without one last.
    for (request, expected) in [
        (
            PageRequest {
                sort: Some("status".into()),
                limit: 3,
                ..PageRequest::default()
            },
            "egdbcaf",
        ),
        (
            PageRequest {
                sort: Some("status".into()),
                descending: true,
                limit: 3,
                ..PageRequest::default()
            },
            "cbdgeaf",
        ),
        (order(("status", false), &[("name", false)]), "degbcaf"),
        (order(("status", true), &[("name", true)]), "cbgedfa"),
    ] {
        let mut seen = String::new();
        let mut request = request;
        loop {
            let page = records.page(&mut tx, &request).await.unwrap();
            seen.push_str(&names(&page));
            match page.next {
                Some(next) => request.after = Some(next),
                None => break,
            }
        }
        assert_eq!(seen, expected);
    }

    // Groups by status, with what the footer says about stock and since.
    let wanted = [
        ("stock".to_string(), Aggregate::Sum),
        ("stock".to_string(), Aggregate::Avg),
        ("stock".to_string(), Aggregate::Count),
        ("since".to_string(), Aggregate::Max),
    ];
    let groups = records
        .groups(&mut tx, None, &["status".to_string()], &wanted)
        .await
        .unwrap();
    let shown: Vec<String> = groups
        .iter()
        .map(|g| {
            format!(
                "{}{:?} n={} {:?}",
                if g.total { "total " } else { "" },
                g.keys,
                g.count,
                g.aggregates
            )
        })
        .collect();
    let d = |n: u32| format!("Date(2026-03-{n:02})");
    let mut by_option = [
        (
            open,
            format!(
                "[Choice({open})] n=3 [Number(\"10\"), Number(\"5\"), Number(\"2\"), {}]",
                d(2)
            ),
        ),
        (
            done,
            format!(
                "[Choice({done})] n=2 [Number(\"12\"), Number(\"6\"), Number(\"2\"), {}]",
                d(3)
            ),
        ),
    ];
    by_option.sort();
    assert_eq!(
        shown,
        [
            format!(
                "total [Null] n=7 [Number(\"29\"), Number(\"5.8\"), Number(\"5\"), {}]",
                d(3)
            ),
            by_option[0].1.clone(),
            by_option[1].1.clone(),
            format!(
                "[Null] n=2 [Number(\"7\"), Number(\"7\"), Number(\"1\"), {}]",
                d(1)
            ),
        ]
    );
    // Under a filter, by two fields, and the totals alone.
    let filter = json!({"op": "gt", "left": {"op": "field", "name": "stock"},
                        "right": {"op": "lit", "type": "number", "value": "5"}});
    let groups = records
        .groups(
            &mut tx,
            Some(&filter),
            &["status".to_string(), "stock".to_string()],
            &[],
        )
        .await
        .unwrap();
    assert_eq!(groups.len(), 3, "{groups:?}");
    assert_eq!((groups[0].total, groups[0].count), (true, 2));
    let totals = records
        .groups(&mut tx, None, &[], &wanted[..1])
        .await
        .unwrap();
    assert_eq!(totals.len(), 1);
    assert_eq!(totals[0].aggregates, [number("29")]);
    for (by, aggregates, code) in [
        (vec!["tags"], vec![], "view.group_not_for_type"),
        (vec!["notes"], vec![], "view.group_not_for_type"),
        (
            vec![],
            vec![("name", Aggregate::Sum)],
            "view.aggregate_not_for_type",
        ),
        (
            vec![],
            vec![("status", Aggregate::Max)],
            "view.aggregate_not_for_type",
        ),
        (vec!["nothing"], vec![], "view.filter_field_unknown"),
    ] {
        let by: Vec<String> = by.iter().map(|b| b.to_string()).collect();
        let aggregates: Vec<(String, Aggregate)> = aggregates
            .iter()
            .map(|(n, a)| (n.to_string(), *a))
            .collect();
        refused(
            records.groups(&mut tx, None, &by, &aggregates).await,
            ErrorKind::BadRequest,
            code,
        );
    }
}

#[tokio::test]
async fn views_are_saved_by_administrators_and_checked_against_the_table() {
    use no50kyear_core::catalog::{Aggregate, ViewColumn, ViewDef, ViewSort};
    use no50kyear_records::views::ViewInput;
    let lab = lab().await;
    lab.with_more_fields().await;
    let def = ViewDef {
        columns: vec![
            ViewColumn {
                field: "name".into(),
                width: Some(240),
            },
            ViewColumn {
                field: "stock".into(),
                width: None,
            },
        ],
        filter: Some(
            json!({"op": "not", "arg": {"op": "is_empty", "arg": {"op": "field", "name": "stock"}}}),
        ),
        sort: vec![
            ViewSort {
                field: "stock".into(),
                desc: true,
            },
            ViewSort {
                field: "name".into(),
                desc: false,
            },
        ],
        group: vec!["status".into()],
        aggregates: [("stock".to_string(), Aggregate::Sum)]
            .into_iter()
            .collect(),
        board: None,
        calendar: None,
        freeze: Some(2),
        gallery: None,
        chart: None,
        pivot: None,
        gantt: None,
        map: None,
        formats: Vec::new(),
        actions: Vec::new(),
        computed: Vec::new(),
    };
    let input = |name: &str, def: &ViewDef| ViewInput {
        name: name.into(),
        internal_name: String::new(),
        def: def.clone(),
    };

    // Root, the administrator, saves a view; it is read back as it was given.
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let made = records
        .create_view(&mut tx, &input("In stock", &def))
        .await
        .unwrap();
    assert_eq!(made, "in_stock");
    let again = records
        .create_view(&mut tx, &input("In stock", &ViewDef::default()))
        .await
        .unwrap();
    assert_eq!(again, "in_stock_2");
    tx.commit().await.unwrap();
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let items = catalog.table("items").unwrap().id;
    let names: Vec<String> = catalog
        .views(items)
        .map(|v| format!("{}{}", v.internal_name, if v.is_default { "*" } else { "" }))
        .collect();
    assert_eq!(names, ["all*", "in_stock", "in_stock_2"]);
    let saved = catalog.view(items, "in_stock").unwrap();
    assert_eq!(saved.definition(), def);
    assert_eq!((saved.name.as_str(), saved.rev), ("In stock", 1));
    // The view of the first release, a list of names, reads as columns.
    assert_eq!(
        catalog.view(items, "all").unwrap().definition(),
        ViewDef::default()
    );

    // What does not fit the table is refused, by its part.
    for (change, on, code) in [
        (
            ViewDef {
                columns: vec![ViewColumn {
                    field: "nothing".into(),
                    width: None,
                }],
                ..def.clone()
            },
            "columns",
            "view.column_not_valid",
        ),
        (
            ViewDef {
                columns: vec![ViewColumn {
                    field: "name".into(),
                    width: Some(5),
                }],
                ..def.clone()
            },
            "columns",
            "view.width_not_valid",
        ),
        (
            ViewDef {
                filter: Some(json!({"op": "eq", "left": {"op": "field", "name": "stock"},
                                    "right": {"op": "lit", "type": "text", "value": "x"}})),
                ..def.clone()
            },
            "filter",
            "view.filter_not_valid",
        ),
        (
            ViewDef {
                sort: vec![ViewSort {
                    field: "tags".into(),
                    desc: false,
                }],
                ..def.clone()
            },
            "sort",
            "view.sort_not_valid",
        ),
        (
            ViewDef {
                group: vec!["tags".into()],
                ..def.clone()
            },
            "group",
            "view.group_not_valid",
        ),
        (
            ViewDef {
                aggregates: [("name".to_string(), Aggregate::Sum)].into_iter().collect(),
                ..def.clone()
            },
            "aggregates",
            "view.aggregate_not_valid",
        ),
        (
            ViewDef {
                freeze: Some(4),
                ..def.clone()
            },
            "freeze",
            "view.freeze_not_valid",
        ),
    ] {
        let result = records
            .update_view(&mut tx, "in_stock", 1, &input("In stock", &change))
            .await;
        assert_eq!(problems(result), one(on, code), "{code}");
    }
    let unnamed = records.create_view(&mut tx, &input("  ", &def)).await;
    assert_eq!(problems(unnamed), one("name", "structure.name_not_valid"));

    // A change needs the revision; the name can change, the internal name too.
    let renamed = ViewInput {
        name: "Stocked".into(),
        internal_name: "stocked".into(),
        def: ViewDef::default(),
    };
    refused(
        records.update_view(&mut tx, "in_stock", 7, &renamed).await,
        ErrorKind::Conflict,
        "record.conflict",
    );
    assert_eq!(
        records
            .update_view(&mut tx, "in_stock", 1, &renamed)
            .await
            .unwrap(),
        "stocked"
    );
    let taken = ViewInput {
        internal_name: "all".into(),
        ..renamed.clone()
    };
    let result = records.update_view(&mut tx, "in_stock_2", 1, &taken).await;
    assert_eq!(
        problems(result),
        one("internal_name", "structure.internal_name_taken")
    );
    tx.commit().await.unwrap();

    // The default moves; the one the table opens with cannot be deleted.
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    assert_eq!(catalog.view(items, "stocked").unwrap().rev, 2);
    refused(
        records.delete_view(&mut tx, "all").await,
        ErrorKind::Conflict,
        "view.default_stays",
    );
    records.make_default_view(&mut tx, "stocked").await.unwrap();
    records.delete_view(&mut tx, "all").await.unwrap();
    refused(
        records.delete_view(&mut tx, "nothing").await,
        ErrorKind::NotFound,
        "view.not_found",
    );
    tx.commit().await.unwrap();
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let names: Vec<String> = catalog
        .views(items)
        .map(|v| format!("{}{}", v.internal_name, if v.is_default { "*" } else { "" }))
        .collect();
    assert_eq!(names, ["stocked*", "in_stock_2"]);

    // An editor reads views and saves none; the database says the same.
    let as_alice = Records::open(&mut tx, &catalog, "items").await.unwrap();
    for result in [
        as_alice
            .create_view(&mut tx, &input("Mine", &ViewDef::default()))
            .await
            .map(|_| ()),
        as_alice
            .update_view(&mut tx, "stocked", 2, &renamed)
            .await
            .map(|_| ()),
        as_alice.delete_view(&mut tx, "in_stock_2").await,
        as_alice.make_default_view(&mut tx, "in_stock_2").await,
    ] {
        refused(result, ErrorKind::Forbidden, "record.forbidden");
    }
    let direct = sqlx::query("UPDATE meta.view SET name = 'Hers' WHERE tbl_id = $1")
        .bind(items)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(direct.rows_affected(), 0);
    let announce = sqlx::query("SELECT meta.announce_definitions($1)")
        .bind(lab.ws)
        .execute(&mut *tx)
        .await;
    assert!(announce.is_err());
}

// ---------------------------------------------------------------- rules

#[tokio::test]
async fn the_rules_of_a_table_hold_in_the_service_and_are_said_when_they_refuse() {
    use no50kyear_core::catalog::Action;
    let lab = lab().await;
    lab.with_more_fields().await;
    let mine = json!({"op": "eq", "left": {"op": "field", "name": "owner"}, "right": {"op": "current_user"}});
    let rule = |action, roles: &[&str]| RuleInput {
        action,
        roles: roles.iter().map(|r| r.to_string()).collect(),
        condition: Some(mine.clone()),
        after_condition: None,
    };
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::SetRules {
            table: "items".into(),
            rules: vec![
                rule(Action::Read, &["editor", "viewer"]),
                rule(Action::Create, &["editor"]),
                rule(Action::Edit, &["editor"]),
                rule(Action::Delete, &["editor"]),
            ],
        },
    )
    .await;
    // Root, the administrator, writes records for everyone.
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let as_root = Records::open(&mut tx, &catalog, "items").await.unwrap();
    for (name, owner, stock) in [
        ("a-bolt", lab.alice.user_id, "5"),
        ("a-nut", lab.alice.user_id, "7"),
        ("b-bolt", lab.bob.user_id, "9"),
    ] {
        as_root
            .create(
                &mut tx,
                &named(&[
                    ("name", text(name)),
                    ("owner", Value::User(owner)),
                    ("stock", number(stock)),
                ]),
            )
            .await
            .unwrap();
    }
    let all = as_root
        .page(&mut tx, &PageRequest::default())
        .await
        .unwrap();
    assert_eq!(all.records.len(), 3);
    tx.commit().await.unwrap();

    // Alice reads and changes what is hers, with a filter and in groups too.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let records = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let names = |page: &no50kyear_records::Page| -> String {
        page.records
            .iter()
            .map(|r| match value(&records, r, "name") {
                Value::Text(name) => name.clone(),
                _ => String::new(),
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let page = records
        .page(&mut tx, &PageRequest::default())
        .await
        .unwrap();
    assert_eq!(names(&page), "a-bolt,a-nut");
    let bolts = PageRequest {
        filter: Some(
            json!({"op": "contains", "left": {"op": "field", "name": "name"},
                            "right": {"op": "lit", "type": "text", "value": "bolt"}}),
        ),
        sort: Some("stock".into()),
        ..PageRequest::default()
    };
    assert_eq!(
        names(&records.page(&mut tx, &bolts).await.unwrap()),
        "a-bolt"
    );
    let totals = records
        .groups(
            &mut tx,
            bolts.filter.as_ref(),
            &[],
            &[("stock".to_string(), no50kyear_core::catalog::Aggregate::Sum)],
        )
        .await
        .unwrap();
    assert_eq!(
        (totals[0].count, &totals[0].aggregates[0]),
        (1, &number("5"))
    );
    // Bob's record is not there for her, by any way.
    let his = all.records[2].id;
    refused(
        records.get(&mut tx, his).await,
        ErrorKind::NotFound,
        "record.not_found",
    );
    refused(
        records
            .update(&mut tx, his, 1, &named(&[("stock", number("1"))]))
            .await,
        ErrorKind::NotFound,
        "record.not_found",
    );
    // What she creates is hers; a record for someone else is refused, and said so.
    let made = records
        .create(
            &mut tx,
            &named(&[
                ("name", text("a-new")),
                ("owner", Value::User(lab.alice.user_id)),
            ]),
        )
        .await
        .unwrap();
    refused(
        records
            .create(
                &mut tx,
                &named(&[
                    ("name", text("for-bob")),
                    ("owner", Value::User(lab.bob.user_id)),
                ]),
            )
            .await,
        ErrorKind::Forbidden,
        "record.not_allowed_afterwards",
    );
    // Giving a record away would hide it from her: refused, nothing changed.
    refused(
        records
            .update(
                &mut tx,
                made.id,
                1,
                &named(&[("owner", Value::User(lab.bob.user_id))]),
            )
            .await,
        ErrorKind::Forbidden,
        "record.not_allowed_afterwards",
    );
    assert_eq!(records.get(&mut tx, made.id).await.unwrap().rev, 1);
    records.delete(&mut tx, made.id, Some(1)).await.unwrap();
    tx.commit().await.unwrap();

    // Bob reads his own and writes nothing: his role is in no rule for writing.
    let (mut tx, catalog) = lab.session(&lab.bob, lab.ws).await;
    let as_bob = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let page = as_bob.page(&mut tx, &PageRequest::default()).await.unwrap();
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].id, his);
    refused(
        as_bob
            .update(&mut tx, his, 1, &named(&[("stock", number("1"))]))
            .await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
}

// ---------------------------------------------------------------- print layouts

#[tokio::test]
async fn print_layouts_are_made_by_administrators_and_print_what_the_caller_reads() {
    use no50kyear_core::catalog::Action;
    use no50kyear_core::i18n::Locale;
    use no50kyear_core::print::PrintDef;
    use no50kyear_records::prints::PrintInput;
    let lab = lab().await;
    let zone: chrono_tz::Tz = "UTC".parse().unwrap();
    let today = NaiveDate::from_ymd_opt(2026, 11, 26).unwrap();
    // Orders, whose lines are the items that link to them.
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::CreateTable {
            app: "lab".into(),
            table: TableInput {
                name: "Orders".into(),
                ..TableInput::default()
            },
        },
    )
    .await;
    for (table, field) in [
        ("orders", FieldInput::new("Number", FieldType::Text)),
        (
            "items",
            FieldInput {
                link: Some(LinkInput {
                    reverse_name: "Lines".into(),
                    ..LinkInput::to("orders")
                }),
                ..FieldInput::new("Order", FieldType::LinkOne)
            },
        ),
        (
            "orders",
            FieldInput {
                link: Some(LinkInput {
                    many_to_many: true,
                    reverse_name: "Extra for".into(),
                    ..LinkInput::to("items")
                }),
                ..FieldInput::new("Extras", FieldType::LinkMany)
            },
        ),
    ] {
        apply(
            &lab.t,
            &lab.root,
            lab.ws,
            Change::AddField {
                table: table.into(),
                field,
            },
        )
        .await;
    }
    no50kyear_ddl::followup::run_pending(&lab.t.db, lab.ws)
        .await
        .unwrap();
    // Stock is for editors only.
    lab.t
        .owner_sql(&format!(
            "UPDATE meta.field SET readable_roles = '{{editor}}' WHERE workspace_id = {0} AND internal_name = 'stock'; \
             UPDATE meta.workspace SET structure_rev = structure_rev + 1 WHERE id = {0}",
            lab.ws
        ))
        .await;

    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let orders = Records::open(&mut tx, &catalog, "orders").await.unwrap();
    let items = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let order = orders
        .create(&mut tx, &named(&[("number", text("PO-1"))]))
        .await
        .unwrap()
        .id;
    for (name, stock, linked) in [
        ("Bolt", "2.50", true),
        ("Nut", "1.25", true),
        ("Washer", "10", true),
        ("Screw", "99", false),
    ] {
        let mut values = named(&[("name", text(name)), ("stock", number(stock))]);
        if linked {
            values.push(("order".into(), Value::Link(order)));
        }
        items.create(&mut tx, &values).await.unwrap();
    }
    tx.commit().await.unwrap();

    let def: PrintDef = no50kyear_core::document::decode(&json!({
        "v": 1,
        "header": [{"kind": "text", "text": "Order {number}", "other": {"de": "Bestellung {number}"}}],
        "body": [
            {"kind": "fields", "fields": ["number"]},
            {"kind": "list", "field": "lines", "columns": [
                {"field": "name", "width": 4},
                {"field": "stock", "align": "right", "total": "sum"}
            ], "filter": {"op": "gt", "left": {"op": "field", "name": "stock"}, "right": {"op": "lit", "type": "number", "value": "2"}},
               "sort": [{"field": "stock", "desc": true}]},
            {"kind": "list", "field": "extras", "columns": [{"field": "name"}]}
        ],
        "footer": [{"kind": "page_number"}]
    }))
    .unwrap();
    let input = |name: &str, roles: Option<Vec<String>>, def: &PrintDef| PrintInput {
        name: name.into(),
        internal_name: String::new(),
        roles,
        def: def.clone(),
    };

    // Only administrators make layouts.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let as_alice = Records::open(&mut tx, &catalog, "orders").await.unwrap();
    refused(
        as_alice
            .create_print(&mut tx, &input("Mine", None, &def))
            .await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
    drop(tx);

    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let orders = Records::open(&mut tx, &catalog, "orders").await.unwrap();
    // What does not fit the table is refused.
    let broken = |body: serde_json::Value| -> PrintDef {
        no50kyear_core::document::decode(&json!({"v": 1, "body": body})).unwrap()
    };
    for (def, code) in [
        (
            broken(json!([{"kind": "fields", "fields": ["nothing"]}])),
            "print.field_unknown",
        ),
        (
            broken(json!([{"kind": "list", "field": "number", "columns": [{"field": "name"}]}])),
            "print.field_not_for_block",
        ),
        (
            broken(json!([{"kind": "list", "field": "lines", "columns": [{"field": "nothing"}]}])),
            "print.list_not_valid",
        ),
        (
            broken(
                json!([{"kind": "list", "field": "lines", "columns": [{"field": "name", "total": "sum"}]}]),
            ),
            "print.list_not_valid",
        ),
        (
            broken(
                json!([{"kind": "list", "field": "extras", "columns": [{"field": "name"}], "sort": [{"field": "name"}]}]),
            ),
            "print.list_order_not_for_set",
        ),
        (
            broken(json!([{"kind": "image", "field": "number", "width": 30}])),
            "print.field_not_for_block",
        ),
        (
            broken(json!([{"kind": "columns", "columns": [[{"kind": "page_break"}]]}])),
            "print.block_not_here",
        ),
        (
            broken(json!([{"kind": "text", "text": "{nothing}"}])),
            "print.field_unknown",
        ),
        (
            broken(json!([{"kind": "spacer", "height": 900}])),
            "print.size_not_valid",
        ),
    ] {
        assert_eq!(
            problems(orders.create_print(&mut tx, &input("X", None, &def)).await),
            one("layout", code),
            "{code}"
        );
    }
    let header_list = PrintDef {
        header: def.body[1..2].to_vec(),
        ..PrintDef::default()
    };
    assert_eq!(
        problems(
            orders
                .create_print(&mut tx, &input("X", None, &header_list))
                .await
        ),
        one("layout", "print.block_not_here")
    );
    assert_eq!(
        problems(
            orders
                .create_print(&mut tx, &input("X", Some(vec!["r999".into()]), &def))
                .await
        ),
        one("roles", "rule.role_not_valid")
    );
    let sheet = orders
        .create_print(&mut tx, &input("Order sheet", None, &def))
        .await
        .unwrap();
    assert_eq!(sheet, "order_sheet");
    let admins = orders
        .create_print(&mut tx, &input("Internal", Some(Vec::new()), &def))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    // Alice, an editor: the list with her stock, filtered, ordered and summed.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let orders = Records::open(&mut tx, &catalog, "orders").await.unwrap();
    assert!(orders.may(Action::Read));
    let names: Vec<&str> = orders
        .prints()
        .iter()
        .map(|p| p.internal_name.as_str())
        .collect();
    assert_eq!(
        names,
        ["order_sheet"],
        "the one for administrators is not hers"
    );
    refused(
        orders.usable_print(&admins),
        ErrorKind::NotFound,
        "print.not_found",
    );
    let layout = orders.usable_print(&sheet).unwrap();
    let (data, pictures) = orders
        .print_data(
            &mut tx,
            &layout.definition().unwrap(),
            order,
            Locale::De,
            zone,
            today,
            "Seite {page} von {pages}",
        )
        .await
        .unwrap();
    assert!(pictures.is_empty());
    assert_eq!(data.title, "PO-1");
    assert_eq!(data.page, ["Seite ", " von ", ""]);
    assert_eq!(data.fields["number"].text, "PO-1");
    let lines = &data.lists["lines"];
    let column = |list: &no50kyear_core::print::List, f: &str| -> Vec<String> {
        list.rows.iter().map(|r| r[f].clone()).collect()
    };
    assert_eq!(column(lines, "name"), ["Washer", "Bolt"]);
    assert_eq!(column(lines, "stock"), ["10", "2,50"]);
    assert_eq!(lines.totals["stock"], "12,50");
    assert_eq!(lines.labels["stock"], "Stock");
    assert!(data.lists["extras"].rows.is_empty());
    // A record that is not there is not printed.
    refused(
        orders
            .print_data(
                &mut tx,
                &layout.definition().unwrap(),
                999,
                Locale::En,
                zone,
                today,
                "",
            )
            .await,
        ErrorKind::NotFound,
        "record.not_found",
    );
    drop(tx);

    // Bob, a viewer: the same list without the column he may not read.
    let (mut tx, catalog) = lab.session(&lab.bob, lab.ws).await;
    let orders = Records::open(&mut tx, &catalog, "orders").await.unwrap();
    let layout = orders.usable_print(&sheet).unwrap();
    let (data, _) = orders
        .print_data(
            &mut tx,
            &layout.definition().unwrap(),
            order,
            Locale::En,
            zone,
            today,
            "Page {page} of {pages}",
        )
        .await
        .unwrap();
    // The list of lines asks about stock, which he may not read: it is not
    // printed for him (it would tell him which lines have more than 2).
    assert!(!data.lists.contains_key("lines"));
    assert!(data.lists.contains_key("extras"));
    // Without the condition and the order, he gets the lines without the stock.
    let mut plain = layout.definition().unwrap();
    if let no50kyear_core::print::PrintBlock::List { filter, sort, .. } = &mut plain.body[1] {
        *filter = None;
        sort.clear();
    }
    let (data, _) = orders
        .print_data(&mut tx, &plain, order, Locale::En, zone, today, "")
        .await
        .unwrap();
    let lines = &data.lists["lines"];
    assert!(!lines.labels.contains_key("stock"));
    assert_eq!(column(lines, "name"), ["Bolt", "Nut", "Washer"]);
    assert!(lines.totals.is_empty());
    drop(tx);

    // Changing needs the revision; deleting removes it.
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let orders = Records::open(&mut tx, &catalog, "orders").await.unwrap();
    refused(
        orders
            .update_print(&mut tx, &sheet, 7, &input("Order sheet", None, &def))
            .await,
        ErrorKind::Conflict,
        "record.conflict",
    );
    let renamed = orders
        .update_print(
            &mut tx,
            &sheet,
            1,
            &PrintInput {
                internal_name: "sheet".into(),
                ..input("Sheet", None, &def)
            },
        )
        .await
        .unwrap();
    assert_eq!(renamed, "sheet");
    orders.delete_print(&mut tx, &admins).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        scalar_text(
            &lab.t,
            &format!(
                "SELECT string_agg(internal_name || ':' || rev, ',') FROM meta.print_layout WHERE workspace_id = {}",
                lab.ws
            )
        )
        .await,
        "sheet:2"
    );
}

#[tokio::test]
async fn pages_are_arranged_by_administrators_and_their_settings_are_checked() {
    use no50kyear_core::catalog::{Aggregate, Measure};
    use no50kyear_core::page::{ComponentDef, Kind, ParamFilter};
    use no50kyear_records::pages::{self, PageInput, Place};
    let lab = lab().await;
    let app = |catalog: &WorkspaceCatalog| catalog.app("lab").unwrap().id;
    let top = |index: usize| Place {
        parent: None,
        slot: 0,
        index,
    };

    // A member who does not administer the workspace makes no page.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let input = PageInput {
        name: "Stock overview".into(),
        ..PageInput::default()
    };
    refused(
        pages::create_page(&mut tx, &catalog, app(&catalog), &input).await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
    drop(tx);

    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let name = pages::create_page(&mut tx, &catalog, app(&catalog), &input)
        .await
        .unwrap();
    assert_eq!(name, "stock_overview");
    let second = pages::create_page(&mut tx, &catalog, app(&catalog), &input)
        .await
        .unwrap();
    assert_eq!(second, "stock_overview_2");
    let roles = PageInput {
        roles: Some(vec!["r999".into()]),
        ..input.clone()
    };
    assert_eq!(
        problems(pages::create_page(&mut tx, &catalog, app(&catalog), &roles).await),
        one("roles", "rule.role_not_valid")
    );
    tx.commit().await.unwrap();

    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let page = catalog
        .page(app(&catalog), "stock_overview")
        .unwrap()
        .clone();
    assert!(
        catalog
            .page(app(&catalog), "stock_overview_2")
            .unwrap()
            .position
            > page.position
    );
    let view = pages::add_component(&mut tx, &catalog, page.id, Kind::View, &top(0))
        .await
        .unwrap();
    let text = pages::add_component(&mut tx, &catalog, page.id, Kind::Text, &top(0))
        .await
        .unwrap();
    let tabs = pages::add_component(&mut tx, &catalog, page.id, Kind::Tabs, &top(9))
        .await
        .unwrap();
    let order = |all: &[pages::Component]| -> Vec<i64> {
        all.iter()
            .filter(|c| c.parent.is_none())
            .map(|c| c.id)
            .collect()
    };
    let all = pages::components(&mut tx, page.id).await.unwrap();
    assert_eq!(order(&all), vec![text, view, tabs]);

    // Settings are checked against the table and its views.
    let mut def = ComponentDef {
        table: "items".into(),
        view: "nothing".into(),
        rows: Some(5),
        ..ComponentDef::default()
    };
    let rev = all.iter().find(|c| c.id == view).unwrap().rev;
    assert_eq!(
        problems(
            pages::configure_component(&mut tx, &catalog, app(&catalog), page.id, view, rev, &def)
                .await
        ),
        one("view", "component.view_not_valid")
    );
    let all_view = catalog
        .views(catalog.table("items").unwrap().id)
        .next()
        .unwrap()
        .internal_name
        .clone();
    def.view = all_view.clone();
    def.filters = vec![ParamFilter {
        field: "nothing".into(),
        test: "eq".into(),
        param: "code".into(),
    }];
    assert_eq!(
        problems(
            pages::configure_component(&mut tx, &catalog, app(&catalog), page.id, view, rev, &def)
                .await
        ),
        one("filters", "component.filter_not_valid")
    );
    def.filters[0].field = "code".into();
    pages::configure_component(&mut tx, &catalog, app(&catalog), page.id, view, rev, &def)
        .await
        .unwrap();
    // An old revision is a conflict.
    refused(
        pages::configure_component(&mut tx, &catalog, app(&catalog), page.id, view, rev, &def)
            .await,
        ErrorKind::Conflict,
        "component.conflict",
    );
    let metric = pages::add_component(&mut tx, &catalog, page.id, Kind::Metric, &top(1))
        .await
        .unwrap();
    let sum_of = |field: &str| ComponentDef {
        table: "items".into(),
        measure: Some(Measure {
            field: field.into(),
            aggregate: Aggregate::Sum,
        }),
        ..ComponentDef::default()
    };
    assert_eq!(
        problems(
            pages::configure_component(
                &mut tx,
                &catalog,
                app(&catalog),
                page.id,
                metric,
                1,
                &sum_of("name")
            )
            .await
        ),
        one("measure", "component.measure_not_valid")
    );
    pages::configure_component(
        &mut tx,
        &catalog,
        app(&catalog),
        page.id,
        metric,
        1,
        &sum_of("stock"),
    )
    .await
    .unwrap();
    // A button needs a button script of the app.
    let button = pages::add_component(&mut tx, &catalog, page.id, Kind::Button, &top(9))
        .await
        .unwrap();
    let press = ComponentDef {
        label: "Go".into(),
        script: "nothing".into(),
        ..ComponentDef::default()
    };
    assert_eq!(
        problems(
            pages::configure_component(
                &mut tx,
                &catalog,
                app(&catalog),
                page.id,
                button,
                1,
                &press
            )
            .await
        ),
        one("script", "component.script_not_valid")
    );

    // Into the second tab: only once the tabs have two.
    let into = |slot: i32| Place {
        parent: Some(tabs),
        slot,
        index: 0,
    };
    refused(
        pages::place_component(&mut tx, &catalog, page.id, text, &into(1)).await,
        ErrorKind::BadRequest,
        "component.place_not_valid",
    );
    let two = ComponentDef {
        sections: vec!["Items".into(), "Orders".into()],
        ..ComponentDef::default()
    };
    pages::configure_component(&mut tx, &catalog, app(&catalog), page.id, tabs, 1, &two)
        .await
        .unwrap();
    pages::place_component(&mut tx, &catalog, page.id, text, &into(1))
        .await
        .unwrap();
    // Nothing goes into itself, nor into what is not a holder.
    refused(
        pages::place_component(&mut tx, &catalog, page.id, tabs, &into(0)).await,
        ErrorKind::BadRequest,
        "component.place_not_valid",
    );
    let into_view = Place {
        parent: Some(view),
        slot: 0,
        index: 0,
    };
    refused(
        pages::place_component(&mut tx, &catalog, page.id, text, &into_view).await,
        ErrorKind::BadRequest,
        "component.place_not_valid",
    );
    pages::resize_component(&mut tx, &catalog, page.id, metric, 4)
        .await
        .unwrap();
    refused(
        pages::resize_component(&mut tx, &catalog, page.id, metric, 13).await,
        ErrorKind::BadRequest,
        "component.width_not_valid",
    );
    let all = pages::components(&mut tx, page.id).await.unwrap();
    assert_eq!(order(&all), vec![metric, view, tabs, button]);
    let moved = all.iter().find(|c| c.id == text).unwrap();
    assert_eq!((moved.parent, moved.slot), (Some(tabs), 1));
    assert_eq!(all.iter().find(|c| c.id == metric).unwrap().width, 4);
    // Holders come before what they hold.
    let at = |id: i64| all.iter().position(|c| c.id == id).unwrap();
    assert!(at(tabs) < at(text));

    // One tab less takes what it held along.
    let one_tab = ComponentDef {
        sections: vec!["Items".into()],
        ..ComponentDef::default()
    };
    pages::configure_component(&mut tx, &catalog, app(&catalog), page.id, tabs, 2, &one_tab)
        .await
        .unwrap();
    let all = pages::components(&mut tx, page.id).await.unwrap();
    assert!(all.iter().all(|c| c.id != text));
    tx.commit().await.unwrap();

    // A viewer reads the components, and changes none of them.
    let (mut tx, catalog) = lab.session(&lab.bob, lab.ws).await;
    assert_eq!(pages::components(&mut tx, page.id).await.unwrap().len(), 4);
    refused(
        pages::remove_component(&mut tx, &catalog, page.id, view).await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
    drop(tx);
    // Someone of another workspace sees nothing of it.
    let mut tx = lab.carol.begin(&lab.t.db).await.unwrap();
    assert!(
        pages::components(&mut tx, page.id)
            .await
            .unwrap()
            .is_empty()
    );
    drop(tx);

    // Removing the page removes its components.
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    pages::delete_page(&mut tx, &catalog, page.id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(lab.t.count("SELECT count(*) FROM meta.component").await, 0);
}

#[tokio::test]
async fn automations_are_made_by_administrators_checked_kept_as_versions_and_hold_what_they_name() {
    use no50kyear_core::automation::AutomationDef;
    use no50kyear_core::catalog::RunAs;
    use no50kyear_records::automations::AutomationInput;
    let lab = lab().await;
    // Movements of stock: a quantity, the item it moves, a note.
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::CreateTable {
            app: "lab".into(),
            table: TableInput {
                name: "Movements".into(),
                ..TableInput::default()
            },
        },
    )
    .await;
    for field in [
        FieldInput::new("Qty", FieldType::Number),
        FieldInput::new("Note", FieldType::Text),
        FieldInput {
            link: Some(LinkInput {
                reverse_name: "Movements".into(),
                ..LinkInput::to("items")
            }),
            ..FieldInput::new("Item", FieldType::LinkOne)
        },
    ] {
        apply(
            &lab.t,
            &lab.root,
            lab.ws,
            Change::AddField {
                table: "movements".into(),
                field,
            },
        )
        .await;
    }
    no50kyear_ddl::followup::run_pending(&lab.t.db, lab.ws)
        .await
        .unwrap();

    let def = |value: serde_json::Value| -> AutomationDef {
        no50kyear_core::document::validate_for_write(&value).unwrap()
    };
    // A movement changes the stock of its item by its quantity.
    let stock = def(json!({
        "v": 1,
        "trigger": {"on": "record", "events": ["create", "update"], "fields": ["qty"]},
        "condition": {"op": "not", "arg": {"op": "is_empty", "arg": {"op": "field", "name": "item"}}},
        "actions": [{"do": "update_linked", "link": "item", "set": [{"field": "stock", "mode": "add", "value":
            {"op": "sub", "left": {"op": "coalesce", "args": [{"op": "field", "name": "qty"}, {"op": "lit", "type": "number", "value": "0"}]},
             "right": {"op": "coalesce", "args": [{"op": "old", "name": "qty"}, {"op": "lit", "type": "number", "value": "0"}]}}}]}]
    }));
    let input = |name: &str, def: &AutomationDef| AutomationInput {
        name: name.into(),
        internal_name: String::new(),
        run_as: RunAs::Writer,
        def: def.clone(),
    };

    // Only administrators make them, and only they see them; but the
    // catalog every member loads has them, for the writes they make.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let as_alice = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    refused(
        as_alice
            .create_automation(&mut tx, &input("Mine", &stock))
            .await,
        ErrorKind::Forbidden,
        "record.forbidden",
    );
    drop(tx);

    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let movements = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    let made = movements
        .create_automation(&mut tx, &input("Stock follows movements", &stock))
        .await
        .unwrap();
    assert_eq!(made, "stock_follows_movements");

    // What does not fit is refused, naming what is wrong.
    let wrong = |value: serde_json::Value| def(value);
    for (case, code) in [
        // Fields to watch are for a change only.
        (
            json!({"v": 1, "trigger": {"on": "record", "events": ["create"], "fields": ["qty"]},
                   "actions": [{"do": "refuse", "message": "No."}]}),
            "automation.trigger_not_valid",
        ),
        (
            json!({"v": 1, "trigger": {"on": "record", "events": []},
                   "actions": [{"do": "refuse", "message": "No."}]}),
            "automation.trigger_not_valid",
        ),
        (
            json!({"v": 1, "trigger": {"on": "record", "events": ["update"], "fields": ["weight"]},
                   "actions": [{"do": "refuse", "message": "No."}]}),
            "automation.field_unknown",
        ),
        (
            json!({"v": 1, "trigger": {"on": "record", "events": ["create"]},
                   "condition": {"op": "eq", "left": {"op": "field", "name": "weight"}, "right": {"op": "lit", "type": "number", "value": "1"}},
                   "actions": [{"do": "refuse", "message": "No."}]}),
            "automation.condition_not_valid",
        ),
        // The value before the change is for values, not for the condition.
        (
            json!({"v": 1, "trigger": {"on": "record", "events": ["update"]},
                   "condition": {"op": "is_empty", "arg": {"op": "old", "name": "qty"}},
                   "actions": [{"do": "refuse", "message": "No."}]}),
            "automation.condition_not_valid",
        ),
        // Text into a number.
        (
            json!({"v": 1, "trigger": {"on": "record", "events": ["create"]},
                   "actions": [{"do": "set_field", "set": [{"field": "qty", "value": {"op": "lit", "type": "text", "value": "a"}}]}]}),
            "automation.value_not_valid",
        ),
        // Adding is for numbers.
        (
            json!({"v": 1, "trigger": {"on": "record", "events": ["create"]},
                   "actions": [{"do": "set_field", "set": [{"field": "note", "mode": "add", "value": {"op": "lit", "type": "text", "value": "a"}}]}]}),
            "automation.value_not_valid",
        ),
        // A deleted record has nothing to set.
        (
            json!({"v": 1, "trigger": {"on": "record", "events": ["delete"]},
                   "actions": [{"do": "set_field", "set": [{"field": "note", "value": {"op": "lit", "type": "text", "value": "a"}}]}]}),
            "automation.actions_not_valid",
        ),
        (
            json!({"v": 1, "trigger": {"on": "record", "events": ["create"]}, "actions": []}),
            "automation.actions_not_valid",
        ),
        (
            json!({"v": 1, "trigger": {"on": "record", "events": ["create"]},
                   "actions": [{"do": "update_linked", "link": "note", "set": [{"field": "stock", "value": {"op": "field", "name": "qty"}}]}]}),
            "automation.field_unknown",
        ),
        (
            json!({"v": 1, "trigger": {"on": "record", "events": ["create"]},
                   "actions": [{"do": "create_record", "table": "nowhere"}]}),
            "automation.table_unknown",
        ),
        (
            json!({"v": 1, "trigger": {"on": "record", "events": ["create"]},
                   "actions": [{"do": "refuse", "message": "  "}]}),
            "automation.message_not_valid",
        ),
    ] {
        assert_eq!(
            problems(
                movements
                    .create_automation(&mut tx, &input("Wrong", &wrong(case.clone())))
                    .await
            ),
            one("definition", code),
            "{case}"
        );
    }
    // A new movement for each new item, linked to it.
    let items = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let opening = def(json!({
        "v": 1,
        "trigger": {"on": "record", "events": ["create"]},
        "actions": [{"do": "create_record", "table": "movements", "link": "item", "set": [
            {"field": "qty", "value": {"op": "field", "name": "stock"}},
            {"field": "note", "value": {"op": "lit", "type": "text", "value": "Opening stock"}}]}]
    }));
    items
        .create_automation(&mut tx, &input("Opening stock", &opening))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    // Each save is a version; a stale revision is refused; switching off
    // keeps the version.
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let movements = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    let current = movements.automations()[0].clone();
    assert_eq!(
        (current.version, current.rev, current.enabled),
        (1, 1, true)
    );
    let mut changed = stock.clone();
    changed.condition = None;
    let saved = movements
        .update_automation(
            &mut tx,
            "stock_follows_movements",
            1,
            &AutomationInput {
                internal_name: "stock".into(),
                ..input("Stock", &changed)
            },
        )
        .await
        .unwrap();
    assert_eq!(saved, "stock");
    refused(
        movements
            .update_automation(
                &mut tx,
                "stock_follows_movements",
                1,
                &input("Again", &changed),
            )
            .await,
        ErrorKind::Conflict,
        "record.conflict",
    );
    tx.commit().await.unwrap();
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let movements = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    refused(
        movements
            .enable_automation(&mut tx, "stock", 1, false)
            .await,
        ErrorKind::Conflict,
        "record.conflict",
    );
    movements
        .enable_automation(&mut tx, "stock", 2, false)
        .await
        .unwrap();
    let versions = movements
        .automation_versions(&mut tx, "stock")
        .await
        .unwrap();
    assert_eq!(
        versions
            .iter()
            .map(|v| (
                v.version,
                v.name.as_str(),
                v.def.as_ref().map(|d| d.condition.is_some())
            ))
            .collect::<Vec<_>>(),
        vec![
            (2, "Stock", Some(false)),
            (1, "Stock follows movements", Some(true))
        ]
    );
    assert_eq!(versions[0].saved_by, Some(lab.root.user_id));
    tx.commit().await.unwrap();
    let (mut tx, catalog) = lab.session(&lab.bob, lab.ws).await;
    let table = catalog.table("movements").unwrap();
    let seen = catalog.automations(table.id).next().unwrap();
    assert_eq!(
        (seen.version, seen.enabled, seen.internal_name.as_str()),
        (2, false, "stock")
    );
    let as_bob = Records::open(&mut tx, &catalog, "items").await;
    // Bob reads the catalog, not the list.
    if let Ok(as_bob) = as_bob {
        assert!(as_bob.automations().is_empty());
    }
    // Versions are the administrators'.
    assert_eq!(
        lab.t
            .count(&format!(
                "SELECT count(*) FROM meta.automation_version WHERE workspace_id = {}",
                lab.ws
            ))
            .await,
        3
    );
    let seen_by_bob: i64 = sqlx::query_scalar("SELECT count(*) FROM meta.automation_version")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(seen_by_bob, 0);
    drop(tx);

    // What an automation names keeps its name, its type and its place.
    let held = |e: Error| (e.kind, e.code);
    let rename = engine::apply(
        &lab.t.db,
        &lab.root,
        lab.ws,
        &Change::UpdateField {
            table: "items".into(),
            field: "stock".into(),
            input: FieldInput {
                internal_name: "quantity".into(),
                ..FieldInput::new("Stock", FieldType::Number)
            },
        },
        true,
    )
    .await
    .unwrap_err();
    assert_eq!(
        held(rename),
        (ErrorKind::Conflict, "field.used_in_automation")
    );
    let trash = engine::apply(
        &lab.t.db,
        &lab.root,
        lab.ws,
        &Change::TrashField {
            table: "movements".into(),
            field: "qty".into(),
        },
        true,
    )
    .await
    .unwrap_err();
    assert_eq!(
        held(trash),
        (ErrorKind::Conflict, "field.used_in_automation")
    );
    let renamed = engine::apply(
        &lab.t.db,
        &lab.root,
        lab.ws,
        &Change::UpdateTable {
            table: "movements".into(),
            input: TableInput {
                name: "Moves".into(),
                internal_name: "moves".into(),
                ..TableInput::default()
            },
        },
        true,
    )
    .await
    .unwrap_err();
    assert_eq!(
        held(renamed),
        (ErrorKind::Conflict, "table.used_in_automation")
    );
    // A field nobody names is free.
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::UpdateField {
            table: "items".into(),
            field: "notes".into(),
            input: FieldInput {
                internal_name: "remarks".into(),
                ..FieldInput::new("Remarks", FieldType::Multiline)
            },
        },
    )
    .await;

    // Ordered, then deleted with their versions.
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let items = Records::open(&mut tx, &catalog, "items").await.unwrap();
    items
        .order_automations(&mut tx, &["opening_stock".into()])
        .await
        .unwrap();
    refused(
        items.order_automations(&mut tx, &["nothing".into()]).await,
        ErrorKind::NotFound,
        "automation.not_found",
    );
    items
        .delete_automation(&mut tx, "opening_stock")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        lab.t
            .count(&format!(
                "SELECT count(*) FROM meta.automation_version WHERE workspace_id = {}",
                lab.ws
            ))
            .await,
        2
    );
}

/// Movements of stock in "Lab": a quantity, a note, the item it moves.
async fn movements(lab: &Lab) {
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::CreateTable {
            app: "lab".into(),
            table: TableInput {
                name: "Movements".into(),
                ..TableInput::default()
            },
        },
    )
    .await;
    for field in [
        FieldInput::new("Qty", FieldType::Number),
        FieldInput::new("Note", FieldType::Text),
        FieldInput {
            link: Some(LinkInput {
                reverse_name: "Movements".into(),
                ..LinkInput::to("items")
            }),
            ..FieldInput::new("Item", FieldType::LinkOne)
        },
    ] {
        apply(
            &lab.t,
            &lab.root,
            lab.ws,
            Change::AddField {
                table: "movements".into(),
                field,
            },
        )
        .await;
    }
    no50kyear_ddl::followup::run_pending(&lab.t.db, lab.ws)
        .await
        .unwrap();
}

/// Makes an automation of a table as Root.
async fn automation(lab: &Lab, table: &str, name: &str, def: serde_json::Value) {
    use no50kyear_core::catalog::RunAs;
    use no50kyear_records::automations::AutomationInput;
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    Records::open(&mut tx, &catalog, table)
        .await
        .unwrap()
        .create_automation(
            &mut tx,
            &AutomationInput {
                name: name.into(),
                internal_name: String::new(),
                run_as: RunAs::Writer,
                def: no50kyear_core::document::validate_for_write(&def).unwrap(),
            },
        )
        .await
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
    tx.commit().await.unwrap();
}

impl Lab {
    async fn stock(&self, item: &str) -> String {
        scalar_text(
            &self.t,
            &format!(
                "SELECT coalesce(stock::text, '-') FROM ws_{}_v.items WHERE name = '{item}'",
                self.ws
            ),
        )
        .await
    }

    async fn movement_count(&self) -> i64 {
        self.t
            .count(&format!("SELECT count(*) FROM ws_{}_v.movements", self.ws))
            .await
    }
}

#[tokio::test]
async fn automations_run_in_the_write_and_a_refusal_or_a_failure_takes_it_back() {
    let lab = lab().await;
    movements(&lab).await;
    let lit = |n: &str| json!({"op": "lit", "type": "number", "value": n});
    let field = |n: &str| json!({"op": "field", "name": n});
    // The stock of the item moves by the quantity, less what it was before.
    automation(
        &lab,
        "movements",
        "Stock follows",
        json!({
            "v": 1,
            "trigger": {"on": "record", "events": ["create", "update"], "fields": ["qty"]},
            "condition": {"op": "not", "arg": {"op": "is_empty", "arg": field("item")}},
            "actions": [{"do": "update_linked", "link": "item", "set": [{"field": "stock", "mode": "add", "value":
                {"op": "sub", "left": {"op": "coalesce", "args": [field("qty"), lit("0")]},
                 "right": {"op": "coalesce", "args": [{"op": "old", "name": "qty"}, lit("0")]}}}]}]
        }),
    )
    .await;
    // A deleted movement gives its quantity back.
    automation(
        &lab,
        "movements",
        "Stock back",
        json!({
            "v": 1,
            "trigger": {"on": "record", "events": ["delete"]},
            "actions": [{"do": "update_linked", "link": "item", "set": [{"field": "stock", "mode": "subtract",
                "value": {"op": "coalesce", "args": [field("qty"), lit("0")]}}]}]
        }),
    )
    .await;
    // Too much is refused, in the reader's language.
    automation(
        &lab,
        "movements",
        "Not that much",
        json!({
            "v": 1,
            "trigger": {"on": "record", "events": ["create", "update"]},
            "condition": {"op": "gt", "left": field("qty"), "right": lit("100")},
            "actions": [{"do": "refuse", "message": "Too much.", "other": {"de": "Zu viel."}}]
        }),
    )
    .await;
    // A movement without a note gets one.
    automation(
        &lab,
        "movements",
        "Note it",
        json!({
            "v": 1,
            "trigger": {"on": "record", "events": ["create"]},
            "condition": {"op": "is_empty", "arg": field("note")},
            "actions": [{"do": "set_field", "set": [{"field": "note", "value": {"op": "lit", "type": "text", "value": "moved"}}]}]
        }),
    )
    .await;

    // Alice, an editor, writes; the automations act as her.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let items = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let moves = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    let bolt = items
        .create(
            &mut tx,
            &named(&[("name", text("Bolt")), ("stock", number("10"))]),
        )
        .await
        .unwrap();
    let moved = moves
        .create(
            &mut tx,
            &named(&[("qty", number("5")), ("item", Value::Link(bolt.id))]),
        )
        .await
        .unwrap();
    // What the automation set is in the record the write gives back.
    let note = catalog
        .table("movements")
        .unwrap()
        .field("note")
        .unwrap()
        .id;
    assert_eq!(moved.value(note), &text("moved"));
    let moved = moves
        .update(
            &mut tx,
            moved.id,
            moved.rev,
            &named(&[("qty", number("7"))]),
        )
        .await
        .unwrap();
    // A change of what is not watched moves nothing.
    let moved = moves
        .update(
            &mut tx,
            moved.id,
            moved.rev,
            &named(&[("note", text("again"))]),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(lab.stock("Bolt").await, "17");

    // Refused: nothing of the write stays, and the transaction goes on.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let moves = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    let e = refused(
        moves
            .create(
                &mut tx,
                &named(&[("qty", number("500")), ("item", Value::Link(bolt.id))]),
            )
            .await,
        ErrorKind::NotValid,
        "automation.refused",
    );
    let shown = |locale| no50kyear_core::i18n::message(locale, &e.message_key(), &e.params);
    assert_eq!(
        shown(no50kyear_core::i18n::Locale::En).as_deref(),
        Some("Too much.")
    );
    assert_eq!(
        shown(no50kyear_core::i18n::Locale::De).as_deref(),
        Some("Zu viel.")
    );
    refused(
        moves
            .update(
                &mut tx,
                moved.id,
                moved.rev,
                &named(&[("qty", number("101"))]),
            )
            .await,
        ErrorKind::NotValid,
        "automation.refused",
    );
    moves
        .create(
            &mut tx,
            &named(&[("qty", number("1")), ("item", Value::Link(bolt.id))]),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(lab.stock("Bolt").await, "18");
    assert_eq!(lab.movement_count().await, 2);

    // A deletion gives back; its automation runs before the record goes.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let moves = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    moves.delete(&mut tx, moved.id, None).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(lab.stock("Bolt").await, "11");

    // The writer's rules: Alice may not change the stock any more, so the
    // automation that acts as her may not either, and her write is refused.
    lab.t
        .owner_sql(&format!(
            "UPDATE meta.field SET writable_roles = '{{}}' WHERE workspace_id = {} AND internal_name = 'stock'",
            lab.ws
        ))
        .await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let moves = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    let e = refused(
        moves
            .create(
                &mut tx,
                &named(&[("qty", number("2")), ("item", Value::Link(bolt.id))]),
            )
            .await,
        ErrorKind::Forbidden,
        "automation.not_allowed",
    );
    assert!(e.params.iter().any(|(_, v)| v == "Stock follows"), "{e:?}");
    drop(tx);

    // Run as automation: without a principal it cannot run …
    lab.t
        .owner_sql("UPDATE meta.automation SET run_as = 'automation' WHERE internal_name = 'stock_follows'")
        .await;
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let moves = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    refused(
        moves
            .create(
                &mut tx,
                &named(&[("qty", number("2")), ("item", Value::Link(bolt.id))]),
            )
            .await,
        ErrorKind::NotValid,
        "automation.no_principal",
    );
    drop(tx);
    // … with one, it acts with its role, and the history names it.
    let auth = Auth::new(lab.t.db.clone(), Settings::default());
    refused(
        auth.set_automation_role(&lab.alice, lab.ws, "admin", &[])
            .await,
        ErrorKind::Forbidden,
        "structure.forbidden",
    );
    auth.set_automation_role(&lab.root, lab.ws, "admin", &[])
        .await
        .unwrap();
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let moves = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    moves
        .create(
            &mut tx,
            &named(&[("qty", number("2")), ("item", Value::Link(bolt.id))]),
        )
        .await
        .unwrap();
    // The writer is herself again after it.
    let me: String = sqlx::query_scalar("SELECT meta.ctx_user()::text")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(me, lab.alice.user_id.to_string());
    tx.commit().await.unwrap();
    assert_eq!(lab.stock("Bolt").await, "13");
    assert_eq!(
        scalar_text(
            &lab.t,
            &format!(
                "SELECT u.kind || ' ' || u.display_name FROM ws_{}_v.items i JOIN meta.usr u ON u.id = i.updated_by WHERE i.name = 'Bolt'",
                lab.ws
            )
        )
        .await,
        "system Automation"
    );
    // No session of it outlives the write.
    assert_eq!(
        lab.t
            .count("SELECT count(*) FROM meta.session WHERE label = 'automation'")
            .await,
        0
    );
    // Not among the members, and no administrator who keeps the workspace managed.
    let members = auth.members(&lab.root, lab.ws).await.unwrap();
    assert!(members.iter().all(|m| m.display_name != "Automation"));
    assert_eq!(
        auth.automation_role(&lab.root, lab.ws).await.unwrap(),
        Some(("admin".to_string(), Vec::new()))
    );
}

#[tokio::test]
async fn automations_that_set_going_more_than_allowed_are_refused_with_their_chain() {
    let lab = lab().await;
    movements(&lab).await;
    // Every movement makes another: a chain without end, cut at depth 3.
    automation(
        &lab,
        "movements",
        "Echo",
        json!({
            "v": 1,
            "trigger": {"on": "record", "events": ["create"]},
            "condition": {"op": "eq", "left": {"op": "field", "name": "note"}, "right": {"op": "lit", "type": "text", "value": "echo"}},
            "actions": [{"do": "create_record", "table": "movements", "set": [
                {"field": "note", "value": {"op": "lit", "type": "text", "value": "echo"}}]}]
        }),
    )
    .await;
    // A change of an item notes it on all its movements.
    automation(
        &lab,
        "items",
        "Tell the movements",
        json!({
            "v": 1,
            "trigger": {"on": "record", "events": ["update"], "fields": ["stock"]},
            "actions": [{"do": "update_linked", "link": "movements", "set": [
                {"field": "note", "value": {"op": "lit", "type": "text", "value": "changed"}}]}]
        }),
    )
    .await;

    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let moves = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    // Logged as the web layer does: the failure on a connection of its own.
    let e = refused(
        no50kyear_records::hooks::logging(
            lab.t.db.app.clone(),
            moves.create(&mut tx, &named(&[("note", text("echo"))])),
        )
        .await,
        ErrorKind::NotValid,
        "automation.too_deep",
    );
    // Once, for the automation where it went wrong (the third Echo, whose
    // write would have set a fourth going); the done runs went with the write.
    let mut logged = String::new();
    for _ in 0..100 {
        logged = scalar_text(
            &lab.t,
            "SELECT coalesce(string_agg(outcome || ' ' || code, ','), '') FROM meta.automation_run",
        )
        .await;
        if !logged.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(logged, "failed automation.too_deep");
    assert!(
        e.params
            .iter()
            .any(|(n, v)| *n == "chain" && v == "Echo → Echo → Echo → Echo"),
        "{e:?}"
    );
    // One that does not echo is made, and nothing of the refused one stayed.
    moves
        .create(&mut tx, &named(&[("note", text("once"))]))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(lab.movement_count().await, 1);

    // 201 movements of one item: changing it would make 201 writes.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let items = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let moves = Records::open(&mut tx, &catalog, "movements").await.unwrap();
    let nut = items
        .create(&mut tx, &named(&[("name", text("Nut"))]))
        .await
        .unwrap();
    for _ in 0..201 {
        moves
            .create(&mut tx, &named(&[("item", Value::Link(nut.id))]))
            .await
            .unwrap();
    }
    refused(
        items
            .update(&mut tx, nut.id, nut.rev, &named(&[("stock", number("1"))]))
            .await,
        ErrorKind::NotValid,
        "automation.too_many_actions",
    );
    // With 200 it is done.
    let last: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT max(id) FROM ws_{}.{}",
        lab.ws,
        catalog.table("movements").unwrap().physical_name
    )))
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    moves.delete(&mut tx, last, None).await.unwrap();
    items
        .update(&mut tx, nut.id, nut.rev, &named(&[("stock", number("1"))]))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        lab.t
            .count(&format!(
                "SELECT count(*) FROM ws_{}_v.movements WHERE note = 'changed'",
                lab.ws
            ))
            .await,
        200
    );
}

/// The mails put in the queue, as "to | subject | text", in their order.
async fn queued_mails(lab: &Lab) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT concat_ws(' | ', payload->>'to', payload->>'subject', payload->>'text') \
         FROM meta.job WHERE kind = 'mail.send' ORDER BY id",
    )
    .fetch_all(lab.t.db.owner())
    .await
    .unwrap()
}

#[tokio::test]
async fn an_automation_mails_in_the_recipients_language_only_if_its_write_is_saved() {
    let lab = lab().await;
    // Bob reads German.
    lab.t
        .owner_sql("UPDATE meta.usr SET locale = 'de' WHERE email = 'bob@example.org'")
        .await;
    let field = |n: &str| json!({"op": "field", "name": n});
    automation(
        &lab,
        "items",
        "Low stock",
        json!({
            "v": 1,
            "trigger": {"on": "record", "events": ["update"], "fields": ["stock"]},
            "condition": {"op": "lt", "left": field("stock"), "right": {"op": "lit", "type": "number", "value": "5"}},
            "actions": [{"do": "send_mail",
                "to": [{"kind": "role", "role": "viewer"}, {"kind": "role", "role": "editor"},
                       {"kind": "address", "address": "store@example.org"},
                       {"kind": "address", "address": "Store@example.org"}],
                "mail": {"subject": "Low stock: {name}", "text": "{name} has {stock} left.",
                         "other": {"de": {"subject": "Wenig Bestand: {name}", "text": "{name}: noch {stock}."}}}}]
        }),
    )
    .await;
    automation(
        &lab,
        "items",
        "Never below zero",
        json!({
            "v": 1,
            "trigger": {"on": "record", "events": ["update"]},
            "condition": {"op": "lt", "left": field("stock"), "right": {"op": "lit", "type": "number", "value": "0"}},
            "actions": [{"do": "refuse", "message": "Not below zero."}]
        }),
    )
    .await;
    automation(
        &lab,
        "items",
        "Gone",
        json!({
            "v": 1,
            "trigger": {"on": "record", "events": ["delete"]},
            "actions": [{"do": "send_mail", "to": [{"kind": "address", "address": "store@example.org"}],
                         "mail": {"subject": "{name} deleted", "text": "It is gone."}}]
        }),
    )
    .await;

    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let items = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let bolt = items
        .create(
            &mut tx,
            &named(&[("name", text("Bolt")), ("stock", number("10"))]),
        )
        .await
        .unwrap();
    let bolt = items
        .update(
            &mut tx,
            bolt.id,
            bolt.rev,
            &named(&[("stock", number("2.5"))]),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    // Each address once, members in their language, the others in the
    // workspace's; the number as each language writes it.
    assert_eq!(
        queued_mails(&lab).await,
        [
            "bob@example.org | Wenig Bestand: Bolt | Bolt: noch 2,5.",
            "alice@example.org | Low stock: Bolt | Bolt has 2.5 left.",
            "store@example.org | Low stock: Bolt | Bolt has 2.5 left.",
        ]
    );

    // A write that is refused sends nothing.
    let (mut tx, catalog) = lab.session(&lab.alice, lab.ws).await;
    let items = Records::open(&mut tx, &catalog, "items").await.unwrap();
    refused(
        items
            .update(
                &mut tx,
                bolt.id,
                bolt.rev,
                &named(&[("stock", number("-1"))]),
            )
            .await,
        ErrorKind::NotValid,
        "automation.refused",
    );
    // A deletion mails what the record was.
    items.delete(&mut tx, bolt.id, None).await.unwrap();
    tx.commit().await.unwrap();
    let mails = queued_mails(&lab).await;
    assert_eq!(mails.len(), 4, "{mails:?}");
    assert_eq!(mails[3], "store@example.org | Bolt deleted | It is gone.");

    // What cannot be: a PDF of a record that is deleted, a recipient field
    // that holds no address, a placeholder of no field.
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let items = Records::open(&mut tx, &catalog, "items").await.unwrap();
    for (wrong, code) in [
        (
            json!({"do": "send_mail", "to": [{"kind": "field", "field": "name"}],
                   "mail": {"subject": "x", "text": "y"}}),
            "automation.mail_not_valid",
        ),
        (
            json!({"do": "send_mail", "to": [{"kind": "address", "address": "a@example.org"}],
                   "mail": {"subject": "{nothing}", "text": "y"}}),
            "automation.field_unknown",
        ),
        (
            json!({"do": "send_mail", "to": [{"kind": "address", "address": "a@example.org"}],
                   "mail": {"subject": "x", "text": " "}}),
            "mail.text_not_valid",
        ),
        (
            json!({"do": "attach_pdf", "print": "none", "field": "name"}),
            "automation.actions_not_valid",
        ),
    ] {
        let def =
            json!({"v": 1, "trigger": {"on": "record", "events": ["create"]}, "actions": [wrong]});
        let e = items
            .create_automation(
                &mut tx,
                &no50kyear_records::automations::AutomationInput {
                    name: "Wrong".into(),
                    internal_name: String::new(),
                    run_as: no50kyear_core::catalog::RunAs::Writer,
                    def: no50kyear_core::document::validate_for_write(&def).unwrap(),
                },
            )
            .await
            .unwrap_err();
        assert!(e.fields.iter().any(|f| f.code == code), "{code}: {e:?}");
    }
}

// ---------------------------------------------------------------- search by the indexes

/// A search is read by its indexes (`meta.search_ids`) or the plain way,
/// and both find the same records — those the caller's rules let through,
/// never more (PROGRESS Q158 d).
#[tokio::test]
async fn a_search_by_the_indexes_finds_what_the_plain_way_finds_within_the_rules() {
    use no50kyear_core::catalog::Action;
    let lab = lab().await;
    lab.with_more_fields().await;
    let mine = json!({"op": "eq", "left": {"op": "field", "name": "owner"}, "right": {"op": "current_user"}});
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::SetRules {
            table: "items".into(),
            rules: vec![RuleInput {
                action: Action::Read,
                roles: vec!["editor".into(), "viewer".into()],
                condition: Some(mine),
                after_condition: None,
            }],
        },
    )
    .await;
    apply(
        &lab.t,
        &lab.root,
        lab.ws,
        Change::UpdateField {
            table: "items".into(),
            field: "name".into(),
            input: FieldInput {
                required: true,
                searchable: true,
                ..FieldInput::new("Name", FieldType::Text)
            },
        },
    )
    .await;
    no50kyear_ddl::followup::run_pending(&lab.t.db, lab.ws)
        .await
        .unwrap();
    let (mut tx, catalog) = lab.session(&lab.root, lab.ws).await;
    let as_root = Records::open(&mut tx, &catalog, "items").await.unwrap();
    let table = as_root.table().id;
    for (name, owner) in [
        ("Hex bolt M8", lab.alice.user_id),
        ("Hex nut", lab.alice.user_id),
        ("Bolton washer", lab.alice.user_id),
        ("Hex bolt M10", lab.bob.user_id),
        ("100% wool_felt", lab.alice.user_id),
    ] {
        as_root
            .create(
                &mut tx,
                &named(&[("name", text(name)), ("owner", Value::User(owner))]),
            )
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();

    async fn found(lab: &Lab, who: &Principal, text: &str, cap: usize) -> Vec<String> {
        let (mut tx, catalog) = lab.session(who, lab.ws).await;
        let mut records = Records::open(&mut tx, &catalog, "items").await.unwrap();
        records.search(text);
        records.search_cap(cap);
        let page = records
            .page(&mut tx, &PageRequest::default())
            .await
            .unwrap();
        page.records
            .iter()
            .map(|r| match value(&records, r, "name") {
                Value::Text(t) => t.clone(),
                other => format!("{other:?}"),
            })
            .collect()
    }
    for (who, text, expected) in [
        (&lab.alice, "bolt", "Hex bolt M8,Bolton washer"),
        (&lab.alice, "olt", "Hex bolt M8,Bolton washer"),
        (&lab.alice, "hex m8", "Hex bolt M8"),
        (&lab.alice, "100% wool_f", "100% wool_felt"),
        (&lab.alice, "wool%x", ""),
        (&lab.bob, "bolt", "Hex bolt M10"),
        (&lab.root, "hex bolt", "Hex bolt M8,Hex bolt M10"),
    ] {
        let plain = found(&lab, who, text, 0).await.join(",");
        let indexed = found(&lab, who, text, SEARCH_IDS_MAX).await.join(",");
        assert_eq!(plain, expected, "plain: {text}");
        assert_eq!(indexed, expected, "by the indexes: {text}");
    }

    // The function itself answers nobody outside the workspace.
    let mut tx = lab.carol.begin(&lab.t.db).await.unwrap();
    let ids: Vec<i64> = sqlx::query_scalar("SELECT meta.search_ids($1, 'bolt', NULL, 100)")
        .bind(table)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert!(ids.is_empty(), "{ids:?}");
}
