// SPDX-License-Identifier: MIT OR Apache-2.0

//! The migration runner against PostgreSQL.

use no50kyear_catalog::migrate::{self, MIGRATIONS, MigrateError, Migration};
use no50kyear_catalog::testing::TestDb;

fn copy(m: &Migration) -> Migration {
    Migration {
        version: m.version,
        name: m.name,
        sql: m.sql,
    }
}

fn latest() -> i32 {
    MIGRATIONS.last().unwrap().version
}

fn all() -> Vec<i32> {
    MIGRATIONS.iter().map(|m| m.version).collect()
}

/// The release's migrations plus one more, as a later release would have.
fn with(name: &'static str, sql: &'static str) -> Vec<Migration> {
    let mut set: Vec<Migration> = MIGRATIONS.iter().map(copy).collect();
    set.push(Migration {
        version: latest() + 1,
        name,
        sql,
    });
    set
}

fn with_probe() -> Vec<Migration> {
    with(
        "probe",
        "CREATE TABLE meta.probe (id int PRIMARY KEY); INSERT INTO meta.probe VALUES (1);",
    )
}

async fn status(t: &TestDb, set: &[Migration]) -> Result<migrate::Status, MigrateError> {
    let mut conn = t.db.app.acquire().await.unwrap();
    migrate::status(&mut conn, set).await
}

#[tokio::test]
async fn an_empty_database_has_everything_pending_and_migrates_once() {
    let t = TestDb::empty().await;
    let before = status(&t, MIGRATIONS).await.unwrap();
    assert!(before.applied.is_empty() && !before.up_to_date());
    assert_eq!(before.pending, all());

    assert_eq!(migrate::run(t.db.owner(), MIGRATIONS).await.unwrap(), all());
    let after = status(&t, MIGRATIONS).await.unwrap();
    assert!(after.up_to_date());
    assert_eq!(after.applied, all());

    // A second run finds nothing to do.
    assert_eq!(
        migrate::run(t.db.owner(), MIGRATIONS).await.unwrap(),
        Vec::<i32>::new()
    );
    let tables: i64 =
        sqlx::query_scalar("SELECT count(*) FROM pg_tables WHERE schemaname = 'meta'")
            .fetch_one(t.db.owner())
            .await
            .unwrap();
    assert_eq!(
        tables, 59,
        "catalog v1 has 26 tables, migrations 8 and 14 add one each, 15 three, 18 three, 34 two, 35 one, 37 two, 39 two, 40 one, 41 three, 44 one; later migrations add, they do not remove"
    );
}

#[tokio::test]
async fn a_later_migration_is_applied_on_top() {
    let t = TestDb::migrated().await;
    let set = with_probe();
    assert_eq!(status(&t, &set).await.unwrap().pending, [latest() + 1]);
    assert_eq!(
        migrate::run(t.db.owner(), &set).await.unwrap(),
        [latest() + 1]
    );
    assert!(status(&t, &set).await.unwrap().up_to_date());
    let probe: i32 = sqlx::query_scalar("SELECT id FROM meta.probe")
        .fetch_one(t.db.owner())
        .await
        .unwrap();
    assert_eq!(probe, 1);
}

#[tokio::test]
async fn processes_that_start_together_apply_each_migration_once() {
    let t = TestDb::empty().await;
    let runs: Vec<_> = (0..4)
        .map(|_| {
            let owner = t.db.owner().clone();
            tokio::spawn(async move { migrate::run(&owner, &with_probe()).await })
        })
        .collect();
    let mut applied: Vec<i32> = Vec::new();
    for run in runs {
        applied.extend(run.await.unwrap().unwrap());
    }
    applied.sort();
    let mut expect = all();
    expect.push(latest() + 1);
    assert_eq!(applied, expect);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM meta.schema_migration")
        .fetch_one(t.db.owner())
        .await
        .unwrap();
    assert_eq!(rows, i64::from(latest()) + 1);
}

#[tokio::test]
async fn a_failing_migration_leaves_nothing_behind_and_can_be_retried() {
    let t = TestDb::migrated().await;
    let broken = with("broken", "CREATE TABLE meta.half (id int); SELECT 1 / 0;");
    let err = migrate::run(t.db.owner(), &broken).await.unwrap_err();
    assert!(
        matches!(err, MigrateError::Failed { name: "broken", .. }),
        "{err}"
    );
    assert!(err.to_string().contains("division by zero"), "{err}");
    let half: bool = sqlx::query_scalar("SELECT to_regclass('meta.half') IS NOT NULL")
        .fetch_one(t.db.owner())
        .await
        .unwrap();
    assert!(!half, "the failed migration must be rolled back");
    let set = with_probe();
    assert_eq!(status(&t, &set).await.unwrap().pending, [latest() + 1]);
    // The lock is released: the corrected migration goes through.
    assert_eq!(
        migrate::run(t.db.owner(), &set).await.unwrap(),
        [latest() + 1]
    );
}

#[tokio::test]
async fn a_database_from_a_newer_release_is_refused() {
    let t = TestDb::migrated().await;
    migrate::run(t.db.owner(), &with_probe()).await.unwrap();
    let err = status(&t, MIGRATIONS).await.unwrap_err();
    assert!(
        matches!(err, MigrateError::Newer { database, known } if database == latest() + 1 && known == latest()),
        "{err}"
    );
    assert!(matches!(
        migrate::run(t.db.owner(), MIGRATIONS).await.unwrap_err(),
        MigrateError::Newer { .. }
    ));
}

#[tokio::test]
async fn a_migration_that_differs_from_the_applied_one_is_noticed() {
    let t = TestDb::migrated().await;
    let edited = format!("{}\n-- edited after release", MIGRATIONS[0].sql);
    let mut set: Vec<Migration> = MIGRATIONS.iter().map(copy).collect();
    set[0].sql = Box::leak(edited.into_boxed_str());
    let err = status(&t, &set).await.unwrap_err();
    assert!(matches!(err, MigrateError::Changed { version: 1 }), "{err}");
}

#[tokio::test]
async fn the_app_role_can_read_the_state_and_cannot_migrate() {
    let t = TestDb::empty().await;
    assert_eq!(status(&t, MIGRATIONS).await.unwrap().pending, all());
    let err = migrate::run(&t.db.app, MIGRATIONS).await.unwrap_err();
    assert!(err.to_string().contains("permission denied"), "{err}");
    assert_eq!(status(&t, MIGRATIONS).await.unwrap().pending, all());
}
