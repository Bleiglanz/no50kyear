// SPDX-License-Identifier: MIT OR Apache-2.0

//! Automations of a table (plan 6.1, `step6-goal.md`): when a record is
//! made, changed or deleted, and a condition holds, a list of actions runs
//! in the same transaction as the write that triggered it (6.2).
//!
//! An automation is a definition like a view: `meta.automation.def`, a
//! versioned document. It names fields and tables by internal name. Its
//! condition is an expression of the AST v1 on the record that triggered it
//! (compiled to SQL like a filter); the values its actions write are value
//! expressions of the same AST on that record, decided in Rust by
//! [`crate::expr::Eval`], where one node more is allowed: `{"op": "old",
//! "name": …}`, the value a field had before the change ([`expression`]).

use crate::document::Document;
use crate::expr::{Expr, Mistake};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Most automations one table has.
pub const AUTOMATIONS_MAX: i64 = 50;
/// Most actions of one automation.
pub const ACTIONS_MAX: usize = 20;
/// Most fields one action sets.
pub const ASSIGNS_MAX: usize = 50;
/// Longest message of a refusal, in characters.
pub const MESSAGE_MAX: usize = 500;
/// Most recipients of a mail an automation sends.
pub const RECIPIENTS_MAX: usize = 20;
/// The prefix under which the value before the change is known to the
/// evaluator: `old:<internal name>`. An internal name has no colon.
pub const OLD: &str = "old:";

/// What an automation is: when it runs, on which condition, what it does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutomationDef {
    pub trigger: Trigger,
    /// An expression of the AST v1 on the record; none: always.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Value>,
    pub actions: Vec<Action>,
}

impl Document for AutomationDef {
    const KIND: &'static str = "automation";
    const VERSION: u32 = 1;
    const KEYS: &'static [&'static str] = &["trigger", "condition", "actions"];
}

/// When an automation runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case", deny_unknown_fields)]
pub enum Trigger {
    /// A record of the table is made, changed or deleted. With `fields`, a
    /// change counts only if one of them changed.
    Record {
        events: Vec<Event>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fields: Vec<String>,
    },
    /// At the times of a cron expression (five fields: minute hour day
    /// month weekday) in a time zone, on every record of the table where
    /// the condition holds (plan 6.4a).
    Schedule { cron: String, time_zone: String },
}

impl Trigger {
    /// The kind of `meta.automation` it makes.
    pub fn kind(&self) -> &'static str {
        match self {
            Trigger::Record { .. } => "record",
            Trigger::Schedule { .. } => "schedule",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Create,
    Update,
    Delete,
}

impl Event {
    pub const ALL: [Event; 3] = [Event::Create, Event::Update, Event::Delete];

    pub fn as_str(self) -> &'static str {
        match self {
            Event::Create => "create",
            Event::Update => "update",
            Event::Delete => "delete",
        }
    }
}

/// One step of an automation. The values it writes are expressions on the
/// record that triggered it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Sets fields of the record itself.
    SetField { set: Vec<Assign> },
    /// Makes a record of `table`. With `link`, that link field of the new
    /// record points to the record that triggered the automation.
    CreateRecord {
        table: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        set: Vec<Assign>,
    },
    /// Sets fields of the records `link` (a link field of the table) leads to.
    UpdateLinked { link: String, set: Vec<Assign> },
    /// Deletes the record itself, or with `link` the records it leads to.
    DeleteRecord {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
    },
    /// Refuses the write with a message, in the main language and others.
    Refuse {
        message: String,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        other: BTreeMap<String, String>,
    },
    /// Sends a mail to each recipient (plan 6.5b), through the queue once
    /// the write is saved; with `attach`, the PDF of the record through
    /// that print layout goes with it.
    SendMail {
        to: Vec<Recipient>,
        mail: crate::mail::Template,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attach: Option<String>,
    },
    /// Once the write is saved, prints the record with the layout `print`
    /// and keeps the PDF in its file field `field` (plan 6.5b).
    AttachPdf { print: String, field: String },
    /// Calls the webhook of the workspace with this internal name (plan
    /// 6.4b): the record as the actor reads it, signed, once the write is
    /// saved.
    CallWebhook { webhook: String },
    /// Calls `action` of the connection of the workspace with this
    /// internal name (plan 8.1), with the record as the actor reads it as
    /// input, once the write is saved.
    CallConnection { connection: String, action: String },
    /// Runs a published server script of the table's app (plan 6.3b) in
    /// the write, with what set it going; what it throws refuses the write.
    RunScript { script: String },
}

/// Whom a mail of an automation goes to (step6-goal.md Q12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Recipient {
    /// The address in an e-mail field of the record.
    Field { field: String },
    /// The member a user field of the record names.
    User { field: String },
    /// The members with a role: `admin`, `editor`, `viewer` or a custom
    /// role as rules name it (`r<id>`).
    Role { role: String },
    /// An address the administrator typed.
    Address { address: String },
}

