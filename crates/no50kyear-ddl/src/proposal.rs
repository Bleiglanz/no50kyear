// SPDX-License-Identifier: MIT OR Apache-2.0

//! Proposed tables and fields (plan 5.9 b, PROGRESS Q164): what a language
//! model suggests for an app, as data — never SQL. A proposal only adds:
//! new tables with their fields, and new fields of tables there are. It
//! is checked by the engine exactly as the builder's own changes are
//! ([`check`]: every item in one batch that is rolled back), and what the
//! administrator picks is applied in one batch ([`apply`]): all of it, or
//! nothing.

use std::collections::{BTreeSet, HashMap};

use no50kyear_auth::Principal;
use no50kyear_catalog::Db;
use no50kyear_core::catalog::{FieldType, OnDelete};
use no50kyear_core::error::{Error, ErrorKind};
use serde::{Deserialize, Serialize};

use crate::engine::{Batch, Change, FieldInput, LinkInput, OptionInput, TableInput};
use crate::structure::internal;

/// The most tables and fields one proposal may hold.
pub const TABLES_MAX: usize = 20;
pub const FIELDS_MAX: usize = 200;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Proposal {
    #[serde(default)]
    pub tables: Vec<NewTable>,
    /// Fields for tables there are already.
    #[serde(default)]
    pub fields: Vec<NewField>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NewTable {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub internal_name: String,
    #[serde(default)]
    pub fields: Vec<FieldDef>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NewField {
    /// The table there is: its internal name or its name.
    pub table: String,
    #[serde(flatten)]
    pub field: FieldDef,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FieldDef {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub internal_name: String,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unique: bool,
    /// Choice fields: the labels of the options.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkDef>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LinkDef {
    /// A new table of the proposal (its internal name or name) or a table
    /// there is (internal name or name).
    pub table: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub many_to_many: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reverse_name: String,
}

/// One item of a proposal: `t<i>` a new table, `t<i>.<j>` a field of it,
/// `f<k>` a field of a table there is.
#[derive(Debug, Clone)]
pub struct Checked {
    pub key: String,
    /// Why the engine refuses it; None: it can be made.
    pub problem: Option<Error>,
}

fn not_valid() -> Error {
    Error::new(ErrorKind::BadRequest, "ai.proposal_not_valid")
}

impl Proposal {
    /// Reads a proposal from JSON: the model's answer, or the form of the
    /// preview. Anything that is not of its shape is refused as a whole.
    pub fn parse(text: &str) -> Result<Proposal, Error> {
        let read: serde_json::Value = serde_json::from_str(text).map_err(|_| not_valid())?;
        if !read.is_object() {
            return Err(not_valid());
        }
        let proposal: Proposal = serde_json::from_value(read).map_err(|_| not_valid())?;
        let fields = proposal.fields.len()
            + proposal
                .tables
                .iter()
                .map(|t| t.fields.len())
                .sum::<usize>();
        if proposal.tables.len() > TABLES_MAX || fields > FIELDS_MAX {
            return Err(Error::new(ErrorKind::BadRequest, "ai.proposal_too_big")
                .param("tables", TABLES_MAX)
                .param("fields", FIELDS_MAX));
        }
        if proposal.tables.is_empty() && proposal.fields.is_empty() {
            return Err(Error::new(ErrorKind::BadRequest, "ai.proposal_empty"));
        }
        Ok(proposal)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Every key of the proposal, in the order of [`Proposal::changes`].
    pub fn keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        for (i, t) in self.tables.iter().enumerate() {
            keys.push(format!("t{i}"));
            for j in 0..t.fields.len() {
                keys.push(format!("t{i}.{j}"));
            }
        }
        for k in 0..self.fields.len() {
            keys.push(format!("f{k}"));
        }
        keys
    }
}

/// A field as the engine takes it; the table a link leads to is found in
/// `tables` (what a name stands for).
fn field_input(def: &FieldDef, tables: &HashMap<String, String>) -> Result<FieldInput, Error> {
    let ty = FieldType::parse(&def.ty).ok_or_else(|| {
        Error::new(ErrorKind::BadRequest, "ai.type_not_valid").param("type", def.ty.clone())
    })?;
    let mut input = FieldInput::new(&def.name, ty);
    input.internal_name = def.internal_name.clone();
    input.required = def.required;
    input.unique = def.unique;
    if matches!(ty, FieldType::Choice | FieldType::MultiChoice) {
        input.options = Some(def.options.iter().map(|o| OptionInput::new(o)).collect());
    }
    if let Some(link) = &def.link {
        let target = tables
            .get(&link.table.to_lowercase())
            .cloned()
            .unwrap_or_else(|| link.table.clone());
        input.link = Some(LinkInput {
            target,
            many_to_many: link.many_to_many,
            on_delete: OnDelete::Restrict,
            reverse_name: link.reverse_name.clone(),
        });
    }
    Ok(input)
}

/// One change in a savepoint: why the engine refused it, or for a new
/// table the internal name it got.
async fn step(
    batch: &mut Batch,
    change: Result<Change, Error>,
) -> Result<(Option<Error>, Option<String>), Error> {
    let change = match change {
        Ok(change) => change,
        Err(e) => return Ok((Some(e), None)),
    };
    sqlx::query("SAVEPOINT nx_proposal")
        .execute(batch.conn())
        .await
        .map_err(internal)?;
    match batch.apply(&change).await {
        Ok(applied) => {
            sqlx::query("RELEASE SAVEPOINT nx_proposal")
                .execute(batch.conn())
                .await
                .map_err(internal)?;
            let made = matches!(change, Change::CreateTable { .. })
                .then_some(applied.table)
                .flatten();
            Ok((None, made))
        }
        Err(e) => {
            sqlx::query("ROLLBACK TO SAVEPOINT nx_proposal")
                .execute(batch.conn())
                .await
                .map_err(internal)?;
            Ok((Some(e), None))
        }
    }
}

/// Works through the items of `picked` in order, each in a savepoint of
/// `batch`; answers for each whether the engine refused it. `existing`:
/// internal name and name of the tables of the workspace.
async fn run(
    batch: &mut Batch,
    app: &str,
    proposal: &Proposal,
    picked: &BTreeSet<String>,
    existing: &[(String, String)],
) -> Result<Vec<Checked>, Error> {
    let mut tables: HashMap<String, String> = HashMap::new();
    for (internal_name, name) in existing {
        tables.insert(name.to_lowercase(), internal_name.clone());
        tables.insert(internal_name.to_lowercase(), internal_name.clone());
    }
    let mut out = Vec::new();
    // Tables first, so that fields can link to any of them.
    for (i, t) in proposal.tables.iter().enumerate() {
        let key = format!("t{i}");
        if !picked.contains(&key) {
            continue;
        }
        let change = Change::CreateTable {
            app: app.to_string(),
            table: TableInput {
                name: t.name.clone(),
                internal_name: t.internal_name.clone(),
                ..TableInput::default()
            },
        };
        let (problem, made) = step(batch, Ok(change)).await?;
        if let Some(made) = made {
            tables.insert(t.name.to_lowercase(), made.clone());
            if !t.internal_name.is_empty() {
                tables.insert(t.internal_name.to_lowercase(), made);
            }
        }
        out.push(Checked { key, problem });
    }
    for (i, t) in proposal.tables.iter().enumerate() {
        let Some(table) = tables.get(&t.name.to_lowercase()).cloned() else {
            continue;
        };
        for (j, f) in t.fields.iter().enumerate() {
            let key = format!("t{i}.{j}");
            if !picked.contains(&key) {
                continue;
            }
            let change = field_input(f, &tables).map(|field| Change::AddField {
                table: table.clone(),
                field,
            });
            let (problem, _) = step(batch, change).await?;
            out.push(Checked { key, problem });
        }
    }
    for (k, f) in proposal.fields.iter().enumerate() {
        let key = format!("f{k}");
        if !picked.contains(&key) {
            continue;
        }
        let table = tables
            .get(&f.table.to_lowercase())
            .cloned()
            .unwrap_or_else(|| f.table.clone());
        let change = field_input(&f.field, &tables).map(|field| Change::AddField { table, field });
        let (problem, _) = step(batch, change).await?;
        out.push(Checked { key, problem });
    }
    Ok(out)
}

/// Whether the engine would make each item: all of them in one batch,
/// rolled back. For workspace administrators (the batch says so).
pub async fn check(
    db: &Db,
    who: &Principal,
    workspace: i64,
    app: &str,
    proposal: &Proposal,
    existing: &[(String, String)],
) -> Result<Vec<Checked>, Error> {
    let mut batch = Batch::start(db, who, workspace).await?;
    let all: BTreeSet<String> = proposal.keys().into_iter().collect();
    run(&mut batch, app, proposal, &all, existing).await
    // Dropped: rolled back.
}

/// Makes the picked items in one batch; if the engine refuses one of
/// them, nothing is made and the answer names it.
pub async fn apply(
    db: &Db,
    who: &Principal,
    workspace: i64,
    app: &str,
    proposal: &Proposal,
    picked: &BTreeSet<String>,
    existing: &[(String, String)],
) -> Result<usize, Error> {
    let mut batch = Batch::start(db, who, workspace).await?;
    let done = run(&mut batch, app, proposal, picked, existing).await?;
    if let Some(Checked {
        key,
        problem: Some(e),
    }) = done.iter().find(|c| c.problem.is_some())
    {
        return Err(e.clone().param("item", key.clone()));
    }
    batch.commit().await?;
    Ok(done.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proposal_is_read_with_its_keys_and_refused_when_it_is_not_one() {
        let p = Proposal::parse(
            r#"{"tables":[{"name":"Suppliers","fields":[{"name":"Name","type":"text","required":true},
                {"name":"Rating","type":"choice","options":["A","B"]}]}],
                "fields":[{"table":"items","name":"Supplier","type":"link_one","link":{"table":"Suppliers"}}]}"#,
        )
        .unwrap();
        assert_eq!(p.keys(), ["t0", "t0.0", "t0.1", "f0"]);
        assert_eq!(p.fields[0].field.link.as_ref().unwrap().table, "Suppliers");
        assert_eq!(Proposal::parse(&p.to_json()).unwrap(), p);
        assert_eq!(
            Proposal::parse("[]").unwrap_err().code,
            "ai.proposal_not_valid"
        );
        assert_eq!(Proposal::parse("{}").unwrap_err().code, "ai.proposal_empty");
        let big = format!(
            "{{\"tables\":[{}]}}",
            vec![r#"{"name":"T"}"#; TABLES_MAX + 1].join(",")
        );
        assert_eq!(
            Proposal::parse(&big).unwrap_err().code,
            "ai.proposal_too_big"
        );
    }
}
