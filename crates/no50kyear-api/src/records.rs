// SPDX-License-Identifier: MIT OR Apache-2.0

//! The records of a table over the API. Values travel in their canonical
//! JSON form (ADR 3): text as strings, exact numbers as decimal strings,
//! booleans, ISO dates and times, instants in UTC; an option, a user, a
//! linked record and a file are their ids (the schema of the table names
//! the options).

use axum::body::Bytes;
use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, SecondsFormat};
use no50kyear_core::catalog::FieldType;
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use no50kyear_core::i18n::Locale;
use no50kyear_core::value::Value;
use no50kyear_records::history::{Op, Scope, workspace_history};
use no50kyear_records::import::{Mode, Parsed, Plan, Report, read};
use no50kyear_records::{PageRequest, Record, Records};
use serde::Deserialize;
use serde_json::{Map, Value as Json, json};

use crate::{ApiError, Caller};

type Answer = Result<Response, ApiError>;
type TablePath = Path<(String, String, String)>;

/// Most records one request lists, creates or changes.
const LIMIT_MAX: u32 = 500;
const BATCH_MAX: usize = 500;

/// A record as the API shows it: the fields the key may read.
pub(crate) fn shown(records: &Records, record: &Record, only: Option<&[String]>) -> Json {
    let mut fields = Map::new();
    for field in records.readable() {
        if only.is_some_and(|names| !names.contains(&field.internal_name)) {
            continue;
        }
        fields.insert(
            field.internal_name.clone(),
            record.value(field.id).to_json(),
        );
    }
    json!({
        "id": record.id,
        "rev": record.rev,
        "created_at": record.created_at.to_rfc3339_opts(SecondsFormat::Micros, true),
        "updated_at": record.updated_at.to_rfc3339_opts(SecondsFormat::Micros, true),
        "fields": fields,
    })
}

/// The fields of a request body as values of their types.
pub(crate) fn values(
    records: &Records,
    given: Option<&Json>,
) -> Result<Vec<(String, Value)>, Error> {
    let Some(object) = given.and_then(Json::as_object) else {
        return Err(Error::new(ErrorKind::BadRequest, "api.fields_needed"));
    };
    let mut values = Vec::new();
    let mut problems = Vec::new();
    for (name, json) in object {
        match records.table().field(name) {
            // A name the table does not have is told like one the key may
            // not write: the service says so.
            None => values.push((name.clone(), Value::Null)),
            Some(field) => match Value::from_json(field.ty, json) {
                Ok(value) => values.push((name.clone(), value)),
                Err(code) => problems.push(FieldError::refused(name.clone(), code)),
            },
        }
    }
    if problems.is_empty() {
        Ok(values)
    } else {
        Err(Error::not_valid(problems))
    }
}

/// The tests of `where`: each field equal to its value, or empty for
/// `null`, as expressions of the AST — the same the simple filter makes.
pub(crate) fn equal_to(records: &Records, text: &str) -> Result<Vec<Json>, Error> {
    use no50kyear_query::{Filter, Test};
    let bad = || Error::new(ErrorKind::BadRequest, "request.not_valid");
    let given: Json = serde_json::from_str(text).map_err(|_| bad())?;
    let object = given
        .as_object()
        .filter(|o| !o.is_empty())
        .ok_or_else(bad)?;
    let readable = records.readable();
    let mut tests = Vec::new();
    let mut problems = Vec::new();
    for (name, json) in object {
        let Some(field) = readable.iter().find(|f| &f.internal_name == name) else {
            problems.push(FieldError::new(name.clone(), "api.field_unknown"));
            continue;
        };
        let test = if json.is_null() {
            Test::IsEmpty
        } else {
            Test::Eq
        };
        if !test.fits(field.ty) {
            problems.push(FieldError::new(name.clone(), "api.where_not_supported"));
            continue;
        }
        match Value::from_json(field.ty, json) {
            Ok(value) => tests.push(
                Filter {
                    field,
                    test,
                    value,
                    ci: false,
                }
                .to_ast(),
            ),
            Err(code) => problems.push(FieldError::refused(name.clone(), code)),
        }
    }
    if problems.is_empty() {
        Ok(tests)
    } else {
        Err(Error::not_valid(problems))
    }
}

