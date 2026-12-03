// SPDX-License-Identifier: MIT OR Apache-2.0

//! The automations of a table in builder mode (plan 6.1b):
//! `…/t/{table}/automations` lists them (on / off, order, delete) and makes
//! a new one (`?new=1` shows the editor, POST saves it),
//! `…/automations/{automation}` is the editor of one (GET, PUT, DELETE),
//! `…/automations/{automation}/enabled` switches it on or off,
//! `…/automations/order` puts them in order, and `…/automation-form` gives
//! the editor back after a change of its controls.
//!
//! Point and click, nothing typed as a formula: the condition is a list of
//! tests of a field against a value, all or any of them; a value is put
//! together in the formula builder's parts, with the value a field had
//! before the change as a field of its own. The editor holds nothing: the
//! whole automation is in the controls of its form, which is sent again on
//! every change and comes back as it is then. A condition the tests cannot
//! show (made through the API, say) is kept as it is until it is dropped.

use super::formula::{self, Node};
use super::*;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use no50kyear_core::automation::{
    ACTIONS_MAX, ASSIGNS_MAX, Action as Step, Assign, AutomationDef, Event, Mode, OLD,
    RECIPIENTS_MAX, Recipient, Trigger, expression,
};
use no50kyear_core::catalog::{Automation, RunAs};
use no50kyear_core::expr::{Expr, Ty};
use no50kyear_core::mail::{Template, Texts};
use no50kyear_records::Records;
use no50kyear_records::automations::{AutomationInput, AutomationRun, AutomationVersion};

/// Most tests of a condition the editor shows.
const TESTS_MAX: usize = 10;
/// What a test of the condition can ask.
const TESTS: [&str; 8] = ["eq", "ne", "lt", "le", "gt", "ge", "empty", "filled"];
/// What an action can be, as the select names it.
const KINDS: [&str; 10] = [
    "set_field",
    "create_record",
    "update_linked",
    "delete_record",
    "refuse",
    "send_mail",
    "attach_pdf",
    "call_webhook",
    "call_connection",
    "run_script",
];
/// Whom a mail can go to, as the select names it.
const RECIPIENT_KINDS: [&str; 4] = ["field", "user", "role", "address"];

fn sent<'p>(pairs: &'p [(String, String)], name: &str) -> Option<&'p str> {
    pairs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn known(list: &'static [&'static str], name: &str) -> Option<&'static str> {
    list.iter().copied().find(|k| *k == name)
}

// ---------------------------------------------------------------- the draft

/// One test of the condition: a field, what is asked of it, and the value
/// it is compared with (none for "empty" and "filled").
#[derive(Debug, Clone)]
struct Test {
    field: String,
    op: &'static str,
    value: Node,
}

#[derive(Debug, Clone)]
struct SetDraft {
    field: String,
    mode: Mode,
    value: Node,
}

/// A recipient of a mail: what kind, and the field, role or address.
#[derive(Debug, Clone)]
struct RecipientDraft {
    kind: &'static str,
    value: String,
}

#[derive(Debug, Clone)]
struct StepDraft {
    kind: &'static str,
    table: String,
    link: String,
    sets: Vec<SetDraft>,
    message: String,
    other: String,
    /// A mail: recipients, subject and text, and in the other language.
    to: Vec<RecipientDraft>,
    subject: String,
    text: String,
    subject_other: String,
    text_other: String,
    /// The print layout of a PDF (attached to a mail, or kept).
    print: String,
    /// The file field a PDF is kept in.
    field: String,
    /// The webhook called (internal name).
    webhook: String,
    /// The connection and action called, as `connection/action`.
    call: String,
    /// The server script run (internal name).
    script: String,
}

impl StepDraft {
    fn new(kind: &'static str) -> StepDraft {
        StepDraft {
            kind,
            table: String::new(),
            link: String::new(),
            sets: Vec::new(),
            message: String::new(),
            other: String::new(),
            to: Vec::new(),
            subject: String::new(),
            text: String::new(),
            subject_other: String::new(),
            text_other: String::new(),
            print: String::new(),
            field: String::new(),
            webhook: String::new(),
            call: String::new(),
            script: String::new(),
        }
    }
}

/// An automation as the editor's controls have it.
#[derive(Debug, Clone)]
struct Draft {
    /// The internal name of the automation edited; empty for a new one.
    editing: String,
    rev: i64,
    name: String,
    internal_name: String,
    run_as: RunAs,
    events: Vec<Event>,
    watch: Vec<String>,
    /// At the times of `cron` in `time_zone` instead of on changes (6.4a).
    schedule: bool,
    cron: String,
    time_zone: String,
    any: bool,
    tests: Vec<Test>,
    /// A condition the tests cannot show, kept as it is.
    raw: Option<Value>,
    steps: Vec<StepDraft>,
}

impl Draft {
    fn new() -> Draft {
        Draft {
            editing: String::new(),
            rev: 0,
            name: String::new(),
            internal_name: String::new(),
            run_as: RunAs::Writer,
            events: vec![Event::Create],
            watch: Vec::new(),
            schedule: false,
            cron: String::new(),
            time_zone: "UTC".into(),
            any: false,
            tests: Vec::new(),
            raw: None,
            steps: vec![StepDraft::new("set_field")],
        }
    }
}

/// The value of an action as the formula parts show it: the value before
/// the change is the field `old:<name>`.
fn node_of(value: &Value, l: Locale) -> Node {
    expression(value, true).map_or(Node::Empty, |e| formula::from_expr(&e, l))
}

/// The parts as a value of an automation: the field `old:<name>` is the
/// node `old` again.
fn with_old(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let old = (map.get("op").and_then(Value::as_str) == Some("field"))
                .then(|| map.get("name").and_then(Value::as_str))
                .flatten()
                .and_then(|n| n.strip_prefix(OLD))
                .map(str::to_string);
            match old {
                Some(name) => serde_json::json!({ "op": "old", "name": name }),
                None => Value::Object(map.into_iter().map(|(k, v)| (k, with_old(v))).collect()),
            }
        }
        Value::Array(items) => Value::Array(items.into_iter().map(with_old).collect()),
        other => other,
    }
}

