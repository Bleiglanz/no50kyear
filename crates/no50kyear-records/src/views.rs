// SPDX-License-Identifier: MIT OR Apache-2.0

//! Saved views of a table: made, changed, ordered and deleted by the
//! administrators of the workspace (package 2.4).
//!
//! A view is a row of `meta.view`, written on the caller's request
//! transaction: row-level security lets administrators write and members
//! read (ADR 6 §4). The definition is checked against the catalog before it
//! is stored: its fields exist, its filter is an expression, its order,
//! groups and aggregates fit the types. After a write the change is
//! announced, so that cached catalogs are dropped.

use crate::{Records, forbidden, groupable, internal, sortable};
use no50kyear_core::catalog::{
    COMPUTED_MAX, ComputedColumn, FieldType, VIEW_FREEZE_MAX, VIEW_GROUP_MAX, VIEW_SORT_MAX,
    ViewDef, internal_name_from, is_internal_name,
};
use no50kyear_core::document::encode;
use no50kyear_core::error::{Error, ErrorKind, FieldError};
use sqlx::PgConnection;

/// Most saved views a table can have.
pub const VIEWS_MAX: i64 = 100;
/// Narrowest and widest a column can be made, in pixels.
pub const WIDTH_RANGE: std::ops::RangeInclusive<u32> = 40..=2000;

/// What a view is made or changed with.
#[derive(Debug, Clone, Default)]
pub struct ViewInput {
    pub name: String,
    /// Empty: made from the name (for a new view) or left as it is.
    pub internal_name: String,
    pub def: ViewDef,
}

fn no_view() -> Error {
    Error::new(ErrorKind::NotFound, "view.not_found")
}

fn one(_field: &str, problem: FieldError) -> Error {
    Error::not_valid(vec![problem])
}

/// Whether the values of a field of this type can be the columns of a
/// board: one of few values per record, each with a name.
pub fn board_field(ty: FieldType) -> bool {
    matches!(ty, FieldType::Choice | FieldType::User | FieldType::LinkOne)
}

/// Whether a field of this type can say where a record stands in a calendar.
pub fn calendar_field(ty: FieldType) -> bool {
    matches!(
        ty,
        FieldType::Date | FieldType::Datetime | FieldType::Appointment
    )
}

/// The calculated columns of a view (release 1.3, PROGRESS Q167 (5)), ready
/// to be worked out for each record of a page: by the Rust evaluator, from
/// the fields the caller reads — a formula that names another field gives
/// nothing. Nothing of it reaches SQL.
pub struct ViewFormulas {
    table: String,
    types: no50kyear_core::expr::Types,
    ctx: no50kyear_core::expr::Ctx,
    /// (field id, internal name) of what the formulas may read.
    fields: Vec<(i64, String)>,
    /// The label and the formula of each column; None: it does not read.
    columns: Vec<(String, Option<no50kyear_core::expr::Expr>)>,
}

/// What a calculated column shows in a record: its type and value, or
/// nothing where the formula cannot be worked out.
pub type Computed = Option<(no50kyear_core::expr::Ty, serde_json::Value)>;

impl ViewFormulas {
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        self.columns.iter().map(|(label, _)| label.as_str())
    }

    pub fn len(&self) -> usize {
        self.columns.len()
    }

    pub fn is_empty(&self) -> bool {
        self.columns.is_empty()
    }

    pub fn values(&self, record: &crate::Record) -> Vec<Computed> {
        let mut seen = no50kyear_core::expr::Record::default();
        for (id, name) in &self.fields {
            seen.fields
                .insert(name.clone(), record.value(*id).to_json());
        }
        let eval = no50kyear_core::expr::Eval {
            types: &self.types,
            ctx: &self.ctx,
        };
        self.columns
            .iter()
            .map(|(_, formula)| {
                formula
                    .as_ref()
                    .and_then(|f| eval.value_of(f, &seen, &self.table).ok())
                    .filter(|(_, v)| !v.is_null())
            })
            .collect()
    }
}

/// Whether a value of this type is shown as it is: a text, a number, a
/// truth value, a day, a time or a moment. Choices, people, links,
/// locations and appointments hold ids or parts that need names, so a
/// calculated column of a view neither reads nor gives them.
pub fn shown_plainly(ty: no50kyear_core::expr::Ty) -> bool {
    use no50kyear_core::expr::Ty;
    matches!(
        ty,
        Ty::Text | Ty::Number | Ty::Bool | Ty::Date | Ty::Time | Ty::Datetime
    )
}