pub(crate) async fn open<'c>(
    caller: &mut Caller,
    catalog: &'c no50kyear_core::catalog::WorkspaceCatalog,
    app: &str,
    table: &str,
) -> Result<Records<'c>, Error> {
    caller.table(app, table)?;
    Records::open(&mut caller.tx, catalog, table).await
}

pub(crate) fn record_id(text: &str) -> Result<i64, Error> {
    text.parse()
        .map_err(|_| Error::new(ErrorKind::NotFound, "record.not_found").param("record", text))
}

#[derive(Deserialize, Default)]
pub struct Listed {
    /// Internal names with commas between them; all readable fields without.
    #[serde(default)]
    fields: Option<String>,
    /// An expression of the AST v1: JSON, or JSON as base64url.
    #[serde(default)]
    filter: Option<String>,
    /// Internal names with commas between them, `-` in front for descending.
    #[serde(default)]
    sort: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
    /// `next` of the page before.
    #[serde(default)]
    after: Option<String>,
    /// Fields equal to values: a JSON object of internal names and values
    /// in their JSON form, `null` for empty; all of them must hold.
    #[serde(default, rename = "where")]
    equal: Option<String>,
    /// Words to search for.
    #[serde(default)]
    q: Option<String>,
    /// Records to leave out before the page (release 1.3), at most
    /// `OFFSET_MAX`; not together with `after`.
    #[serde(default)]
    offset: Option<String>,
}

/// The most records an `offset` leaves out: they are read to be left out.
pub const OFFSET_MAX: u32 = 10_000;

pub async fn list(
    mut caller: Caller,
    Path((_, app, table)): TablePath,
    Query(listed): Query<Listed>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let done = async {
        let mut records = open(&mut caller, &catalog, &app, &table).await?;
        let offset = match listed.offset.as_deref().filter(|o| !o.is_empty()) {
            None => 0,
            Some(text) => text
                .parse::<u32>()
                .ok()
                .filter(|o| *o <= OFFSET_MAX && listed.after.as_deref().is_none_or(str::is_empty))
                .ok_or_else(|| {
                    Error::new(ErrorKind::BadRequest, "api.offset_not_valid")
                        .param("max", OFFSET_MAX)
                })?,
        };
        let filter = match listed.filter.as_deref().filter(|f| !f.is_empty()) {
            None => None,
            Some(text) => {
                let plain = if text.trim_start().starts_with('{') {
                    text.as_bytes().to_vec()
                } else {
                    URL_SAFE_NO_PAD
                        .decode(text)
                        .map_err(|_| Error::new(ErrorKind::BadRequest, "request.not_valid"))?
                };
                Some(serde_json::from_slice::<Json>(&plain).map_err(|_| Error::new(ErrorKind::BadRequest, "request.not_valid"))?)
            }
        };
        let filter = match listed.equal.as_deref().filter(|w| !w.trim().is_empty()) {
            None => filter,
            Some(text) => {
                let tests = equal_to(&records, text)?;
                Some(match filter {
                    None if tests.len() == 1 => tests.into_iter().next().unwrap_or(Json::Null),
                    None => json!({ "op": "and", "args": tests }),
                    Some(filter) => {
                        let mut args = vec![filter];
                        args.extend(tests);
                        json!({ "op": "and", "args": args })
                    }
                })
            }
        };
        let mut keys = listed
            .sort
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(|key| match key.strip_prefix('-') {
                Some(name) => (name.to_string(), true),
                None => (key.to_string(), false),
            });
        let first = keys.next();
        let request = PageRequest {
            descending: first.as_ref().is_some_and(|(_, descending)| *descending),
            sort: first.map(|(name, _)| name),
            then: keys.collect(),
            filter,
            after: listed.after.clone().filter(|a| !a.is_empty()),
            limit: listed.limit.unwrap_or(50).clamp(1, LIMIT_MAX),
        };
        records.search(listed.q.as_deref().unwrap_or(""));
        let only: Option<Vec<String>> = listed
            .fields
            .as_deref()
            .map(|names| names.split(',').map(|n| n.trim().to_string()).collect());
        let page = if offset == 0 {
            records.page(&mut caller.tx, &request).await?
        } else {
            match records.skip(&mut caller.tx, &request, offset).await? {
                Some(after) => {
                    records
                        .page(&mut caller.tx, &PageRequest { after, ..request })
                        .await?
                }
                None => no50kyear_records::Page {
                    records: Vec::new(),
                    next: None,
                },
            }
        };
        Ok(json!({
            "records": page.records.iter().map(|r| shown(&records, r, only.as_deref())).collect::<Vec<_>>(),
            "next": page.next,
        }))
    }
    .await;
    done.map(|body| axum::Json(body).into_response())
        .map_err(|e| caller.fail(e))
}