/// A condition as tests, if it is one: a test, or all / any of several.
fn tests_of(condition: &Value, l: Locale) -> Option<(bool, Vec<Test>)> {
    let expr: Expr = serde_json::from_value(condition.clone()).ok()?;
    let one = |e: &Expr| -> Option<Test> {
        let compare = |op: &'static str, left: &Expr, right: &Expr| match left {
            Expr::Field { name } => Some(Test {
                field: name.clone(),
                op,
                value: formula::from_expr(right, l),
            }),
            _ => None,
        };
        match e {
            Expr::Eq {
                left,
                right,
                ci: false,
            } => compare("eq", left, right),
            Expr::Ne {
                left,
                right,
                ci: false,
            } => compare("ne", left, right),
            Expr::Lt { left, right } => compare("lt", left, right),
            Expr::Le { left, right } => compare("le", left, right),
            Expr::Gt { left, right } => compare("gt", left, right),
            Expr::Ge { left, right } => compare("ge", left, right),
            Expr::IsEmpty { arg } => match arg.as_ref() {
                Expr::Field { name } => Some(Test {
                    field: name.clone(),
                    op: "empty",
                    value: Node::Empty,
                }),
                _ => None,
            },
            Expr::Not { arg } => match arg.as_ref() {
                Expr::IsEmpty { arg } => match arg.as_ref() {
                    Expr::Field { name } => Some(Test {
                        field: name.clone(),
                        op: "filled",
                        value: Node::Empty,
                    }),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    };
    match &expr {
        Expr::And { args } | Expr::Or { args } if args.len() <= TESTS_MAX => {
            let tests = args.iter().map(one).collect::<Option<Vec<_>>>()?;
            Some((matches!(expr, Expr::Or { .. }), tests))
        }
        other => one(other).map(|t| (false, vec![t])),
    }
}

fn draft_of(automation: &Automation, def: &AutomationDef, l: Locale) -> Draft {
    let (events, fields, schedule) = match &def.trigger {
        Trigger::Record { events, fields } => (events.clone(), fields.clone(), None),
        Trigger::Schedule { cron, time_zone } => (Vec::new(), Vec::new(), Some((cron, time_zone))),
    };
    let (any, tests, raw) = match &def.condition {
        None => (false, Vec::new(), None),
        Some(c) => match tests_of(c, l) {
            Some((any, tests)) => (any, tests, None),
            None => (false, Vec::new(), Some(c.clone())),
        },
    };
    let sets = |set: &[Assign]| -> Vec<SetDraft> {
        set.iter()
            .map(|a| SetDraft {
                field: a.field.clone(),
                mode: a.mode,
                value: node_of(&a.value, l),
            })
            .collect()
    };
    let steps = def
        .actions
        .iter()
        .map(|step| {
            let mut d = StepDraft::new(known(&KINDS, step.kind()).unwrap_or("set_field"));
            match step {
                Step::SetField { set } => d.sets = sets(set),
                Step::CreateRecord { table, link, set } => {
                    d.table = table.clone();
                    d.link = link.clone().unwrap_or_default();
                    d.sets = sets(set);
                }
                Step::UpdateLinked { link, set } => {
                    d.link = link.clone();
                    d.sets = sets(set);
                }
                Step::DeleteRecord { link } => d.link = link.clone().unwrap_or_default(),
                Step::Refuse { message, other } => {
                    d.message = message.clone();
                    d.other = other.values().next().cloned().unwrap_or_default();
                }
                Step::SendMail { to, mail, attach } => {
                    d.to = to
                        .iter()
                        .map(|r| match r {
                            Recipient::Field { field } => RecipientDraft {
                                kind: "field",
                                value: field.clone(),
                            },
                            Recipient::User { field } => RecipientDraft {
                                kind: "user",
                                value: field.clone(),
                            },
                            Recipient::Role { role } => RecipientDraft {
                                kind: "role",
                                value: role.clone(),
                            },
                            Recipient::Address { address } => RecipientDraft {
                                kind: "address",
                                value: address.clone(),
                            },
                        })
                        .collect();
                    d.subject = mail.main.subject.clone();
                    d.text = mail.main.text.clone();
                    if let Some(other) = mail.other.values().next() {
                        d.subject_other = other.subject.clone();
                        d.text_other = other.text.clone();
                    }
                    d.print = attach.clone().unwrap_or_default();
                }
                Step::AttachPdf { print, field } => {
                    d.print = print.clone();
                    d.field = field.clone();
                }
                Step::CallWebhook { webhook } => d.webhook = webhook.clone(),
                Step::CallConnection { connection, action } => {
                    d.call = format!("{connection}/{action}");
                }
                Step::RunScript { script } => d.script = script.clone(),
            }
            d
        })
        .collect();
    Draft {
        editing: automation.internal_name.clone(),
        rev: automation.rev,
        name: automation.name.clone(),
        internal_name: automation.internal_name.clone(),
        run_as: automation.run_as,
        events,
        watch: fields,
        schedule: schedule.is_some(),
        cron: schedule.map(|(c, _)| c.clone()).unwrap_or_default(),
        time_zone: schedule.map_or_else(|| "UTC".to_string(), |(_, z)| z.clone()),
        any,
        tests,
        raw,
        steps,
    }
}

/// The automation as the form has it, with what its buttons asked for
/// (`do`) done.
fn read(pairs: &[(String, String)]) -> Draft {
    let wanted = sent(pairs, "do").unwrap_or("");
    let at = |prefix: &str| -> Option<usize> { wanted.strip_prefix(prefix)?.parse().ok() };
    let mut tests = Vec::new();
    for i in 0..TESTS_MAX {
        let Some(field) = sent(pairs, &format!("c.{i}.f")) else {
            break;
        };
        if at("cond_drop.") == Some(i) {
            continue;
        }
        let op = known(&TESTS, sent(pairs, &format!("c.{i}.op")).unwrap_or("")).unwrap_or("eq");
        tests.push(Test {
            field: field.to_string(),
            op,
            value: formula::read(pairs, &format!("c.{i}.v"), 0),
        });
    }
    if wanted == "cond_more" && tests.len() < TESTS_MAX {
        tests.push(Test {
            field: String::new(),
            op: "eq",
            value: Node::Empty,
        });
    }
    let mut steps = Vec::new();
    for k in 0..ACTIONS_MAX {
        let Some(kind) = sent(pairs, &format!("a.{k}.do")) else {
            break;
        };
        if at("step_drop.") == Some(k) {
            continue;
        }
        let text = |name: &str| {
            sent(pairs, &format!("a.{k}.{name}"))
                .unwrap_or("")
                .to_string()
        };
        let mut step = StepDraft::new(known(&KINDS, kind).unwrap_or("set_field"));
        step.table = text("table");
        step.link = text("link");
        step.message = text("msg").replace("\r\n", "\n");
        step.other = text("msg_other").replace("\r\n", "\n");
        step.subject = text("subj");
        step.text = text("text").replace("\r\n", "\n");
        step.subject_other = text("subj_other");
        step.text_other = text("text_other").replace("\r\n", "\n");
        step.print = text("print");
        step.field = text("field");
        step.webhook = text("webhook");
        step.call = text("call");
        step.script = text("script");
        for j in 0..RECIPIENTS_MAX {
            let Some(kind) = sent(pairs, &format!("a.{k}.r.{j}.k")) else {
                break;
            };
            if wanted == format!("to_drop.{k}.{j}") {
                continue;
            }
            step.to.push(RecipientDraft {
                kind: known(&RECIPIENT_KINDS, kind).unwrap_or("address"),
                value: text(&format!("r.{j}.v")).trim().to_string(),
            });
        }
        if at("to_more.") == Some(k) && step.to.len() < RECIPIENTS_MAX {
            step.to.push(RecipientDraft {
                kind: "address",
                value: String::new(),
            });
        }
        if step.kind == "send_mail" && step.to.is_empty() {
            step.to.push(RecipientDraft {
                kind: "address",
                value: String::new(),
            });
        }
        for j in 0..ASSIGNS_MAX {
            let Some(field) = sent(pairs, &format!("a.{k}.s.{j}.f")) else {
                break;
            };
            if wanted == format!("set_drop.{k}.{j}") {
                continue;
            }
            let mode = match sent(pairs, &format!("a.{k}.s.{j}.m")) {
                Some("add") => Mode::Add,
                Some("subtract") => Mode::Subtract,
                _ => Mode::Set,
            };
            step.sets.push(SetDraft {
                field: field.to_string(),
                mode,
                value: formula::read(pairs, &format!("a.{k}.s.{j}.v"), 0),
            });
        }
        if at("set_more.") == Some(k) && step.sets.len() < ASSIGNS_MAX {
            step.sets.push(SetDraft {
                field: String::new(),
                mode: Mode::Set,
                value: Node::Empty,
            });
        }
        steps.push(step);
    }
    if let Some(k) = at("step_up.").filter(|k| *k > 0 && *k < steps.len()) {
        steps.swap(k - 1, k);
    }
    if wanted == "step_more" && steps.len() < ACTIONS_MAX {
        steps.push(StepDraft::new("set_field"));
    }
    let raw = (sent(pairs, "c.drop_raw").is_none())
        .then(|| sent(pairs, "c.raw"))
        .flatten()
        .and_then(|encoded| URL_SAFE_NO_PAD.decode(encoded.trim()).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    Draft {
        editing: sent(pairs, "editing").unwrap_or("").to_string(),
        rev: sent(pairs, "rev").and_then(|r| r.parse().ok()).unwrap_or(0),
        name: sent(pairs, "name").unwrap_or("").to_string(),
        internal_name: sent(pairs, "internal_name").unwrap_or("").to_string(),
        // A schedule has no writer: it acts as the automation.
        run_as: if sent(pairs, "on") == Some("schedule") {
            RunAs::Automation
        } else {
            RunAs::parse(sent(pairs, "run_as").unwrap_or("")).unwrap_or(RunAs::Writer)
        },
        schedule: sent(pairs, "on") == Some("schedule"),
        cron: sent(pairs, "cron").unwrap_or("").trim().to_string(),
        time_zone: Some(sent(pairs, "tz").unwrap_or("").trim())
            .filter(|z| !z.is_empty())
            .unwrap_or("UTC")
            .to_string(),
        events: Event::ALL
            .into_iter()
            .filter(|e| sent(pairs, &format!("ev.{}", e.as_str())).is_some())
            .collect(),
        watch: pairs
            .iter()
            .filter(|(n, _)| n == "watch")
            .map(|(_, v)| v.clone())
            .collect(),
        any: sent(pairs, "c.any") == Some("1"),
        tests,
        raw,
        steps,
    }
}

/// The automation as it is saved; Err names the control that is wrong.
fn def_of(draft: &Draft, l: Locale, other_language: &str) -> Result<AutomationDef, String> {
    let value = |node: &Node, path: &str| -> Result<Value, String> {
        let expr = formula::to_expr(node, path, l)?;
        Ok(with_old(
            serde_json::to_value(&expr).map_err(|_| path.to_string())?,
        ))
    };
    let mut parts = Vec::new();
    for (i, test) in draft.tests.iter().enumerate() {
        if test.field.is_empty() {
            return Err(format!("c.{i}.f"));
        }
        let field = serde_json::json!({ "op": "field", "name": test.field });
        parts.push(match test.op {
            "empty" => serde_json::json!({ "op": "is_empty", "arg": field }),
            "filled" => {
                serde_json::json!({ "op": "not", "arg": { "op": "is_empty", "arg": field } })
            }
            op => {
                serde_json::json!({ "op": op, "left": field, "right": value(&test.value, &format!("c.{i}.v"))? })
            }
        });
    }
    let condition = match parts.len() {
        0 => draft.raw.clone(),
        1 => parts.pop(),
        _ => Some(serde_json::json!({ "op": if draft.any { "or" } else { "and" }, "args": parts })),
    };
    let sets = |k: usize, sets: &[SetDraft]| -> Result<Vec<Assign>, String> {
        sets.iter()
            .enumerate()
            .map(|(j, s)| {
                if s.field.is_empty() {
                    return Err(format!("a.{k}.s.{j}.f"));
                }
                Ok(Assign {
                    field: s.field.clone(),
                    mode: s.mode,
                    value: value(&s.value, &format!("a.{k}.s.{j}.v"))?,
                })
            })
            .collect()
    };
    let link = |s: &str| (!s.is_empty()).then(|| s.to_string());
    let mut actions = Vec::new();
    for (k, step) in draft.steps.iter().enumerate() {
        actions.push(match step.kind {
            "create_record" => Step::CreateRecord {
                table: step.table.clone(),
                link: link(&step.link),
                set: sets(k, &step.sets)?,
            },
            "update_linked" => Step::UpdateLinked {
                link: step.link.clone(),
                set: sets(k, &step.sets)?,
            },
            "delete_record" => Step::DeleteRecord {
                link: link(&step.link),
            },
            "refuse" => {
                let mut other = std::collections::BTreeMap::new();
                if !step.other.trim().is_empty() {
                    other.insert(other_language.to_string(), step.other.clone());
                }
                Step::Refuse {
                    message: step.message.clone(),
                    other,
                }
            }
            "send_mail" => {
                let mut to = Vec::new();
                for (j, r) in step.to.iter().enumerate() {
                    if r.value.is_empty() {
                        return Err(format!("a.{k}.r.{j}.v"));
                    }
                    let value = r.value.clone();
                    to.push(match r.kind {
                        "field" => Recipient::Field { field: value },
                        "user" => Recipient::User { field: value },
                        "role" => Recipient::Role { role: value },
                        _ => Recipient::Address { address: value },
                    });
                }
                let mut other = std::collections::BTreeMap::new();
                if !step.subject_other.trim().is_empty() || !step.text_other.trim().is_empty() {
                    other.insert(
                        other_language.to_string(),
                        Texts {
                            subject: step.subject_other.trim().to_string(),
                            text: step.text_other.clone(),
                            html: None,
                        },
                    );
                }
                Step::SendMail {
                    to,
                    mail: Template {
                        main: Texts {
                            subject: step.subject.trim().to_string(),
                            text: step.text.clone(),
                            html: None,
                        },
                        other,
                    },
                    attach: link(&step.print),
                }
            }
            "run_script" => {
                if step.script.is_empty() {
                    return Err(format!("a.{k}.script"));
                }
                Step::RunScript {
                    script: step.script.clone(),
                }
            }
            "call_connection" => {
                let Some((connection, action)) = step.call.split_once('/') else {
                    return Err(format!("a.{k}.call"));
                };
                Step::CallConnection {
                    connection: connection.to_string(),
                    action: action.to_string(),
                }
            }
            "call_webhook" => {
                if step.webhook.is_empty() {
                    return Err(format!("a.{k}.webhook"));
                }
                Step::CallWebhook {
                    webhook: step.webhook.clone(),
                }
            }
            "attach_pdf" => {
                if step.print.is_empty() {
                    return Err(format!("a.{k}.print"));
                }
                if step.field.is_empty() {
                    return Err(format!("a.{k}.field"));
                }
                Step::AttachPdf {
                    print: step.print.clone(),
                    field: step.field.clone(),
                }
            }
            _ => Step::SetField {
                set: sets(k, &step.sets)?,
            },
        });
    }
    Ok(AutomationDef {
        trigger: if draft.schedule {
            Trigger::Schedule {
                cron: draft.cron.clone(),
                time_zone: draft.time_zone.clone(),
            }
        } else {
            Trigger::Record {
                events: draft.events.clone(),
                fields: if draft.events.contains(&Event::Update) {
                    draft.watch.clone()
                } else {
                    Vec::new()
                },
            }
        },
        condition,
        actions,
    })
}

// ---------------------------------------------------------------- the pages

/// The language the texts of an automation are translated into.
fn other_language(inside: &Inside) -> &'static str {
    if inside.catalog.workspace.settings.main_locale == "de" {
        "en"
    } else {
        "de"
    }
}

fn event_label(l: Locale, event: Event) -> String {
    match event {
        Event::Create => i18n::t(l, "automation.on_create"),
        Event::Update => i18n::t(l, "automation.on_update"),
        Event::Delete => i18n::t(l, "automation.on_delete"),
    }
}

fn test_label(l: Locale, test: &str) -> String {
    match test {
        "eq" => i18n::t(l, "formula.eq"),
        "ne" => i18n::t(l, "formula.ne"),
        "lt" => i18n::t(l, "formula.lt"),
        "le" => i18n::t(l, "formula.le"),
        "gt" => i18n::t(l, "formula.gt"),
        "ge" => i18n::t(l, "formula.ge"),
        "empty" => i18n::t(l, "formula.is_empty"),
        _ => i18n::t(l, "automation.filled"),
    }
}

fn kind_label(l: Locale, kind: &str) -> String {
    match kind {
        "set_field" => i18n::t(l, "automation.set_field"),
        "create_record" => i18n::t(l, "automation.create_record"),
        "update_linked" => i18n::t(l, "automation.update_linked"),
        "delete_record" => i18n::t(l, "automation.delete_record"),
        "send_mail" => i18n::t(l, "automation.send_mail"),
        "attach_pdf" => i18n::t(l, "automation.attach_pdf"),
        "call_webhook" => i18n::t(l, "automation.call_webhook"),
        "call_connection" => i18n::t(l, "automation.call_connection"),
        "run_script" => i18n::t(l, "automation.run_script"),
        _ => i18n::t(l, "automation.refuse"),
    }
}

fn recipient_label(l: Locale, kind: &str) -> String {
    match kind {
        "field" => i18n::t(l, "automation.to_field"),
        "user" => i18n::t(l, "automation.to_user"),
        "role" => i18n::t(l, "automation.to_role"),
        _ => i18n::t(l, "automation.to_address"),
    }
}

fn mode_label(l: Locale, mode: Mode) -> String {
    match mode {
        Mode::Set => i18n::t(l, "automation.mode_set"),
        Mode::Add => i18n::t(l, "automation.mode_add"),
        Mode::Subtract => i18n::t(l, "automation.mode_subtract"),
    }
}

/// The fields of a table an automation can test and write: in use, with a
/// value of their own, of a type the expressions know.
fn usable(table: &Table) -> Vec<&Field> {
    table
        .active_fields()
        .filter(|f| {
            f.physical_column.is_some()
                && f.settings.formula.is_none()
                && f.settings.rollup.is_none()
                && Ty::of(f.ty).is_some()
        })
        .collect()
}

/// When the automations of a table run, in words.
fn when(l: Locale, def: Option<&AutomationDef>) -> String {
    def.map_or_else(
        || i18n::t(l, "automation.unreadable"),
        |d| match &d.trigger {
            Trigger::Schedule { cron, time_zone } => i18n::t_with(
                l,
                "automation.scheduled",
                &[("cron", cron.clone()), ("zone", time_zone.clone())],
            ),
            Trigger::Record { .. } => d
                .events()
                .iter()
                .map(|e| event_label(l, *e))
                .collect::<Vec<_>>()
                .join(", "),
        },
    )
}

fn list_content(place: &Place) -> Markup {
    let inside = place.inside;
    let l = inside.visitor.locale;
    let base = place.base();
    let csrf = inside.principal.csrf();
    let automations: Vec<&Automation> = inside.catalog.automations(place.table.id).collect();
    let names: Vec<&str> = automations
        .iter()
        .map(|a| a.internal_name.as_str())
        .collect();
    html! {
        h1 { (i18n::t_with(l, "automation.title", &[("table", place.table.name.clone())])) }
        p { a href={ (base) "/fields" } { (i18n::t(l, "field.list")) } }
        p.nx-note { (i18n::t(l, "automation.hint")) }
        @if automations.is_empty() {
            p.nx-empty { (i18n::t(l, "automation.none")) }
        }
        ol.nx-automations {
            @for (i, a) in automations.iter().enumerate() {
                @let address = format!("{base}/automations/{}", a.internal_name);
                li.nx-row data-automation=(a.internal_name) data-enabled[a.enabled] {
                    a.nx-row-name href=(address) { (a.name) }
                    span.nx-note { (when(l, a.definition().as_ref())) }
                    span.nx-note { (i18n::t_with(l, "automation.version", &[("version", a.version.to_string())])) }
                    @if !a.enabled { span.nx-tag { (i18n::t(l, "automation.off")) } }
                    form.nx-inline hx-patch={ (address) "/enabled" } {
                        input type="hidden" name="_csrf" value=(csrf);
                        input type="hidden" name="rev" value=(a.rev);
                        input type="hidden" name="enabled" value=(if a.enabled { "0" } else { "1" });
                        button type="submit" {
                            @if a.enabled { (i18n::t(l, "automation.switch_off")) } @else { (i18n::t(l, "automation.switch_on")) }
                        }
                    }
                    @if i > 0 {
                        form.nx-inline.nx-inline-next hx-post={ (base) "/automations/order" } {
                            input type="hidden" name="_csrf" value=(csrf);
                            @for (j, name) in names.iter().enumerate() {
                                @let name = if j == i - 1 { names[i] } else if j == i { names[i - 1] } else { name };
                                input type="hidden" name="order" value=(name);
                            }
                            button type="submit" aria-label=(i18n::t(l, "automation.earlier")) { "↑" }
                        }
                    }
                }
            }
        }
        p { a.nx-automation-new href={ (base) "/automations?new=1" } { (i18n::t(l, "automation.new")) } }
    }
}

struct Editor<'a> {
    place: &'a Place<'a>,
    l: Locale,
    /// The control that was wrong, marked.
    wrong: Option<&'a str>,
}

impl Editor<'_> {
    /// (internal name, name) of the fields a value can be made of: those
    /// of the table, and each as it was before the change.
    fn value_fields(&self) -> Vec<(String, String)> {
        let l = self.l;
        let fields = usable(self.place.table);
        let mut out: Vec<(String, String)> = fields
            .iter()
            .map(|f| (f.internal_name.clone(), f.name.clone()))
            .collect();
        out.extend(fields.iter().map(|f| {
            (
                format!("{OLD}{}", f.internal_name),
                i18n::t_with(l, "automation.before", &[("field", f.name.clone())]),
            )
        }));
        out
    }

    fn field_select(&self, name: &str, fields: &[&Field], chosen: &str) -> Markup {
        html! {
            select name=(name) aria-label=(i18n::t(self.l, "formula.field")) aria-invalid=[(self.wrong == Some(name)).then_some("true")] {
                option value="" {}
                @for f in fields {
                    option value=(f.internal_name) selected[f.internal_name == chosen] { (f.name) }
                }
            }
        }
    }

    /// The table the fields an action sets belong to.
    fn target(&self, step: &StepDraft) -> Option<&Table> {
        let catalog = &self.place.inside.catalog;
        match step.kind {
            "set_field" => Some(self.place.table),
            "create_record" => catalog
                .table(&step.table)
                .filter(|t| t.state == TableState::Active),
            "update_linked" => self
                .place
                .table
                .active_fields()
                .find(|f| f.internal_name == step.link)
                .and_then(|f| f.link.as_ref())
                .and_then(|link| catalog.table_by_id(link.target_tbl_id)),
            _ => None,
        }
    }

    fn sets(&self, k: usize, step: &StepDraft, values: &formula::Form) -> Markup {
        let l = self.l;
        let Some(target) = self.target(step) else {
            return html! {};
        };
        let fields: Vec<&Field> = usable(target)
            .into_iter()
            .filter(|f| step.kind != "create_record" || f.internal_name != step.link)
            .collect();
        html! {
            @for (j, set) in step.sets.iter().enumerate() {
                @let at = format!("a.{k}.s.{j}");
                div.nx-automation-set {
                    (self.field_select(&format!("{at}.f"), &fields, &set.field))
                    select name={ (at) ".m" } aria-label=(i18n::t(l, "automation.mode")) {
                        @for mode in [Mode::Set, Mode::Add, Mode::Subtract] {
                            option value=(match mode { Mode::Set => "set", Mode::Add => "add", Mode::Subtract => "subtract" })
                                selected[mode == set.mode] { (mode_label(l, mode)) }
                        }
                    }
                    (values.node(&format!("{at}.v"), &set.value))
                    button type="submit" name="do" value={ "set_drop." (k) "." (j) } aria-label=(i18n::t(l, "formula.remove")) { "×" }
                }
            }
            @if step.sets.len() < ASSIGNS_MAX {
                button type="submit" name="do" value={ "set_more." (k) } { (i18n::t(l, "automation.set_more")) }
            }
        }
    }

    /// The print layouts of the table, to choose one of; for a mail
    /// "none" is a choice.
    fn print_select(&self, k: usize, step: &StepDraft) -> Markup {
        let l = self.l;
        let name = format!("a.{k}.print");
        let none = step.kind == "send_mail";
        html! {
            label.nx-field {
                span.nx-field-label {
                    @if none { (i18n::t(l, "automation.attach")) } @else { (i18n::t(l, "automation.print")) }
                }
                select name=(name) aria-invalid=[(self.wrong == Some(name.as_str())).then_some("true")] {
                    option value="" { @if none { (i18n::t(l, "automation.no_pdf")) } }
                    @for p in self.place.inside.catalog.prints(self.place.table.id) {
                        option value=(p.internal_name) selected[p.internal_name == step.print] { (p.name) }
                    }
                }
            }
        }
    }

    /// A mail: its recipients, subject and text in both languages, and
    /// the PDF that goes with it.
    fn mail(&self, k: usize, step: &StepDraft) -> Markup {
        let l = self.l;
        let at = format!("a.{k}");
        let table = self.place.table;
        let of = |ty: FieldType| -> Vec<&Field> {
            table.active_fields().filter(|f| f.ty == ty).collect()
        };
        let (emails, users) = (of(FieldType::Email), of(FieldType::User));
        let names: Vec<String> = usable(table)
            .iter()
            .map(|f| format!("{{{}}}", f.internal_name))
            .collect();
        html! {
            fieldset.nx-automation-recipients {
                legend { (i18n::t(l, "automation.recipients")) }
                @for (j, r) in step.to.iter().enumerate() {
                    @let here = format!("{at}.r.{j}");
                    div.nx-automation-recipient {
                        select name={ (here) ".k" } aria-label=(i18n::t(l, "automation.recipient_kind")) {
                            @for kind in RECIPIENT_KINDS {
                                option value=(kind) selected[kind == r.kind] { (recipient_label(l, kind)) }
                            }
                        }
                        @match r.kind {
                            "field" => (self.field_select(&format!("{here}.v"), &emails, &r.value)),
                            "user" => (self.field_select(&format!("{here}.v"), &users, &r.value)),
                            "role" => {
                                select name={ (here) ".v" } aria-label=(i18n::t(l, "automation.to_role")) {
                                    @for (role, key) in [("admin", "member.role.admin"), ("editor", "member.role.editor"), ("viewer", "member.role.viewer")] {
                                        option value=(role) selected[role == r.value] { (i18n::message(l, key, &[]).unwrap_or_default()) }
                                    }
                                    @if !["admin", "editor", "viewer"].contains(&r.value.as_str()) && !r.value.is_empty() {
                                        option value=(r.value) selected { (r.value) }
                                    }
                                }
                            }
                            _ => input type="email" name={ (here) ".v" } value=(r.value) aria-label=(i18n::t(l, "automation.to_address"))
                                aria-invalid=[(self.wrong == Some(&format!("{here}.v"))).then_some("true")];
                        }
                        @if step.to.len() > 1 {
                            button type="submit" name="do" value={ "to_drop." (k) "." (j) } aria-label=(i18n::t(l, "formula.remove")) { "×" }
                        }
                    }
                }
                @if step.to.len() < RECIPIENTS_MAX {
                    button type="submit" name="do" value={ "to_more." (k) } { (i18n::t(l, "automation.to_more")) }
                }
            }
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "automation.subject")) }
                input type="text" name={ (at) ".subj" } value=(step.subject) maxlength="200";
            }
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "automation.text")) }
                textarea name={ (at) ".text" } rows="5" { (step.text) }
            }
            p.nx-note { (i18n::t_with(l, "automation.placeholders", &[("names", names.join(" "))])) }
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "automation.subject_other")) }
                input type="text" name={ (at) ".subj_other" } value=(step.subject_other) maxlength="200";
            }
            label.nx-field {
                span.nx-field-label { (i18n::t(l, "automation.text_other")) }
                textarea name={ (at) ".text_other" } rows="5" { (step.text_other) }
            }
            (self.print_select(k, step))
        }
    }

    fn step(&self, k: usize, step: &StepDraft, count: usize, values: &formula::Form) -> Markup {
        let l = self.l;
        let inside = self.place.inside;
        let at = format!("a.{k}");
        let links: Vec<&Field> = self
            .place
            .table
            .active_fields()
            .filter(|f| f.ty.is_link() && f.link.is_some())
            .collect();
        html! {
            fieldset.nx-view-part.nx-automation-step data-kind=(step.kind) {
                legend { (i18n::t_with(l, "automation.step", &[("n", (k + 1).to_string())])) }
                select name={ (at) ".do" } aria-label=(i18n::t(l, "automation.step_kind")) {
                    @for kind in KINDS {
                        option value=(kind) selected[kind == step.kind] { (kind_label(l, kind)) }
                    }
                }
                @match step.kind {
                    "create_record" => {
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "automation.table")) }
                            select name={ (at) ".table" } aria-invalid=[(self.wrong == Some(&format!("{at}.table"))).then_some("true")] {
                                option value="" {}
                                @for t in inside.catalog.tables().iter().filter(|t| t.state == TableState::Active) {
                                    option value=(t.internal_name) selected[t.internal_name == step.table] { (t.name) }
                                }
                            }
                        }
                        @if let Some(target) = self.target(step) {
                            @let back: Vec<&Field> = target.active_fields()
                                .filter(|f| f.ty == FieldType::LinkOne && f.link.as_ref().is_some_and(|l| l.target_tbl_id == self.place.table.id))
                                .collect();
                            label.nx-field {
                                span.nx-field-label { (i18n::t(l, "automation.linked_by")) }
                                select name={ (at) ".link" } {
                                    option value="" { (i18n::t(l, "automation.not_linked")) }
                                    @for f in back {
                                        option value=(f.internal_name) selected[f.internal_name == step.link] { (f.name) }
                                    }
                                }
                            }
                        }
                        (self.sets(k, step, values))
                    }
                    "update_linked" => {
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "automation.through")) }
                            (self.field_select(&format!("{at}.link"), &links, &step.link))
                        }
                        (self.sets(k, step, values))
                    }
                    "delete_record" => {
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "automation.which")) }
                            select name={ (at) ".link" } {
                                option value="" { (i18n::t(l, "automation.this_record")) }
                                @for f in &links {
                                    option value=(f.internal_name) selected[f.internal_name == step.link] {
                                        (i18n::t_with(l, "automation.linked_records", &[("field", f.name.clone())]))
                                    }
                                }
                            }
                        }
                    }
                    "send_mail" => (self.mail(k, step)),
                    "run_script" => {
                        @let scripts: Vec<_> = inside.catalog.scripts(self.place.table.app_id)
                            .filter(|s| s.kind == "server" && s.published > 0)
                            .collect();
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "automation.script")) }
                            select name={ (at) ".script" } aria-invalid=[(self.wrong == Some(&format!("{at}.script"))).then_some("true")] {
                                option value="" {}
                                @for script in &scripts {
                                    option value=(script.internal_name) selected[script.internal_name == step.script] { (script.name) }
                                }
                            }
                        }
                        @if scripts.is_empty() {
                            p.nx-note { (i18n::t(l, "automation.no_scripts")) }
                        }
                    }
                    "call_webhook" => {
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "automation.webhook")) }
                            select name={ (at) ".webhook" } aria-invalid=[(self.wrong == Some(&format!("{at}.webhook"))).then_some("true")] {
                                option value="" {}
                                @for hook in inside.catalog.webhooks() {
                                    option value=(hook.internal_name) selected[hook.internal_name == step.webhook] { (hook.name) }
                                }
                            }
                        }
                        @if inside.catalog.webhooks().is_empty() {
                            p.nx-note { (i18n::t(l, "automation.no_webhooks")) }
                        }
                    }
                    "call_connection" => {
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "automation.connection_action")) }
                            select name={ (at) ".call" } aria-invalid=[(self.wrong == Some(&format!("{at}.call"))).then_some("true")] {
                                option value="" {}
                                @for c in inside.catalog.connections() {
                                    @for a in &c.def.actions {
                                        @let value = format!("{}/{}", c.internal_name, a.name);
                                        option value=(value) selected[value == step.call] { (c.name) " — " (a.name) }
                                    }
                                }
                            }
                        }
                        @if inside.catalog.connections().iter().all(|c| c.def.actions.is_empty()) {
                            p.nx-note { (i18n::t(l, "automation.no_connections")) }
                        }
                    }
                    "attach_pdf" => {
                        (self.print_select(k, step))
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "automation.keep_in")) }
                            @let files: Vec<&Field> = self.place.table.active_fields()
                                .filter(|f| matches!(f.ty, FieldType::File | FieldType::Files))
                                .collect();
                            (self.field_select(&format!("{at}.field"), &files, &step.field))
                        }
                    }
                    "refuse" => {
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "automation.message")) }
                            textarea name={ (at) ".msg" } rows="2" maxlength="500" { (step.message) }
                        }
                        label.nx-field {
                            span.nx-field-label { (i18n::t(l, "automation.message_other")) }
                            textarea name={ (at) ".msg_other" } rows="2" maxlength="500" { (step.other) }
                        }
                    }
                    _ => (self.sets(k, step, values)),
                }
                div.nx-automation-step-buttons {
                    @if k > 0 {
                        button type="submit" name="do" value={ "step_up." (k) } aria-label=(i18n::t(l, "automation.earlier")) { "↑" }
                    }
                    @if count > 1 {
                        button type="submit" name="do" value={ "step_drop." (k) } { (i18n::t(l, "automation.step_drop")) }
                    }
                }
            }
        }
    }

    fn form(
        &self,
        draft: &Draft,
        problem: Option<&str>,
        versions: &[(AutomationVersion, String)],
    ) -> Markup {
        let l = self.l;
        let place = self.place;
        let inside = place.inside;
        let base = place.base();
        let value_fields = self.value_fields();
        let values = formula::Form {
            l,
            fields: &value_fields,
            wrong: self.wrong,
        };
        // A test compares with the fields as they are now.
        let now_fields: Vec<(String, String)> = value_fields
            .iter()
            .filter(|(n, _)| !n.starts_with(OLD))
            .cloned()
            .collect();
        let tests = formula::Form {
            l,
            fields: &now_fields,
            wrong: self.wrong,
        };
        let fields = usable(place.table);
        let save = if draft.editing.is_empty() {
            (format!("{base}/automations"), "post")
        } else {
            (format!("{base}/automations/{}", draft.editing), "put")
        };
        let zone = zone(inside);
        html! {
            section #nx-automation {
                form.nx-form.nx-automation hx-post={ (base) "/automation-form" } hx-trigger="change, submit" hx-sync="this:replace" hx-target="#nx-automation" hx-swap="outerHTML" {
                    (form_start(&inside.principal.csrf(), &Problems::none()))
                    input type="hidden" name="editing" value=(draft.editing);
                    input type="hidden" name="rev" value=(draft.rev);
                    @if let Some(problem) = problem {
                        p.nx-message-error role="alert" { (problem) }
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "form.name")) }
                        input type="text" name="name" value=(draft.name) required maxlength="200";
                    }
                    label.nx-field {
                        span.nx-field-label { (i18n::t(l, "form.internal_name")) }
                        input type="text" name="internal_name" value=(draft.internal_name) maxlength="63";
                    }
                    fieldset.nx-view-part {
                        legend { (i18n::t(l, "automation.when")) }
                        select name="on" aria-label=(i18n::t(l, "automation.how")) {
                            option value="record" selected[!draft.schedule] { (i18n::t(l, "automation.on_changes")) }
                            option value="schedule" selected[draft.schedule] { (i18n::t(l, "automation.on_schedule")) }
                        }
                        @if draft.schedule {
                            label.nx-field {
                                span.nx-field-label { (i18n::t(l, "automation.cron")) }
                                input type="text" name="cron" value=(draft.cron) placeholder="0 6 * * 1-5" maxlength="100";
                            }
                            p.nx-note { (i18n::t(l, "automation.cron_hint")) }
                            label.nx-field {
                                span.nx-field-label { (i18n::t(l, "account.time_zone")) }
                                input type="text" name="tz" value=(draft.time_zone) maxlength="64";
                            }
                            p.nx-note { (i18n::t(l, "automation.schedule_hint")) }
                        }
                        @for event in Event::ALL.into_iter().filter(|_| !draft.schedule) {
                            label.nx-check {
                                input type="checkbox" name={ "ev." (event.as_str()) } value="1" checked[draft.events.contains(&event)];
                                span { (event_label(l, event)) }
                            }
                        }
                        @if draft.events.contains(&Event::Update) && !draft.schedule {
                            p.nx-note { (i18n::t(l, "automation.watch")) }
                            @for f in &fields {
                                label.nx-check {
                                    input type="checkbox" name="watch" value=(f.internal_name) checked[draft.watch.contains(&f.internal_name)];
                                    span { (f.name) }
                                }
                            }
                        }
                    }
                    fieldset.nx-view-part.nx-automation-condition {
                        legend { (i18n::t(l, "automation.condition")) }
                        @if let Some(raw) = &draft.raw {
                            input type="hidden" name="c.raw" value=(URL_SAFE_NO_PAD.encode(raw.to_string()));
                            p.nx-note { (i18n::t(l, "automation.condition_kept")) }
                            label.nx-check {
                                input type="checkbox" name="c.drop_raw" value="1";
                                span { (i18n::t(l, "rule.condition_drop")) }
                            }
                        }
                        @if draft.tests.is_empty() && draft.raw.is_none() {
                            p.nx-note { (i18n::t(l, "automation.always")) }
                        }
                        @if draft.tests.len() > 1 {
                            select name="c.any" aria-label=(i18n::t(l, "automation.all_or_any")) {
                                option value="0" selected[!draft.any] { (i18n::t(l, "automation.all")) }
                                option value="1" selected[draft.any] { (i18n::t(l, "automation.any")) }
                            }
                        }
                        @for (i, test) in draft.tests.iter().enumerate() {
                            div.nx-automation-test {
                                (self.field_select(&format!("c.{i}.f"), &fields, &test.field))
                                select name={ "c." (i) ".op" } aria-label=(i18n::t(l, "formula.test")) {
                                    @for t in TESTS {
                                        option value=(t) selected[t == test.op] { (test_label(l, t)) }
                                    }
                                }
                                @if !matches!(test.op, "empty" | "filled") {
                                    (tests.node(&format!("c.{i}.v"), &test.value))
                                }
                                button type="submit" name="do" value={ "cond_drop." (i) } aria-label=(i18n::t(l, "formula.remove")) { "×" }
                            }
                        }
                        @if draft.tests.len() < TESTS_MAX {
                            button type="submit" name="do" value="cond_more" { (i18n::t(l, "automation.test_more")) }
                        }
                    }
                    @for (k, step) in draft.steps.iter().enumerate() {
                        (self.step(k, step, draft.steps.len(), &values))
                    }
                    @if draft.steps.len() < ACTIONS_MAX {
                        p { button type="submit" name="do" value="step_more" { (i18n::t(l, "automation.step_more")) } }
                    }
                    label.nx-field hidden[draft.schedule] {
                        span.nx-field-label { (i18n::t(l, "automation.run_as")) }
                        select name="run_as" {
                            option value="writer" selected[draft.run_as == RunAs::Writer] { (i18n::t(l, "automation.as_writer")) }
                            option value="automation" selected[draft.run_as == RunAs::Automation] { (i18n::t(l, "automation.as_automation")) }
                        }
                    }
                    @if save.1 == "post" {
                        button.nx-automation-save type="submit" hx-post=(save.0) hx-target="#nx-automation" hx-swap="outerHTML" { (i18n::t(l, "form.save")) }
                    } @else {
                        button.nx-automation-save type="submit" hx-put=(save.0) hx-target="#nx-automation" hx-swap="outerHTML" { (i18n::t(l, "form.save")) }
                    }
                }
                @if !draft.editing.is_empty() {
                    form.nx-form hx-delete={ (base) "/automations/" (draft.editing) } {
                        button.nx-danger type="submit" { (i18n::t(l, "automation.delete")) }
                    }
                }
                @if !versions.is_empty() {
                    h2 { (i18n::t(l, "automation.versions")) }
                    ol.nx-automation-versions reversed {
                        @for (v, by) in versions {
                            li data-version=(v.version) {
                                (i18n::t_with(l, "automation.saved", &[
                                    ("version", v.version.to_string()),
                                    ("name", v.name.clone()),
                                    ("who", by.clone()),
                                    ("when", format::instant(l, v.saved_at, zone)),
                                ]))
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The latest runs of an automation, from its execution log (plan 6.1c).
fn runs_markup(place: &Place, runs: &[AutomationRun]) -> Markup {
    let l = place.inside.visitor.locale;
    let zone = zone(place.inside);
    html! {
        section.nx-automation-runs {
            h2 { (i18n::t(l, "automation.runs")) }
            @if runs.is_empty() {
                p.nx-note { (i18n::t(l, "automation.no_runs")) }
            } @else {
                table.nx-table {
                    thead { tr {
                        th { (i18n::t(l, "automation.run_when")) }
                        th { (i18n::t(l, "automation.run_who")) }
                        th { (i18n::t(l, "automation.run_record")) }
                        th { (i18n::t(l, "automation.run_outcome")) }
                        th { (i18n::t(l, "automation.run_duration")) }
                    } }
                    tbody {
                        @for run in runs {
                            tr data-outcome=(run.outcome) data-version=(run.version) {
                                td { (format::instant(l, run.ran_at, zone)) }
                                td { (run.ran_by.clone().unwrap_or_else(|| i18n::t(l, "automation.someone"))) }
                                td { @if let Some(record) = run.record { "#" (record) } }
                                td {
                                    span.nx-tag {
                                        @match run.outcome.as_str() {
                                            "done" => (i18n::t(l, "automation.outcome_done")),
                                            "refused" => (i18n::t(l, "automation.outcome_refused")),
                                            _ => (i18n::t(l, "automation.outcome_failed")),
                                        }
                                    }
                                    @if let Some(code) = &run.code {
                                        @let params: Vec<(&str, String)> = run.params.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
                                        " " (i18n::message(l, &format!("error.{code}"), &params).unwrap_or_else(|| code.clone()))
                                    }
                                }
                                td { (i18n::t_with(l, "automation.duration", &[("ms", format::integer(l, i64::from(run.duration_ms)))])) }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn editor_page(
    place: &Place,
    draft: &Draft,
    versions: &[(AutomationVersion, String)],
    runs: Option<&[AutomationRun]>,
) -> Markup {
    let l = place.inside.visitor.locale;
    let title = if draft.editing.is_empty() {
        i18n::t(l, "automation.new")
    } else {
        draft.name.clone()
    };
    html! {
        h1 { (title) }
        p { a href={ (place.base()) "/automations" } { (i18n::t_with(l, "automation.title", &[("table", place.table.name.clone())])) } }
        (Editor { place, l, wrong: None }.form(draft, None, versions))
        @if let Some(runs) = runs { (runs_markup(place, runs)) }
    }
}

/// `GET …/automations` — the list, or with `?new=1` the editor of a new one.
pub async fn list(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    Query(query): Query<Vec<(String, String)>>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let l = inside.visitor.locale;
    let title = i18n::t_with(
        l,
        "automation.title",
        &[("table", place.table.name.clone())],
    );
    let content = if sent(&query, "new").is_some() {
        editor_page(&place, &Draft::new(), &[], None)
    } else {
        list_content(&place)
    };
    inside.page(&title, Some(&app), content, None)
}

/// How many runs the editor shows.
const RUNS_SHOWN: i64 = 50;

/// The versions of an automation, with the names of who saved them.
async fn versions(
    state: &AppState,
    inside: &Inside,
    table: &str,
    automation: &str,
) -> Result<Vec<(AutomationVersion, String)>, Error> {
    let mut tx = inside.principal.begin(&state.db).await?;
    let records = Records::open(&mut tx, &inside.plain, table).await?;
    let found = records.automation_versions(&mut tx, automation).await?;
    let people = records.people(&mut tx).await?;
    Ok(found
        .into_iter()
        .map(|v| {
            let by = v
                .saved_by
                .and_then(|id| people.iter().find(|p| p.id == id))
                .map_or_else(
                    || i18n::t(inside.visitor.locale, "automation.someone"),
                    |p| p.name.clone(),
                );
            (v, by)
        })
        .collect())
}

/// `GET …/automations/{automation}` — the editor.
pub async fn show(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, name)): Path<(String, String, String, String)>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let l = inside.visitor.locale;
    // The names as loaded: the editor edits the main language.
    let Some(automation) = inside.plain.automation(place.table.id, &name) else {
        return respond(
            &Error::new(ErrorKind::NotFound, "automation.not_found"),
            &inside.visitor,
        );
    };
    let Some(def) = automation.definition() else {
        return respond(
            &Error::new(ErrorKind::NotFound, "automation.not_found"),
            &inside.visitor,
        );
    };
    let draft = draft_of(automation, &def, l);
    let versions = match versions(&state, &inside, &table, &name).await {
        Ok(v) => v,
        Err(e) => return respond(&e, &inside.visitor),
    };
    let runs = async {
        let mut tx = inside.principal.begin(&state.db).await?;
        let records = Records::open(&mut tx, &inside.plain, &table).await?;
        records.automation_runs(&mut tx, &name, RUNS_SHOWN).await
    }
    .await;
    let runs = match runs {
        Ok(runs) => runs,
        Err(e) => return respond(&e, &inside.visitor),
    };
    inside.page(
        &automation.name,
        Some(&app),
        editor_page(&place, &draft, &versions, Some(&runs)),
        None,
    )
}

/// `POST …/automation-form` — the editor after a change of its controls.
pub async fn rebuild(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    builder!(state, session, ws, app, table => inside, place);
    let draft = read(&pairs);
    let editor = Editor {
        place: &place,
        l: inside.visitor.locale,
        wrong: None,
    };
    formula::fragment(StatusCode::OK, editor.form(&draft, None, &[]))
}

/// Saves the editor's automation: a new one (POST `…/automations`) or the
/// next version of one (PUT `…/automations/{automation}`).
async fn store(
    state: AppState,
    session: SessionTx,
    ws: String,
    app: String,
    table: String,
    pairs: Vec<(String, String)>,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let l = inside.visitor.locale;
    let draft = read(&pairs);
    let editor = |status: StatusCode, problem: &str, wrong: Option<&str>| {
        let form = Editor {
            place: &place,
            l,
            wrong,
        }
        .form(&draft, Some(problem), &[]);
        formula::fragment(status, form)
    };
    let def = match def_of(&draft, l, other_language(&inside)) {
        Ok(def) => def,
        Err(wrong) => {
            return editor(
                StatusCode::UNPROCESSABLE_ENTITY,
                &i18n::t(l, "automation.incomplete"),
                Some(&wrong),
            );
        }
    };
    let input = AutomationInput {
        name: draft.name.clone(),
        internal_name: draft.internal_name.clone(),
        run_as: draft.run_as,
        def,
    };
    let saved = async {
        let records = Records::open(&mut tx, &inside.plain, &table).await?;
        let name = if draft.editing.is_empty() {
            records.create_automation(&mut tx, &input).await?
        } else {
            records
                .update_automation(&mut tx, &draft.editing, draft.rev, &input)
                .await?
        };
        tx.commit().await.map_err(Error::internal)?;
        Ok::<_, Error>(name)
    }
    .await;
    match saved {
        Ok(name) => page::go(
            &inside.visitor,
            &format!("{}/automations/{name}", place.base()),
        ),
        Err(e) if Problems::belongs_in_form(&e) => {
            let problems = Problems::of(&e, &inside.visitor);
            let problem = problems
                .field("definition")
                .or(problems.field("name"))
                .or(problems.field("internal_name"))
                .map(str::to_string)
                .or(problems.general.clone())
                .unwrap_or_else(|| i18n::t(l, "automation.incomplete"));
            let status =
                StatusCode::from_u16(e.status()).unwrap_or(StatusCode::UNPROCESSABLE_ENTITY);
            editor(status, &problem, None)
        }
        Err(e) => respond(&e, &inside.visitor),
    }
}

/// `POST …/automations` — a new automation from the editor.
pub async fn create(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    store(state, session, ws, app, table, pairs).await
}

/// `PUT …/automations/{automation}` — the editor's automation as its next version.
pub async fn save(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, name)): Path<(String, String, String, String)>,
    axum::Form(mut pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    // The address says which automation is saved.
    pairs.retain(|(n, _)| n != "editing");
    pairs.push(("editing".into(), name));
    store(state, session, ws, app, table, pairs).await
}

/// A change of the list.
enum ListChange {
    Enable { name: String, rev: i64, on: bool },
    Order(Vec<String>),
    Delete(String),
}

/// Runs a change of the list and goes back to it.
async fn on_list(
    state: AppState,
    session: SessionTx,
    ws: String,
    app: String,
    table: String,
    change: ListChange,
) -> Response {
    let (inside, mut tx) = match Inside::open_with_tx(&state, session, &ws).await {
        Ok(opened) => opened,
        Err(answer) => return *answer,
    };
    let place = match place(&inside, &app, &table, false) {
        Ok(place) => place,
        Err(answer) => return *answer,
    };
    if !inside.admin() {
        return inside.forbidden();
    }
    let done = async {
        let records = Records::open(&mut tx, &inside.plain, &table).await?;
        match &change {
            ListChange::Enable { name, rev, on } => {
                records.enable_automation(&mut tx, name, *rev, *on).await?
            }
            ListChange::Order(names) => records.order_automations(&mut tx, names).await?,
            ListChange::Delete(name) => records.delete_automation(&mut tx, name).await?,
        }
        tx.commit().await.map_err(Error::internal)
    }
    .await;
    match done {
        Ok(()) => page::go(&inside.visitor, &format!("{}/automations", place.base())),
        Err(e) => respond(&e, &inside.visitor),
    }
}

#[derive(Deserialize)]
pub struct Enabled {
    rev: i64,
    enabled: String,
}

/// `PATCH …/automations/{automation}/enabled` — on or off.
pub async fn enable(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, name)): Path<(String, String, String, String)>,
    axum::Form(form): axum::Form<Enabled>,
) -> Response {
    let change = ListChange::Enable {
        name,
        rev: form.rev,
        on: form.enabled == "1",
    };
    on_list(state, session, ws, app, table, change).await
}

/// `POST …/automations/order` — the order in which they run.
pub async fn order(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table)): Path<(String, String, String)>,
    axum::Form(pairs): axum::Form<Vec<(String, String)>>,
) -> Response {
    let names = pairs
        .into_iter()
        .filter(|(n, _)| n == "order")
        .map(|(_, v)| v)
        .collect();
    on_list(state, session, ws, app, table, ListChange::Order(names)).await
}

/// `DELETE …/automations/{automation}`.
pub async fn delete(
    State(state): State<AppState>,
    session: SessionTx,
    Path((ws, app, table, name)): Path<(String, String, String, String)>,
) -> Response {
    on_list(state, session, ws, app, table, ListChange::Delete(name)).await
}

/// The handler of [`no50kyear_records::hooks::SCHEDULED_JOB`] (plan 6.4a):
/// as the user of the job (whoever saved the automation last), the table
/// opened and the automation run by `Records::run_scheduled` — in one
/// transaction. An automation that is gone or off does nothing; one that
/// cannot run fails for good, and says why on the job page and in its log.
pub fn scheduled_job(
    catalog: std::sync::Arc<no50kyear_catalog::CatalogCache>,
) -> impl Fn(
    no50kyear_jobs::Job,
    no50kyear_jobs::Context,
) -> std::pin::Pin<Box<dyn Future<Output = no50kyear_jobs::Outcome> + Send>>
+ Send
+ Sync
+ 'static {
    move |job, ctx| {
        let catalog = catalog.clone();
        Box::pin(async move {
            let pool = ctx.db.app.clone();
            no50kyear_records::hooks::logging(pool, scheduled(&catalog, job, ctx)).await
        })
    }
}

async fn scheduled(
    cache: &no50kyear_catalog::CatalogCache,
    job: no50kyear_jobs::Job,
    ctx: no50kyear_jobs::Context,
) -> no50kyear_jobs::Outcome {
    use no50kyear_jobs::Failure;
    let failure = |e: Error| match e.kind {
        ErrorKind::Internal => Failure::retry(e.code),
        _ => Failure::permanent(e.code),
    };
    let (Some(workspace), Some(id)) = (job.workspace_id, job.payload["automation"].as_i64()) else {
        return Err(Failure::permanent("the payload names no automation"));
    };
    let mut tx = ctx.begin().await?;
    let catalog = cache.get(&mut tx, workspace).await.map_err(failure)?;
    let Some(automation) = catalog
        .tables()
        .iter()
        .flat_map(|t| catalog.automations(t.id))
        .find(|a| a.id == id && a.enabled)
    else {
        return Ok(());
    };
    let Some(table) = catalog
        .table_by_id(automation.tbl_id)
        .filter(|t| t.state == TableState::Active)
    else {
        return Ok(());
    };
    let records = Records::open(&mut tx, &catalog, &table.internal_name)
        .await
        .map_err(failure)?;
    let count = records
        .run_scheduled(&mut tx, automation)
        .await
        .map_err(failure)?;
    sqlx::query("UPDATE meta.job SET result = $2 WHERE id = $1")
        .bind(job.id)
        .bind(serde_json::json!({ "records": count }))
        .execute(&mut *tx)
        .await
        .map_err(Failure::retry)?;
    tx.commit().await.map_err(Failure::retry)
}
