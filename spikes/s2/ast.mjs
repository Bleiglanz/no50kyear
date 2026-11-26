// Spike S2: JS evaluator for the expression AST v0. Vanilla ES module, no dependencies.
// Same two-valued semantics as the Rust evaluator and the SQL compiler (see src/ast.rs).

function addDays(iso, n) {
  const d = new Date(iso + "T00:00:00Z");
  d.setUTCDate(d.getUTCDate() + n);
  return d.toISOString().slice(0, 10);
}

function value(e, rec, ctx) {
  switch (e.op) {
    case "field": {
      const v = rec.fields[e.name];
      return v === undefined ? null : v;
    }
    case "lit": return e.value;
    case "current_user": return ctx.user;
    case "today": return addDays(ctx.today, e.offset_days ?? 0);
    default: throw new Error(`${e.op} is not a value`);
  }
}

const same = (l, r) => (l === null || r === null ? l === null && r === null : l === r);

// -1 / 0 / 1, or null when a side is empty or the types cannot be ordered.
function order(l, r) {
  if (l === null || r === null || typeof l !== typeof r) return null;
  if (typeof l !== "number" && typeof l !== "string") return null;
  return l < r ? -1 : l > r ? 1 : 0;
}

export function evaluate(e, rec, ctx) {
  const ord = (ok) => ok.includes(order(value(e.left, rec, ctx), value(e.right, rec, ctx)));
  switch (e.op) {
    case "const": return e.value;
    case "and": return e.args.every((a) => evaluate(a, rec, ctx));
    case "or": return e.args.some((a) => evaluate(a, rec, ctx));
    case "not": return !evaluate(e.arg, rec, ctx);
    case "eq": return same(value(e.left, rec, ctx), value(e.right, rec, ctx));
    case "ne": return !same(value(e.left, rec, ctx), value(e.right, rec, ctx));
    case "lt": return ord([-1]);
    case "le": return ord([-1, 0]);
    case "gt": return ord([1]);
    case "ge": return ord([1, 0]);
    case "in": {
      const v = value(e.value, rec, ctx);
      return v !== null && e.list.some((l) => same(v, value(l, rec, ctx)));
    }
    case "is_empty": return value(e.arg, rec, ctx) === null;
    case "has_role": return e.roles.some((r) => ctx.roles.includes(r));
    case "linked": {
      const target = rec.linked?.[e.via];
      return target ? evaluate(e.where, target, ctx) : false;
    }
    default: throw new Error(`${e.op} is not a condition`);
  }
}

// CLI: node ast.mjs cases.json  ->  JSON array of booleans on stdout.
if (process.argv[2]) {
  const { readFileSync } = await import("node:fs");
  const cases = JSON.parse(readFileSync(process.argv[2], "utf8"));
  process.stdout.write(JSON.stringify(cases.map((c) => evaluate(c.expr, c.record, c.ctx))));
}
