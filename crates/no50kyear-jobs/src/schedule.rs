// SPDX-License-Identifier: MIT OR Apache-2.0

//! Cron-style schedule entries (`meta.job_schedule`): when one is due, a job
//! is enqueued and the entry moves to its next time.

use chrono::{DateTime, Utc};
use croner::Cron;
use sqlx::{PgPool, Row};
use std::str::FromStr;
use std::time::Duration;
use tokio::sync::watch;

/// The next time after `after` at which a five-field cron expression matches
/// in a time zone, as an instant.
pub fn next_run(
    cron: &str,
    time_zone: &str,
    after: DateTime<Utc>,
) -> Result<DateTime<Utc>, String> {
    let zone: chrono_tz::Tz = time_zone
        .parse()
        .map_err(|_| format!("unknown time zone \"{time_zone}\""))?;
    if cron.split_whitespace().count() != 5 {
        return Err(format!(
            "\"{cron}\" is not a cron expression with five fields (minute hour day month weekday)"
        ));
    }
    let parsed =
        Cron::from_str(cron).map_err(|e| format!("\"{cron}\" is not a cron expression: {e}"))?;
    let next = parsed
        .find_next_occurrence(&after.with_timezone(&zone), false)
        .map_err(|e| format!("\"{cron}\" never matches: {e}"))?;
    Ok(next.with_timezone(&Utc))
}

/// Looks at the entries that are due and enqueues their jobs. Returns how many
/// jobs it enqueued. Safe to run from several processes: an entry is locked
/// while it is handled, and the job carries the scheduled time as idempotency key.
///
/// After downtime an entry runs once, not once per missed time.
pub async fn tick(owner: &PgPool) -> Result<usize, sqlx::Error> {
    let mut tx = owner.begin().await?;
    let due = sqlx::query(
        "SELECT id, workspace_id, kind, payload, cron, time_zone, next_run_at, created_by, now() AS now \
         FROM meta.job_schedule WHERE enabled AND (next_run_at IS NULL OR next_run_at <= now()) \
         ORDER BY id FOR UPDATE SKIP LOCKED",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut enqueued = 0;
    for row in due {
        let id: i64 = row.get("id");
        let now: DateTime<Utc> = row.get("now");
        let planned: Option<DateTime<Utc>> = row.get("next_run_at");
        let next = match next_run(row.get("cron"), row.get("time_zone"), now) {
            Ok(next) => next,
            Err(problem) => {
                // An entry nobody can run must not be looked at every tick.
                tracing::error!(schedule = id, problem, "schedule disabled");
                sqlx::query("UPDATE meta.job_schedule SET enabled = false WHERE id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                continue;
            }
        };
        // A new entry has no planned time yet: it only gets one.
        if let Some(planned) = planned {
            let inserted = sqlx::query(
                "INSERT INTO meta.job (workspace_id, kind, payload, idempotency_key, created_by) \
                 VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (workspace_id, kind, idempotency_key) WHERE idempotency_key IS NOT NULL DO NOTHING",
            )
            .bind(row.get::<Option<i64>, _>("workspace_id"))
            .bind(row.get::<String, _>("kind"))
            .bind(row.get::<serde_json::Value, _>("payload"))
            .bind(format!("schedule:{id}:{}", planned.timestamp()))
            .bind(row.get::<Option<uuid::Uuid>, _>("created_by"))
            .execute(&mut *tx)
            .await?;
            enqueued += inserted.rows_affected() as usize;
        }
        sqlx::query("UPDATE meta.job_schedule SET next_run_at = $2, last_run_at = CASE WHEN $3 THEN now() ELSE last_run_at END WHERE id = $1")
            .bind(id)
            .bind(next)
            .bind(planned.is_some())
            .execute(&mut *tx)
            .await?;
    }
    if enqueued > 0 {
        sqlx::query("SELECT pg_notify($1, '')")
            .bind(crate::CHANNEL)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(enqueued)
}

/// Runs [`tick`] until `stop` becomes true.
pub async fn run(owner: PgPool, every: Duration, mut stop: watch::Receiver<bool>) {
    while !*stop.borrow() {
        if let Err(e) = tick(&owner).await {
            tracing::warn!(error = %e, "scheduler");
        }
        tokio::select! {
            _ = stop.changed() => {}
            _ = tokio::time::sleep(every) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn next(cron: &str, zone: &str, after: &str) -> String {
        next_run(cron, zone, at(after))
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    }

    #[test]
    fn every_minute_is_the_next_full_minute() {
        assert_eq!(
            next("* * * * *", "UTC", "2026-11-21T10:00:30Z"),
            "2026-11-21T10:01:00Z"
        );
        assert_eq!(
            next("* * * * *", "UTC", "2026-11-21T10:01:00Z"),
            "2026-11-21T10:02:00Z"
        );
    }

    #[test]
    fn a_daily_time_is_in_the_zone_of_the_entry() {
        // 09:00 in Berlin is 08:00 UTC in winter and 07:00 UTC in summer.
        assert_eq!(
            next("0 9 * * *", "Europe/Berlin", "2026-11-21T10:00:00Z"),
            "2026-11-22T08:00:00Z"
        );
        assert_eq!(
            next("0 9 * * *", "Europe/Berlin", "2026-07-01T10:00:00Z"),
            "2026-07-02T07:00:00Z"
        );
        assert_eq!(
            next("0 9 * * *", "UTC", "2026-07-01T10:00:00Z"),
            "2026-07-02T09:00:00Z"
        );
    }

    #[test]
    fn the_change_to_summer_time_moves_the_instant() {
        // Clocks go forward on 2026-03-29 at 02:00 in Berlin.
        assert_eq!(
            next("0 9 * * *", "Europe/Berlin", "2026-03-28T08:00:00Z"),
            "2026-03-29T07:00:00Z"
        );
        assert_eq!(
            next("0 9 * * *", "Europe/Berlin", "2026-03-27T08:00:00Z"),
            "2026-03-28T08:00:00Z"
        );
    }

    #[test]
    fn weekdays_and_month_days_work() {
        // 2026-11-21 is a Saturday.
        assert_eq!(
            next("30 6 * * 1", "UTC", "2026-11-21T10:00:00Z"),
            "2026-11-23T06:30:00Z"
        );
        assert_eq!(
            next("0 0 1 * *", "UTC", "2026-11-21T10:00:00Z"),
            "2026-12-01T00:00:00Z"
        );
    }

    #[test]
    fn what_cannot_be_scheduled_is_refused_with_a_reason() {
        let err = |cron, zone| {
            next_run(
                cron,
                zone,
                Utc.with_ymd_and_hms(2026, 11, 21, 10, 0, 0).unwrap(),
            )
            .unwrap_err()
        };
        assert_eq!(
            err("* * * * *", "Mars/Olympus"),
            "unknown time zone \"Mars/Olympus\""
        );
        assert!(err("every day", "UTC").contains("five fields"));
        assert!(
            err("* * * * * *", "UTC").contains("five fields"),
            "seconds are not offered"
        );
        assert!(err("61 * * * *", "UTC").contains("is not a cron expression"));
    }
}