impl Action {
    pub fn kind(&self) -> &'static str {
        match self {
            Action::SetField { .. } => "set_field",
            Action::CreateRecord { .. } => "create_record",
            Action::UpdateLinked { .. } => "update_linked",
            Action::DeleteRecord { .. } => "delete_record",
            Action::Refuse { .. } => "refuse",
            Action::SendMail { .. } => "send_mail",
            Action::AttachPdf { .. } => "attach_pdf",
            Action::CallWebhook { .. } => "call_webhook",
            Action::CallConnection { .. } => "call_connection",
            Action::RunScript { .. } => "run_script",
        }
    }

    /// Whether it runs after the write is saved, as a job, rather than in it.
    pub fn after_commit(&self) -> bool {
        matches!(self, Action::SendMail { .. } | Action::AttachPdf { .. })
    }

    /// The fields the action sets.
    pub fn assigns(&self) -> &[Assign] {
        match self {
            Action::SetField { set }
            | Action::CreateRecord { set, .. }
            | Action::UpdateLinked { set, .. } => set,
            Action::DeleteRecord { .. }
            | Action::Refuse { .. }
            | Action::SendMail { .. }
            | Action::AttachPdf { .. }
            | Action::CallWebhook { .. }
            | Action::CallConnection { .. }
            | Action::RunScript { .. } => &[],
        }
    }
}

/// A field an action sets, and to what.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assign {
    pub field: String,
    #[serde(default, skip_serializing_if = "Mode::is_set")]
    pub mode: Mode,
    /// A value expression on the record that triggered the automation.
    pub value: Value,
}

/// How a value is written: as it is, or added to (taken from) the number
/// the field holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Set,
    Add,
    Subtract,
}

impl Mode {
    fn is_set(&self) -> bool {
        *self == Mode::Set
    }
}

/// Where the fields an automation names belong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Owner {
    /// The automation's own table.
    Own,
    /// A table by internal name.
    Table(String),
    /// The table a link field of the own table leads to.
    Through(String),
}

/// A field an automation names, and whose it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub owner: Owner,
    pub field: String,
}

impl AutomationDef {
    /// The events it runs on, if it runs on records.
    pub fn events(&self) -> &[Event] {
        match &self.trigger {
            Trigger::Record { events, .. } => events,
            Trigger::Schedule { .. } => &[],
        }
    }

    /// The expressions it holds on its own table: the condition and the
    /// values of every action, with `old` made the plain field.
    pub fn expressions(&self) -> Vec<Result<Expr, Mistake>> {
        let mut out = Vec::new();
        if let Some(c) = &self.condition {
            out.push(expression(c, false));
        }
        for action in &self.actions {
            for assign in action.assigns() {
                out.push(expression(&assign.value, false));
            }
        }
        out
    }

    /// The fields it names outside its expressions: those of the trigger,
    /// the links it follows and the fields it sets.
    pub fn named(&self) -> Vec<Named> {
        let own = |field: &str| Named {
            owner: Owner::Own,
            field: field.to_string(),
        };
        let mut out = Vec::new();
        match &self.trigger {
            Trigger::Record { fields, .. } => out.extend(fields.iter().map(|f| own(f))),
            Trigger::Schedule { .. } => {}
        }
        for action in &self.actions {
            match action {
                Action::SetField { set } => out.extend(set.iter().map(|a| own(&a.field))),
                Action::CreateRecord { table, link, set } => {
                    let theirs = |field: &str| Named {
                        owner: Owner::Table(table.clone()),
                        field: field.to_string(),
                    };
                    out.extend(link.iter().map(|l| theirs(l)));
                    out.extend(set.iter().map(|a| theirs(&a.field)));
                }
                Action::UpdateLinked { link, set } => {
                    out.push(own(link));
                    out.extend(set.iter().map(|a| Named {
                        owner: Owner::Through(link.clone()),
                        field: a.field.clone(),
                    }));
                }
                Action::DeleteRecord { link } => out.extend(link.iter().map(|l| own(l))),
                Action::Refuse { .. } => {}
                Action::SendMail { to, mail, .. } => {
                    for recipient in to {
                        if let Recipient::Field { field } | Recipient::User { field } = recipient {
                            out.push(own(field));
                        }
                    }
                    out.extend(mail.placeholders().iter().map(|f| own(f)));
                }
                Action::AttachPdf { field, .. } => out.push(own(field)),
                Action::CallWebhook { .. }
                | Action::CallConnection { .. }
                | Action::RunScript { .. } => {}
            }
        }
        out
    }

    /// The webhooks it calls, by internal name.
    pub fn webhooks(&self) -> Vec<&str> {
        self.actions
            .iter()
            .filter_map(|a| match a {
                Action::CallWebhook { webhook } => Some(webhook.as_str()),
                _ => None,
            })
            .collect()
    }

    /// The connections it calls, by internal name, with the action.
    pub fn connections(&self) -> Vec<(&str, &str)> {
        self.actions
            .iter()
            .filter_map(|a| match a {
                Action::CallConnection { connection, action } => {
                    Some((connection.as_str(), action.as_str()))
                }
                _ => None,
            })
            .collect()
    }