pub async fn one(
    mut caller: Caller,
    Path((_, app, table, record)): Path<(String, String, String, String)>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let done = async {
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let record = records.get(&mut caller.tx, record_id(&record)?).await?;
        Ok(shown(&records, &record, None))
    }
    .await;
    done.map(|body| axum::Json(body).into_response())
        .map_err(|e| caller.fail(e))
}

/// Creates one record (`{"fields": {…}}`) or several (`{"records":
/// [{"fields": {…}}, …]}`): all of them or none.
pub async fn create(
    mut caller: Caller,
    Path((_, app, table)): TablePath,
    axum::Json(body): axum::Json<Json>,
) -> Answer {
    let catalog = caller.catalog.clone();
    // The transaction is used up by its commit; what an error needs is kept.
    let (locale, request_id) = (caller.locale, caller.request_id.clone());
    let done = async {
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let many = body.get("records").and_then(Json::as_array);
        let inputs: Vec<&Json> = match many {
            Some(list) => list.iter().collect(),
            None => vec![&body],
        };
        if inputs.is_empty() || inputs.len() > BATCH_MAX {
            return Err(Error::new(ErrorKind::BadRequest, "api.batch_size"));
        }
        let mut made = Vec::new();
        for (at, input) in inputs.iter().enumerate() {
            let created = match values(&records, input.get("fields")) {
                Ok(values) => records.create(&mut caller.tx, &values).await,
                Err(e) => Err(e),
            };
            // Which of several it was that failed.
            made.push(created.map_err(|e| e.param("row", at + 1))?);
        }
        caller.tx.commit().await.map_err(Error::internal)?;
        Ok(match many {
            Some(_) => json!({ "records": made.iter().map(|r| shown(&records, r, None)).collect::<Vec<_>>() }),
            None => shown(&records, &made[0], None),
        })
    }
    .await;
    match done {
        Ok(body) => Ok((StatusCode::CREATED, axum::Json(body)).into_response()),
        Err(e) => Err(ApiError(e, locale, request_id)),
    }
}

/// The revision a change is made against: `_expected.rev`, or with
/// `override` the one the record has now — the last writer wins.
async fn revision(
    records: &Records<'_>,
    tx: &mut sqlx::PgConnection,
    id: i64,
    input: &Json,
    overriding: bool,
) -> Result<i64, Error> {
    if let Some(rev) = input.pointer("/_expected/rev").and_then(Json::as_i64) {
        return Ok(rev);
    }
    if overriding || input.get("override").and_then(Json::as_bool) == Some(true) {
        return Ok(records.get(tx, id).await?.rev);
    }
    Err(Error::new(ErrorKind::BadRequest, "api.rev_needed"))
}

