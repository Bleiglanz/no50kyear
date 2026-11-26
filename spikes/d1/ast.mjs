// Design package D1: JS evaluator for the expression AST v1. Vanilla ES module, no dependencies.
// Same two-valued semantics as the Rust evaluator and the SQL compiler (see src/ast.rs).
// evaluate(expr, record, ctx, types, table): `types` maps table → field → { type, target? }.

const pad = (n, w = 2) => String(n).padStart(w, "0");
const iso = (d) => d.toISOString().slice(0, 10);
const utc = (s) => new Date(s + "T00:00:00Z");

function addDays(s, n) {
  const d = utc(s);
  d.setUTCDate(d.getUTCDate() + n);
  return iso(d);
}

// Month steps keep the day and clamp it to the length of the target month.
function addMonths(s, n) {
  const [y, m, d] = s.split("-").map(Number);
  const total = y * 12 + (m - 1) + n;
  const y2 = Math.floor(total / 12), m2 = total - y2 * 12 + 1;
  const last = new Date(Date.UTC(y2, m2, 0)).getUTCDate();
  return `${pad(y2, 4)}-${pad(m2)}-${pad(Math.min(d, last))}`;
}

function dateAdd(s, n, unit) {
  switch (unit) {
    case "day": return addDays(s, n);
    case "week": return addDays(s, 7 * n);
    case "month": return addMonths(s, n);
    case "quarter": return addMonths(s, 3 * n);
    case "year": return addMonths(s, 12 * n);
    default: throw new Error(`bad unit ${unit}`);
  }
}

function dateStart(s, unit) {
  const [y, m] = s.split("-").map(Number);
  switch (unit) {
    case "week": return addDays(s, -((utc(s).getUTCDay() + 6) % 7)); // Monday
    case "month": return `${pad(y, 4)}-${pad(m)}-01`;
    case "quarter": return `${pad(y, 4)}-${pad(Math.floor((m - 1) / 3) * 3 + 1)}-01`;
    case "year": return `${pad(y, 4)}-01-01`;
    default: throw new Error(`bad unit ${unit}`);
  }
}

const zones = new Map();
function dateOf(instant, tz) {
  if (!zones.has(tz))
    zones.set(tz, new Intl.DateTimeFormat("en-CA", { timeZone: tz, year: "numeric", month: "2-digit", day: "2-digit" }));
  const p = Object.fromEntries(zones.get(tz).formatToParts(new Date(instant)).map((x) => [x.type, x.value]));
  return `${p.year.padStart(4, "0")}-${p.month}-${p.day}`;
}

// Exact comparison of canonical decimals ("-12.50"): -1 / 0 / 1.
export function decimalCmp(a, b) {
  const parts = (s) => {
    const neg = s.startsWith("-");
    let [int, frac = ""] = (neg ? s.slice(1) : s).split(".");
    int = int.replace(/^0+/, "");
    frac = frac.replace(/0+$/, "");
    return { neg: neg && (int !== "" || frac !== ""), int, frac };
  };
  const x = parts(a), y = parts(b);
  const str = (p, q) => (p < q ? -1 : p > q ? 1 : 0);
  const mag = Math.sign(x.int.length - y.int.length) || str(x.int, y.int) || str(x.frac, y.frac);
  if (x.neg !== y.neg) return x.neg ? -1 : 1;
  return x.neg ? -mag : mag;
}

const ORDERED = ["number", "date", "time", "datetime"];

class Evaluator {
  constructor(ctx, types) { this.ctx = ctx; this.types = types; }

  // [type, value]; value null means empty.
  value(e, rec, table) {
    switch (e.op) {
      case "field": {
        const f = this.types[table]?.[e.name];
        if (!f) throw new Error(`unknown field ${table}.${e.name}`);
        return [f.type, rec.fields[e.name] ?? null];
      }
      case "lit": return [e.type, e.value];
      case "current_user": return ["user", this.ctx.user];
      case "today": return ["date", addDays(this.ctx.today, e.offset_days ?? 0)];
      case "now":
        return ["datetime", new Date(Date.parse(this.ctx.now) + (e.offset_minutes ?? 0) * 60000).toISOString().slice(0, 19) + "Z"];
      case "date_add": { const d = this.date(e.arg, rec, table); return ["date", d === null ? null : dateAdd(d, e.n, e.unit)]; }
      case "date_start": {
        if (e.unit === "day") throw new Error("date_start needs week, month, quarter or year");
        const d = this.date(e.arg, rec, table);
        return ["date", d === null ? null : dateStart(d, e.unit)];
      }
      case "date_of": {
        const [ty, v] = this.value(e.arg, rec, table);
        if (ty !== "datetime") throw new Error("date_of needs a date-time");
        return ["date", v === null ? null : dateOf(v, this.ctx.tz)];
      }
      default: throw new Error(`${e.op} is not a value`);
    }
  }