    /// The tables it names by internal name.
    pub fn tables(&self) -> Vec<&str> {
        self.actions
            .iter()
            .filter_map(|a| match a {
                Action::CreateRecord { table, .. } => Some(table.as_str()),
                _ => None,
            })
            .collect()
    }
}

/// An expression of an automation as the evaluator takes it. `{"op":
/// "old", "name": n}` becomes the field `old:n` when `old` is true (the
/// caller gives the evaluator that field), and the field `n` otherwise (to
/// check the expression, or to find what it names).
pub fn expression(value: &Value, old: bool) -> Result<Expr, Mistake> {
    fn walk(v: &Value, old: bool) -> Result<Value, Mistake> {
        Ok(match v {
            Value::Object(map) if map.get("op").and_then(Value::as_str) == Some("old") => {
                let name = match (map.get("name").and_then(Value::as_str), map.len()) {
                    (Some(name), 2) if !name.contains(':') => name,
                    _ => return Err(Mistake("old needs the name of a field".into())),
                };
                let name = if old {
                    format!("{OLD}{name}")
                } else {
                    name.to_string()
                };
                serde_json::json!({ "op": "field", "name": name })
            }
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(k, v)| Ok((k.clone(), walk(v, old)?)))
                    .collect::<Result<_, Mistake>>()?,
            ),
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|v| walk(v, old))
                    .collect::<Result<_, Mistake>>()?,
            ),
            other => other.clone(),
        })
    }
    serde_json::from_value(walk(value, old)?).map_err(|e| Mistake(e.to_string()))
}

/// Whether an expression asks for the value before the change.
pub fn reads_old(value: &Value) -> bool {
    match value {
        Value::Object(map) => {
            map.get("op").and_then(Value::as_str) == Some("old") || map.values().any(reads_old)
        }
        Value::Array(items) => items.iter().any(reads_old),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{decode, encode, validate_for_write};
    use serde_json::json;

    fn stock() -> Value {
        json!({
            "v": 1,
            "trigger": {"on": "record", "events": ["create", "update"], "fields": ["qty"]},
            "condition": {"op": "not", "arg": {"op": "is_empty", "arg": {"op": "field", "name": "item"}}},
            "actions": [
                {"do": "update_linked", "link": "item", "set": [
                    {"field": "stock", "mode": "add", "value": {"op": "sub",
                        "left": {"op": "field", "name": "qty"},
                        "right": {"op": "coalesce", "args": [{"op": "old", "name": "qty"}, {"op": "lit", "type": "number", "value": "0"}]}}}
                ]},
                {"do": "create_record", "table": "log", "link": "movement", "set": [
                    {"field": "note", "value": {"op": "lit", "type": "text", "value": "moved"}}
                ]},
                {"do": "refuse", "message": "No.", "other": {"de": "Nein."}}
            ]
        })
    }

    #[test]
    fn a_definition_reads_back_as_written_and_unknown_keys_are_refused() {
        let def: AutomationDef = validate_for_write(&stock()).unwrap();
        assert_eq!(decode::<AutomationDef>(&encode(&def)).unwrap(), def);
        assert_eq!(def.events(), &[Event::Create, Event::Update]);
        let mut more = stock();
        more["actions"][0]["also"] = json!(1);
        assert!(validate_for_write::<AutomationDef>(&more).is_err());
        let mut more = stock();
        more["when"] = json!(1);
        assert!(validate_for_write::<AutomationDef>(&more).is_err());
        let mut odd = stock();
        odd["actions"][0]["do"] = json!("format_disk");
        assert!(validate_for_write::<AutomationDef>(&odd).is_err());
    }

    #[test]
    fn old_is_a_field_of_its_own_for_the_evaluator_and_the_plain_one_otherwise() {
        let def: AutomationDef = decode(&stock()).unwrap();
        let value = &def.actions[0].assigns()[0].value;
        assert!(reads_old(value));
        let as_run = serde_json::to_value(expression(value, true).unwrap()).unwrap();
        assert_eq!(
            as_run["right"]["args"][0],
            json!({"op": "field", "name": "old:qty"})
        );
        let as_checked = serde_json::to_value(expression(value, false).unwrap()).unwrap();
        assert_eq!(
            as_checked["right"]["args"][0],
            json!({"op": "field", "name": "qty"})
        );
        assert!(expression(&json!({"op": "old", "name": "a:b"}), true).is_err());
        assert!(expression(&json!({"op": "old"}), true).is_err());
        assert!(expression(&json!({"op": "old", "name": "x", "y": 1}), true).is_err());
    }

    #[test]
    fn what_an_automation_names_is_listed_by_whose_it_is() {
        let def: AutomationDef = decode(&stock()).unwrap();
        let named = def.named();
        let has = |owner: Owner, field: &str| {
            named.contains(&Named {
                owner,
                field: field.into(),
            })
        };
        assert!(has(Owner::Own, "qty"));
        assert!(has(Owner::Own, "item"));
        assert!(has(Owner::Through("item".into()), "stock"));
        assert!(has(Owner::Table("log".into()), "movement"));
        assert!(has(Owner::Table("log".into()), "note"));
        assert_eq!(def.tables(), vec!["log"]);
        assert_eq!(def.expressions().len(), 3);
    }
}