#[derive(Deserialize, Default)]
pub struct Overriding {
    #[serde(default, rename = "override")]
    overriding: Option<String>,
    #[serde(default)]
    rev: Option<i64>,
}

impl Overriding {
    fn set(&self) -> bool {
        matches!(self.overriding.as_deref(), Some("true" | "1"))
    }
}

pub async fn change(
    mut caller: Caller,
    Path((_, app, table, record)): Path<(String, String, String, String)>,
    Query(query): Query<Overriding>,
    axum::Json(body): axum::Json<Json>,
) -> Answer {
    let catalog = caller.catalog.clone();
    // The transaction is used up by its commit; what an error needs is kept.
    let (locale, request_id) = (caller.locale, caller.request_id.clone());
    let done = async {
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let id = record_id(&record)?;
        let changes = values(&records, body.get("fields"))?;
        let rev = revision(&records, &mut caller.tx, id, &body, query.set()).await?;
        let changed = records.update(&mut caller.tx, id, rev, &changes).await?;
        caller.tx.commit().await.map_err(Error::internal)?;
        Ok(shown(&records, &changed, None))
    }
    .await;
    match done {
        Ok(body) => Ok(axum::Json(body).into_response()),
        Err(e) => Err(ApiError(e, locale, request_id)),
    }
}

/// Changes several records (`{"records": [{"id", "fields", "_expected"}],
/// "override"}`): all of them or none.
pub async fn change_many(
    mut caller: Caller,
    Path((_, app, table)): TablePath,
    axum::Json(body): axum::Json<Json>,
) -> Answer {
    let catalog = caller.catalog.clone();
    // The transaction is used up by its commit; what an error needs is kept.
    let (locale, request_id) = (caller.locale, caller.request_id.clone());
    let done = async {
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let inputs = body
            .get("records")
            .and_then(Json::as_array)
            .filter(|list| !list.is_empty() && list.len() <= BATCH_MAX)
            .ok_or_else(|| Error::new(ErrorKind::BadRequest, "api.batch_size"))?;
        let overriding = body.get("override").and_then(Json::as_bool) == Some(true);
        let mut changed = Vec::new();
        for (at, input) in inputs.iter().enumerate() {
            let one = async {
                let id = input
                    .get("id")
                    .and_then(Json::as_i64)
                    .ok_or_else(|| Error::new(ErrorKind::BadRequest, "api.id_needed"))?;
                let changes = values(&records, input.get("fields"))?;
                let rev = revision(&records, &mut caller.tx, id, input, overriding).await?;
                records.update(&mut caller.tx, id, rev, &changes).await
            }
            .await;
            changed.push(one.map_err(|e| e.param("row", at + 1))?);
        }
        caller.tx.commit().await.map_err(Error::internal)?;
        Ok(json!({ "records": changed.iter().map(|r| shown(&records, r, None)).collect::<Vec<_>>() }))
    }
    .await;
    match done {
        Ok(body) => Ok(axum::Json(body).into_response()),
        Err(e) => Err(ApiError(e, locale, request_id)),
    }
}

pub async fn delete(
    mut caller: Caller,
    Path((_, app, table, record)): Path<(String, String, String, String)>,
    Query(query): Query<Overriding>,
) -> Answer {
    let catalog = caller.catalog.clone();
    // The transaction is used up by its commit; what an error needs is kept.
    let (locale, request_id) = (caller.locale, caller.request_id.clone());
    let done = async {
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let id = record_id(&record)?;
        if query.rev.is_none() && !query.set() {
            return Err(Error::new(ErrorKind::BadRequest, "api.rev_needed"));
        }
        records.delete(&mut caller.tx, id, query.rev).await?;
        caller.tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => Ok(StatusCode::NO_CONTENT.into_response()),
        Err(e) => Err(ApiError(e, locale, request_id)),
    }
}