impl Records<'_> {
    /// The types the formulas of a view may read: the readable fields with
    /// a value of their own and a type shown as it is.
    fn formula_fields(&self) -> (no50kyear_core::expr::Types, Vec<(i64, String)>) {
        let mut own = std::collections::HashMap::new();
        let mut fields = Vec::new();
        for field in self.readable() {
            if field.physical_column.is_none() {
                continue;
            }
            let Some(ty) = no50kyear_core::expr::Ty::of(field.ty).filter(|t| shown_plainly(*t))
            else {
                continue;
            };
            own.insert(
                field.internal_name.clone(),
                no50kyear_core::expr::FieldType { ty, target: None },
            );
            fields.push((field.id, field.internal_name.clone()));
        }
        (
            std::collections::HashMap::from([(self.table.internal_name.clone(), own)]),
            fields,
        )
    }

    /// The calculated columns of a view for this caller, with the user,
    /// day and time zone their formulas see.
    pub async fn view_formulas(
        &self,
        conn: &mut PgConnection,
        computed: &[ComputedColumn],
    ) -> Result<ViewFormulas, Error> {
        let (user, today, instant, tz): (Option<String>, Option<String>, String, Option<String>) =
            sqlx::query_as(
                "SELECT meta.ctx_user()::text, meta.ctx_today()::text, \
                        to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), meta.ctx_time_zone()",
            )
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
        let (types, fields) = self.formula_fields();
        Ok(ViewFormulas {
            table: self.table.internal_name.clone(),
            types,
            ctx: no50kyear_core::expr::Ctx {
                user: user.unwrap_or_default(),
                roles: self.tokens.clone(),
                today: today.unwrap_or_else(|| instant[..10].to_string()),
                now: instant,
                tz: tz.unwrap_or_else(|| "UTC".into()),
            },
            fields,
            columns: computed
                .iter()
                .map(|c| {
                    (
                        c.label.clone(),
                        serde_json::from_value(c.formula.clone()).ok(),
                    )
                })
                .collect(),
        })
    }

    /// Whether a calculated column can be worked out: a label, and a
    /// formula of the fields the caller reads that gives a value of a type.
    fn computed_fits(&self, column: &ComputedColumn) -> bool {
        let label = column.label.trim();
        if label.is_empty() || label.chars().count() > 100 {
            return false;
        }
        let Ok(formula) =
            serde_json::from_value::<no50kyear_core::expr::Expr>(column.formula.clone())
        else {
            return false;
        };
        let (types, _) = self.formula_fields();
        let ctx = no50kyear_core::expr::Ctx {
            user: String::new(),
            roles: Vec::new(),
            today: "2026-01-01".into(),
            now: "2026-01-01T00:00:00Z".into(),
            tz: "UTC".into(),
        };
        let eval = no50kyear_core::expr::Eval {
            types: &types,
            ctx: &ctx,
        };
        eval.value_of(
            &formula,
            &no50kyear_core::expr::Record::default(),
            &self.table.internal_name,
        )
        .is_ok_and(|(ty, _)| shown_plainly(ty))
    }

    /// Checks a definition against the table as the caller sees it.
    /// `stored`: the calculated columns the view has now. They are not
    /// checked again: a field one of them names may be gone since, and the
    /// view must still be saved (such a column shows nothing).
    fn check_view(&self, def: &ViewDef, stored: &[ComputedColumn]) -> Result<(), Error> {
        let fields = self.readable();
        let known = |name: &str| fields.iter().copied().find(|f| f.internal_name == name);
        let mut problems = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        for column in &def.columns {
            if known(&column.field).is_none() || seen.contains(&column.field.as_str()) {
                problems.push(FieldError::new("columns", "view.column_not_valid"));
            }
            if column.width.is_some_and(|w| !WIDTH_RANGE.contains(&w)) {
                problems.push(FieldError::new("columns", "view.width_not_valid"));
            }
            seen.push(&column.field);
        }
        if def.computed.len() > COMPUTED_MAX
            || !def
                .computed
                .iter()
                .all(|c| stored.contains(c) || self.computed_fits(c))
        {
            problems.push(FieldError::new("computed", "view.computed_not_valid"));
        }
        if let Some(filter) = &def.filter
            && self.condition(filter).is_err()
        {
            problems.push(FieldError::new("filter", "view.filter_not_valid"));
        }
        if def.sort.len() > VIEW_SORT_MAX
            || def
                .sort
                .iter()
                .any(|key| known(&key.field).is_none_or(|f| !sortable(f.ty)))
        {
            problems.push(FieldError::new("sort", "view.sort_not_valid"));
        }
        if def.group.len() > VIEW_GROUP_MAX
            || def
                .group
                .iter()
                .any(|name| known(name).is_none_or(|f| !groupable(f.ty)))
        {
            problems.push(FieldError::new("group", "view.group_not_valid"));
        }
        if def
            .aggregates
            .iter()
            .any(|(name, aggregate)| known(name).is_none_or(|f| !aggregate.fits(f.ty)))
        {
            problems.push(FieldError::new("aggregates", "view.aggregate_not_valid"));
        }
        if let Some(board) = &def.board {
            if known(&board.by).is_none_or(|f| !board_field(f.ty)) {
                problems.push(FieldError::new("board_by", "view.board_field_not_valid"));
            }
            if board
                .sum
                .as_deref()
                .is_some_and(|name| known(name).is_none_or(|f| f.ty != FieldType::Number))
            {
                problems.push(FieldError::new("board_sum", "view.board_sum_not_valid"));
            }
        }
        if let Some(calendar) = &def.calendar {
            let start = known(&calendar.start).filter(|f| calendar_field(f.ty));
            if start.is_none() {
                problems.push(FieldError::new(
                    "calendar_start",
                    "view.calendar_field_not_valid",
                ));
            }
            // The end has the start's type: a move shifts both by the same days.
            // An appointment has its own end.
            if calendar.end.as_deref().is_some_and(|name| {
                known(name).is_none_or(|f| {
                    Some(f.ty) != start.map(|s| s.ty)
                        || name == calendar.start
                        || f.ty == FieldType::Appointment
                })
            }) {
                problems.push(FieldError::new(
                    "calendar_end",
                    "view.calendar_end_not_valid",
                ));
            }
            if calendar
                .color
                .as_deref()
                .is_some_and(|name| known(name).is_none_or(|f| f.ty != FieldType::Choice))
            {
                problems.push(FieldError::new(
                    "calendar_color",
                    "view.calendar_color_not_valid",
                ));
            }
            if def.board.is_some() {
                problems.push(FieldError::new("calendar_start", "view.calendar_and_board"));
            }
        }
        if let Some(gantt) = &def.gantt {
            let start = known(&gantt.start).filter(|f| calendar_field(f.ty));
            if start.is_none() {
                problems.push(FieldError::new("gantt_start", "view.gantt_start_not_valid"));
            }
            // As in a calendar: the end has the start's type, and an
            // appointment has its own.
            if gantt.end.as_deref().is_some_and(|name| {
                known(name).is_none_or(|f| {
                    Some(f.ty) != start.map(|s| s.ty)
                        || name == gantt.start
                        || f.ty == FieldType::Appointment
                })
            }) {
                problems.push(FieldError::new("gantt_end", "view.gantt_end_not_valid"));
            }
            if gantt
                .progress
                .as_deref()
                .is_some_and(|name| known(name).is_none_or(|f| f.ty != FieldType::Number))
            {
                problems.push(FieldError::new(
                    "gantt_progress",
                    "view.gantt_progress_not_valid",
                ));
            }
            // A list of many to many has no column: it is among the lists.
            let lists = self.link_lists();
            if gantt.depends.as_deref().is_some_and(|name| {
                known(name)
                    .or_else(|| lists.iter().copied().find(|f| f.internal_name == name))
                    .is_none_or(|f| !self.links_to_itself(f))
            }) {
                problems.push(FieldError::new(
                    "gantt_depends",
                    "view.gantt_depends_not_valid",
                ));
            }
            if gantt
                .group
                .as_deref()
                .is_some_and(|name| known(name).is_none_or(|f| !board_field(f.ty)))
            {
                problems.push(FieldError::new("gantt_group", "view.gantt_group_not_valid"));
            }
            if gantt
                .color
                .as_deref()
                .is_some_and(|name| known(name).is_none_or(|f| f.ty != FieldType::Choice))
            {
                problems.push(FieldError::new("gantt_color", "view.gantt_color_not_valid"));
            }
            // Release 1.2: milestones, baselines, the critical path.
            if gantt
                .milestone
                .as_deref()
                .is_some_and(|name| known(name).is_none_or(|f| f.ty != FieldType::Bool))
            {
                problems.push(FieldError::new(
                    "gantt_milestone",
                    "view.gantt_milestone_not_valid",
                ));
            }
            let start_ty = start.map(|s| s.ty);
            let baseline_fits = |name: &Option<String>| {
                name.as_deref().is_none_or(|name| {
                    known(name).is_some_and(|f| Some(f.ty) == start_ty && name != gantt.start)
                })
            };
            if !baseline_fits(&gantt.baseline_start)
                || !baseline_fits(&gantt.baseline_end)
                || (gantt.baseline_end.is_some() && gantt.baseline_start.is_none())
            {
                problems.push(FieldError::new(
                    "gantt_baseline",
                    "view.gantt_baseline_not_valid",
                ));
            }
            if gantt.critical && gantt.depends.is_none() {
                problems.push(FieldError::new(
                    "gantt_critical",
                    "view.gantt_critical_needs_depends",
                ));
            }
        }
        if let Some(map) = &def.map {
            if known(&map.location).is_none_or(|f| f.ty != FieldType::Location) {
                problems.push(FieldError::new(
                    "map_location",
                    "view.map_location_not_valid",
                ));
            }
            if map
                .color
                .as_deref()
                .is_some_and(|name| known(name).is_none_or(|f| f.ty != FieldType::Choice))
            {
                problems.push(FieldError::new("map_color", "view.map_color_not_valid"));
            }
        }
        // A gallery, a chart and a pivot (plan 5.2), a Gantt chart (7.1), a
        // map (7.2); a view is one kind.
        let kinds = [
            def.board.is_some(),
            def.calendar.is_some(),
            def.gallery.is_some(),
            def.chart.is_some(),
            def.pivot.is_some(),
            def.gantt.is_some(),
            def.map.is_some(),
        ];
        if kinds.iter().filter(|k| **k).count() > 1 {
            problems.push(FieldError::new("kind", "view.one_kind"));
        }
        if let Some(gallery) = &def.gallery
            && gallery
                .cover
                .as_deref()
                .is_some_and(|name| known(name).is_none_or(|f| !f.ty.holds_documents()))
        {
            problems.push(FieldError::new(
                "gallery_cover",
                "view.gallery_cover_not_valid",
            ));
        }
        let measure_fits = |measure: &Option<no50kyear_core::catalog::Measure>| {
            measure
                .as_ref()
                .is_none_or(|m| known(&m.field).is_some_and(|f| m.aggregate.fits(f.ty)))
        };
        if let Some(chart) = &def.chart {
            if known(&chart.by).is_none_or(|f| !groupable(f.ty)) {
                problems.push(FieldError::new("chart_by", "view.chart_by_not_valid"));
            }
            if !measure_fits(&chart.measure) {
                problems.push(FieldError::new("chart_measure", "view.measure_not_valid"));
            }
            // Release 1.2: what the newer kinds need.
            use no50kyear_core::catalog::ChartKind;
            let split = matches!(chart.kind, ChartKind::Stacked | ChartKind::Heatmap);
            let across_fits = match chart.across.as_deref() {
                None => !split,
                Some(name) => name != chart.by && known(name).is_some_and(|f| groupable(f.ty)),
            };
            if !across_fits {
                problems.push(FieldError::new(
                    "chart_across",
                    "view.chart_across_not_valid",
                ));
            }
            if !measure_fits(&chart.second) {
                problems.push(FieldError::new("chart_second", "view.measure_not_valid"));
            }
            let goal_fits = match chart.goal.as_deref() {
                None => chart.kind != ChartKind::Gauge,
                Some(goal) => no50kyear_core::decimal::add(goal, "0").is_some_and(|g| {
                    !g.starts_with('-') && !g.trim_start_matches(['0', '.']).is_empty()
                }),
            };
            if !goal_fits {
                problems.push(FieldError::new("chart_goal", "view.chart_goal_not_valid"));
            }
        }
        if let Some(pivot) = &def.pivot {
            for (name, code) in [
                (&pivot.rows, "pivot_rows"),
                (&pivot.columns, "pivot_columns"),
            ] {
                if known(name).is_none_or(|f| !groupable(f.ty)) {
                    problems.push(FieldError::new(code, "view.pivot_field_not_valid"));
                }
            }
            if pivot.rows == pivot.columns {
                problems.push(FieldError::new("pivot_columns", "view.pivot_same_field"));
            }
            if !measure_fits(&pivot.measure) {
                problems.push(FieldError::new("pivot_measure", "view.measure_not_valid"));
            }
        }
        // Conditional formatting (plan 5.3): a condition on the table, a
        // colour, and a field of the view or none.
        if def.formats.len() > no50kyear_core::catalog::HIGHLIGHTS_MAX
            || def.formats.iter().any(|h| {
                !no50kyear_core::catalog::COLORS.contains(&h.color.as_str())
                    || h.field.as_deref().is_some_and(|name| known(name).is_none())
                    || self.condition(&h.when).is_err()
            })
        {
            problems.push(FieldError::new("formats", "view.format_not_valid"));
        }
        // Buttons on the rows (plan 5.5): a label and the name of a script,
        // which need not be there yet.
        if def.actions.len() > no50kyear_core::catalog::ROW_ACTIONS_MAX
            || def.actions.iter().any(|a| {
                a.label.trim().is_empty()
                    || a.label.chars().count() > 100
                    || a.label.chars().any(char::is_control)
                    || !no50kyear_core::catalog::is_internal_name(&a.script)
            })
        {
            problems.push(FieldError::new("actions", "view.action_not_valid"));
        }
        if def.freeze.is_some_and(|n| n > VIEW_FREEZE_MAX) {
            problems.push(FieldError::new("freeze", "view.freeze_not_valid"));
        }
        problems.dedup_by(|a, b| a.field == b.field && a.code == b.code);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(Error::not_valid(problems))
        }
    }

    fn checked_name(name: &str) -> Result<String, Error> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 200 || name.chars().any(char::is_control) {
            return Err(one(
                "name",
                FieldError::new("name", "structure.name_not_valid"),
            ));
        }
        Ok(name.to_string())
    }

    async fn announce(&self, conn: &mut PgConnection) -> Result<(), Error> {
        sqlx::query("SELECT meta.announce_definitions($1)")
            .bind(self.catalog.workspace.id)
            .execute(conn)
            .await
            .map_err(internal)?;
        Ok(())
    }

    async fn view_name_taken(&self, conn: &mut PgConnection, name: &str) -> Result<bool, Error> {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM meta.view WHERE tbl_id = $1 AND internal_name = $2)",
        )
        .bind(self.table.id)
        .bind(name)
        .fetch_one(conn)
        .await
        .map_err(internal)
    }

    /// A new view of this table, behind the ones there are. Returns its
    /// internal name. For administrators of the workspace.
    pub async fn create_view(
        &self,
        conn: &mut PgConnection,
        input: &ViewInput,
    ) -> Result<String, Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        let name = Self::checked_name(&input.name)?;
        self.check_view(&input.def, &[])?;
        let existing: i64 = sqlx::query_scalar("SELECT count(*) FROM meta.view WHERE tbl_id = $1")
            .bind(self.table.id)
            .fetch_one(&mut *conn)
            .await
            .map_err(internal)?;
        if existing >= VIEWS_MAX {
            return Err(Error::new(ErrorKind::Conflict, "view.too_many"));
        }
        let given = input.internal_name.trim();
        let internal_name = if given.is_empty() {
            // A free name made from the label.
            let base = internal_name_from(&name, "view");
            let mut candidate = base.clone();
            let mut n = 2;
            while self.view_name_taken(conn, &candidate).await? {
                let suffix = format!("_{n}");
                candidate = format!("{}{suffix}", &base[..base.len().min(63 - suffix.len())]);
                n += 1;
            }
            candidate
        } else {
            if !is_internal_name(given) {
                return Err(one(
                    "internal_name",
                    FieldError::new("internal_name", "structure.internal_name_not_valid"),
                ));
            }
            if self.view_name_taken(conn, given).await? {
                return Err(one(
                    "internal_name",
                    FieldError::new("internal_name", "structure.internal_name_taken"),
                ));
            }
            given.to_string()
        };
        sqlx::query(
            "INSERT INTO meta.view (workspace_id, tbl_id, name, internal_name, position, def, kind, updated_by) \
             VALUES ($1, $2, $3, $4, (SELECT coalesce(max(position), 0) + 1 FROM meta.view WHERE tbl_id = $2), \
                     $5, $6, (SELECT meta.ctx_user()))",
        )
        .bind(self.catalog.workspace.id)
        .bind(self.table.id)
        .bind(&name)
        .bind(&internal_name)
        .bind(encode(&input.def))
        .bind(input.def.kind().as_str())
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
        self.announce(conn).await?;
        Ok(internal_name)
    }

    /// Changes name, internal name and definition of a view that still has
    /// the revision `rev`; `record.conflict` if someone changed it
    /// meanwhile. Returns its internal name afterwards.
    pub async fn update_view(
        &self,
        conn: &mut PgConnection,
        view: &str,
        rev: i64,
        input: &ViewInput,
    ) -> Result<String, Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        let current = self.catalog.view(self.table.id, view).ok_or_else(no_view)?;
        let name = Self::checked_name(&input.name)?;
        self.check_view(&input.def, &current.definition().computed)?;
        let given = input.internal_name.trim();
        let internal_name = if given.is_empty() || given == current.internal_name {
            current.internal_name.clone()
        } else {
            if !is_internal_name(given) {
                return Err(one(
                    "internal_name",
                    FieldError::new("internal_name", "structure.internal_name_not_valid"),
                ));
            }
            if self.view_name_taken(conn, given).await? {
                return Err(one(
                    "internal_name",
                    FieldError::new("internal_name", "structure.internal_name_taken"),
                ));
            }
            given.to_string()
        };
        let done = sqlx::query(
            "UPDATE meta.view SET name = $3, internal_name = $4, def = $5, kind = $6, rev = rev + 1, \
                    updated_by = (SELECT meta.ctx_user()), updated_at = now() \
             WHERE id = $1 AND rev = $2",
        )
        .bind(current.id)
        .bind(rev)
        .bind(&name)
        .bind(&internal_name)
        .bind(encode(&input.def))
        .bind(input.def.kind().as_str())
        .execute(&mut *conn)
        .await
        .map_err(internal)?
        .rows_affected();
        if done == 0 {
            return Err(
                Error::new(ErrorKind::Conflict, "record.conflict").param("rev", current.rev)
            );
        }
        if internal_name != current.internal_name {
            self.rename_places(conn, &current.internal_name, &internal_name)
                .await?;
        }
        self.announce(conn).await?;
        Ok(internal_name)
    }

    /// Makes a view the one the table opens with.
    pub async fn make_default_view(
        &self,
        conn: &mut PgConnection,
        view: &str,
    ) -> Result<(), Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        let current = self.catalog.view(self.table.id, view).ok_or_else(no_view)?;
        // One default for each table: the old one first.
        sqlx::query(
            "UPDATE meta.view SET is_default = false WHERE tbl_id = $1 AND is_default AND id <> $2",
        )
        .bind(self.table.id)
        .bind(current.id)
        .execute(&mut *conn)
        .await
        .map_err(internal)?;
        sqlx::query("UPDATE meta.view SET is_default = true WHERE id = $1")
            .bind(current.id)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        self.announce(conn).await
    }

    /// Deletes a view. The one the table opens with stays: a table always has it.
    pub async fn delete_view(&self, conn: &mut PgConnection, view: &str) -> Result<(), Error> {
        if !self.is_admin() {
            return Err(forbidden());
        }
        let current = self.catalog.view(self.table.id, view).ok_or_else(no_view)?;
        // As the database has it now: the default may have moved in this transaction.
        let is_default: Option<bool> =
            sqlx::query_scalar("SELECT is_default FROM meta.view WHERE id = $1")
                .bind(current.id)
                .fetch_optional(&mut *conn)
                .await
                .map_err(internal)?;
        match is_default {
            None => return Err(no_view()),
            Some(true) => return Err(Error::new(ErrorKind::Conflict, "view.default_stays")),
            Some(false) => {}
        }
        sqlx::query("DELETE FROM meta.view WHERE id = $1")
            .bind(current.id)
            .execute(&mut *conn)
            .await
            .map_err(internal)?;
        self.announce(conn).await
    }
}