  date(arg, rec, table) {
    const [ty, v] = this.value(arg, rec, table);
    if (ty !== "date") throw new Error(`date function on ${ty}`);
    return v;
  }

  pair(l, r, ci, rec, table) {
    const [lt, lv] = this.value(l, rec, table), [rt, rv] = this.value(r, rec, table);
    if (lt !== rt || lt === "multi" || (ci && lt !== "text")) throw new Error(`bad comparison: ${lt} vs ${rt}`);
    const fold = (v) => (ci && v !== null ? v.toLowerCase() : v);
    return [lt, fold(lv), fold(rv)];
  }

  same(ty, l, r) {
    if (l === null || r === null) return l === null && r === null;
    return ty === "number" ? decimalCmp(l, r) === 0 : l === r;
  }

  ord(e, ok, rec, table) {
    const [ty, l, r] = this.pair(e.left, e.right, false, rec, table);
    if (!ORDERED.includes(ty)) throw new Error(`ordering comparison on ${ty}`);
    if (l === null || r === null) return false;
    return ok.includes(ty === "number" ? decimalCmp(l, r) : l < r ? -1 : l > r ? 1 : 0);
  }

  textTest(e, rec, table, f) {
    if (e.right.op !== "lit" || e.right.type !== "text" || !e.right.value) throw new Error("text test needs a non-empty text literal");
    const [ty, l, r] = this.pair(e.left, e.right, !!e.ci, rec, table);
    if (ty !== "text") throw new Error(`text test on ${ty}`);
    return l !== null && f(l, r);
  }

  options(e, rec, table) {
    const [ty, v] = this.value(e.value, rec, table);
    if (ty !== "multi") throw new Error("has_any / has_all need a multi-choice field");
    for (const l of e.list) if (l.op !== "lit" || l.type !== "choice") throw new Error("has_any / has_all need choice literals");
    return [v, e.list.map((l) => l.value)];
  }

  evaluate(e, rec, table) {
    switch (e.op) {
      case "const": return e.value;
      case "and": return e.args.every((a) => this.evaluate(a, rec, table));
      case "or": return e.args.some((a) => this.evaluate(a, rec, table));
      case "not": return !this.evaluate(e.arg, rec, table);
      case "eq": { const [ty, l, r] = this.pair(e.left, e.right, !!e.ci, rec, table); return this.same(ty, l, r); }
      case "ne": { const [ty, l, r] = this.pair(e.left, e.right, !!e.ci, rec, table); return !this.same(ty, l, r); }
      case "lt": return this.ord(e, [-1], rec, table);
      case "le": return this.ord(e, [-1, 0], rec, table);
      case "gt": return this.ord(e, [1], rec, table);
      case "ge": return this.ord(e, [1, 0], rec, table);
      case "contains": return this.textTest(e, rec, table, (a, b) => a.includes(b));
      case "starts_with": return this.textTest(e, rec, table, (a, b) => a.startsWith(b));
      case "ends_with": return this.textTest(e, rec, table, (a, b) => a.endsWith(b));
      case "in": {
        const [ty] = this.value(e.value, rec, table);
        if (ty === "multi" || ty === "bool" || (e.ci && ty !== "text")) throw new Error(`in-list on ${ty}`);
        return e.list.some((item) => {
          if (item.op !== "lit") throw new Error("bad in-list");
          const [t, v, i] = this.pair(e.value, item, !!e.ci, rec, table);
          return v !== null && this.same(t, v, i);
        });
      }
      case "has_any": { const [have, want] = this.options(e, rec, table); return have !== null && want.some((w) => have.includes(w)); }
      case "has_all": { const [have, want] = this.options(e, rec, table); return want.length === 0 || (have !== null && want.every((w) => have.includes(w))); }
      case "is_empty": return this.value(e.arg, rec, table)[1] === null;
      case "has_role": return e.roles.some((r) => this.ctx.roles.includes(r));
      case "linked": {
        const target = this.types[table]?.[e.via]?.target;
        if (!target) throw new Error(`${e.via} is not a link`);
        const r = rec.linked?.[e.via];
        return r ? this.evaluate(e.where, r, target) : false;
      }
      case "any_linking":
        return (rec.linking?.[`${e.table}.${e.via}`] ?? []).some((r) => this.evaluate(e.where, r, e.table));
      default: throw new Error(`${e.op} is not a condition`);
    }
  }
}

export function evaluate(expr, record, ctx, types, table) {
  return new Evaluator(ctx, types).evaluate(expr, record, table);
}

// CLI: node ast.mjs cases.json  ->  JSON array of booleans on stdout.
// The file is { types, table, cases: [{ expr, record, ctx }] }.
if (process.argv[2]) {
  const { readFileSync } = await import("node:fs");
  const f = JSON.parse(readFileSync(process.argv[2], "utf8"));
  process.stdout.write(JSON.stringify(f.cases.map((c) => evaluate(c.expr, c.record, c.ctx, f.types, f.table))));
}