/// Brings a deleted record back as a new record (release 1.2): 201 with
/// the new record.
pub async fn restore_deleted(
    mut caller: Caller,
    Path((_, app, table, record)): Path<(String, String, String, String)>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let (locale, request_id) = (caller.locale, caller.request_id.clone());
    let done = async {
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let id = record_id(&record)?;
        let made = records.restore_deleted(&mut caller.tx, id).await?;
        let shown = shown(&records, &made, None);
        caller.tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(shown)
    }
    .await;
    match done {
        Ok(shown) => Ok((StatusCode::CREATED, axum::Json(shown)).into_response()),
        Err(e) => Err(ApiError(e, locale, request_id)),
    }
}

/// What an import did, as an answer: 200 if it was applied, 422 with the
/// rejected rows if it was not. In a file the header is row 1, so its
/// records start at 2 (the import counts so); the records of a request
/// (`from_file` false) count from 1 (PROGRESS Q162 b).
fn imported(caller: &Caller, report: &Report, from_file: bool) -> Response {
    let rejected: Vec<Json> = report
        .rejected
        .iter()
        .take(100)
        .map(|r| {
            let ApiError(error, locale, _) = caller.fail(r.error.clone());
            let text = |key: String, params: &[(&'static str, String)]| {
                no50kyear_core::i18n::message(locale, &key, params)
            };
            json!({
                "row": if from_file { r.row } else { r.row - 1 },
                "code": error.code,
                "message": text(error.message_key(), &error.params),
                "fields": error.fields.iter().map(|f| json!({
                    "field": f.field, "code": f.code, "message": text(f.message_key(), &f.params),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let body = json!({
        "applied": report.applied,
        "created": report.created,
        "changed": report.changed,
        "unchanged": report.unchanged,
        "rejected": rejected,
    });
    let status = if report.applied {
        StatusCode::OK
    } else {
        StatusCode::UNPROCESSABLE_ENTITY
    };
    (status, axum::Json(body)).into_response()
}

/// Creates or changes records by a unique field (`{"key": "code",
/// "records": [{"fields": {…}}]}`): a record whose key is there is
/// changed, another is made. All of them or none.
pub async fn upsert(
    mut caller: Caller,
    Path((_, app, table)): TablePath,
    axum::Json(body): axum::Json<Json>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let done = async {
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let key = body
            .get("key")
            .and_then(Json::as_str)
            .ok_or_else(|| Error::new(ErrorKind::BadRequest, "api.key_field_needed"))?;
        let inputs = body
            .get("records")
            .and_then(Json::as_array)
            .filter(|list| !list.is_empty() && list.len() <= BATCH_MAX)
            .ok_or_else(|| Error::new(ErrorKind::BadRequest, "api.batch_size"))?;
        // The same path as a file: rows of text under the names of the fields.
        let mut header: Vec<String> = Vec::new();
        for input in inputs {
            let fields = input
                .get("fields")
                .and_then(Json::as_object)
                .ok_or_else(|| Error::new(ErrorKind::BadRequest, "api.fields_needed"))?;
            for name in fields.keys() {
                if !header.contains(name) {
                    header.push(name.clone());
                }
            }
        }
        // A value in the JSON form of `POST …/records` (an option's or a
        // record's id as a number, a list of them, a user's id) is written
        // as the text the import reads (`#3`); a string stays as it is, so a
        // label still works (PROGRESS Q162 b).
        let zone = caller.zone();
        let types: std::collections::HashMap<&str, FieldType> = catalog
            .table(&table)
            .map(|t| {
                t.active_fields()
                    .map(|f| (f.internal_name.as_str(), f.ty))
                    .collect()
            })
            .unwrap_or_default();
        let as_text = |name: &str, json: &Json| -> String {
            let by_id = matches!(
                types.get(name),
                Some(
                    FieldType::Choice
                        | FieldType::MultiChoice
                        | FieldType::LinkOne
                        | FieldType::LinkMany
                        | FieldType::DynamicChoice
                        | FieldType::DynamicMultiChoice
                        | FieldType::User
                        | FieldType::File
                        | FieldType::Files
                        | FieldType::Signature
                )
            );
            match json {
                Json::String(s) => s.clone(),
                other if by_id => types
                    .get(name)
                    .and_then(|ty| Value::from_json(*ty, other).ok())
                    .map_or_else(|| other.to_string(), |v| v.to_text(Locale::En, zone)),
                other => other.to_string(),
            }
        };
        let rows = inputs
            .iter()
            .map(|input| {
                header
                    .iter()
                    .map(|name| {
                        match input.pointer(&format!(
                            "/fields/{}",
                            name.replace('~', "~0").replace('/', "~1")
                        )) {
                            None | Some(Json::Null) => String::new(),
                            Some(json) => as_text(name, json),
                        }
                    })
                    .collect()
            })
            .collect();
        let plan = Plan {
            mapping: header.iter().cloned().map(Some).collect(),
            mode: Mode::Upsert,
            key: Some(key.to_string()),
            // Canonical values: a point in numbers, ISO dates.
            style: Locale::En,
            // The REST API always runs a table's automations.
            automations: true,
        };
        let parsed = Parsed { header, rows };
        let report = records
            .import(&mut caller.tx, &parsed, &plan, true, false, zone)
            .await?;
        Ok(report)
    }
    .await;
    match done {
        Ok(report) => {
            if report.applied {
                if let Err(e) = caller.tx.commit().await {
                    return Err(ApiError(
                        Error::internal(e),
                        caller.locale,
                        caller.request_id,
                    ));
                }
                return Ok(imported_after(&report));
            }
            Ok(imported(&caller, &report, false))
        }
        Err(e) => Err(ApiError(e, caller.locale, caller.request_id)),
    }
}

/// The answer of an import that was applied (the caller is used up by the commit).
fn imported_after(report: &Report) -> Response {
    axum::Json(json!({
        "applied": true,
        "created": report.created,
        "changed": report.changed,
        "unchanged": report.unchanged,
        "rejected": [],
    }))
    .into_response()
}

#[derive(Deserialize, Default)]
pub struct Importing {
    /// `append` (the default), `update` or `upsert`.
    #[serde(default)]
    mode: Option<String>,
    /// `id` or a unique field, for update and upsert.
    #[serde(default)]
    key: Option<String>,
    /// `en` (the default) or `de`: how numbers and dates are written.
    #[serde(default)]
    style: Option<String>,
    /// `1`: nothing is written, the answer says what would happen.
    #[serde(default)]
    dry_run: Option<String>,
    /// `1`: the rows that can be imported are, the others are reported.
    #[serde(default)]
    skip_rejected: Option<String>,
}

/// Imports a CSV file sent as the body. Its columns go into the fields of
/// their names (labels or internal names); `id` is the record number.
pub async fn import_csv(
    mut caller: Caller,
    Path((_, app, table)): TablePath,
    Query(importing): Query<Importing>,
    body: Bytes,
) -> Answer {
    let catalog = caller.catalog.clone();
    let on = |flag: &Option<String>| matches!(flag.as_deref(), Some("1" | "true"));
    let dry = on(&importing.dry_run);
    let done = async {
        let records = open(&mut caller, &catalog, &app, &table).await?;
        let parsed = read(body.to_vec(), "body.csv".into()).await?;
        let importable = records.importable();
        let mapping = parsed
            .header
            .iter()
            .map(|head| {
                let head = head.to_lowercase();
                if head == "id" {
                    return Some("id".to_string());
                }
                importable
                    .iter()
                    .find(|f| f.name.to_lowercase() == head || f.internal_name == head)
                    .map(|f| f.internal_name.clone())
            })
            .collect();
        let plan = Plan {
            mapping,
            mode: match importing.mode.as_deref() {
                None | Some("") => Mode::Append,
                Some(name) => Mode::parse(name)
                    .ok_or_else(|| Error::new(ErrorKind::BadRequest, "request.not_valid"))?,
            },
            key: importing.key.clone().filter(|k| !k.is_empty()),
            style: match importing.style.as_deref() {
                None | Some("") => Locale::En,
                Some(code) => Locale::from_code(code)
                    .ok_or_else(|| Error::new(ErrorKind::BadRequest, "request.not_valid"))?,
            },
            automations: true,
        };
        let zone = caller.zone();
        records
            .import(
                &mut caller.tx,
                &parsed,
                &plan,
                !dry,
                on(&importing.skip_rejected),
                zone,
            )
            .await
    }
    .await;
    match done {
        Ok(report) if report.applied => {
            let answer = imported(&caller, &report, true);
            match caller.tx.commit().await {
                Ok(()) => Ok(answer),
                Err(e) => Err(ApiError(
                    Error::internal(e),
                    caller.locale,
                    caller.request_id,
                )),
            }
        }
        // A dry run that found nothing wrong is an answer, not a refusal.
        Ok(report) if dry => {
            let mut answer = imported(&caller, &report, true);
            if report.rejected.is_empty() {
                *answer.status_mut() = StatusCode::OK;
            }
            Ok(answer)
        }
        Ok(report) => Ok(imported(&caller, &report, true)),
        Err(e) => Err(ApiError(e, caller.locale, caller.request_id)),
    }
}

#[derive(Deserialize, Default)]
pub struct Since {
    /// A moment (RFC 3339): what happened from then on.
    #[serde(default)]
    since: Option<String>,
    #[serde(default)]
    after: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

/// What happened to the records of a table, newest first: created,
/// changed (each field from what to what) and — for a key that
/// administers the workspace — deleted.
pub async fn changes(
    mut caller: Caller,
    Path((_, app, table)): TablePath,
    Query(since): Query<Since>,
) -> Answer {
    let catalog = caller.catalog.clone();
    let done = async {
        let found = caller.table(&app, &table)?.clone();
        let from = match since.since.as_deref().filter(|s| !s.is_empty()) {
            None => None,
            Some(text) => Some(
                DateTime::parse_from_rfc3339(text)
                    .map_err(|_| Error::new(ErrorKind::BadRequest, "request.not_valid"))?
                    .to_utc(),
            ),
        };
        let scope = Scope {
            table: Some(found.internal_name.clone()),
            from,
            after: since.after.clone().filter(|a| !a.is_empty()),
            ..Scope::default()
        };
        let zone = caller.zone();
        let read = workspace_history(
            &mut caller.tx,
            &catalog,
            &scope,
            since.limit.unwrap_or(100),
            caller.locale,
            zone,
        )
        .await?;
        let changes: Vec<Json> = read
            .changes
            .iter()
            .map(|change| {
                let mut fields = Map::new();
                for f in &change.entry.fields {
                    let Some(field) = found.fields.iter().find(|x| x.id == f.field_id) else {
                        continue;
                    };
                    let value = match change.entry.op {
                        Op::Created => f.new.to_json(),
                        Op::Deleted => f.old.to_json(),
                        Op::Changed => json!([f.old.to_json(), f.new.to_json()]),
                    };
                    fields.insert(field.internal_name.clone(), value);
                }
                json!({
                    "seq": change.entry.seq,
                    "at": change.entry.at.to_rfc3339_opts(SecondsFormat::Micros, true),
                    "by": change.entry.by.map(|by| by.to_string()),
                    "op": match change.entry.op {
                        Op::Created => "created",
                        Op::Changed => "changed",
                        Op::Deleted => "deleted",
                    },
                    "id": change.record,
                    "fields": fields,
                })
            })
            .collect();
        Ok(json!({ "changes": changes, "next": read.next }))
    }
    .await;
    done.map(|body| axum::Json(body).into_response())
        .map_err(|e| caller.fail(e))
}
