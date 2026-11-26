#!/usr/bin/env python3
"""Writes docs/spec/expression-ast-v1.vectors.json: the 55 vectors of spike S2
converted to v1 (numbers as decimal strings, link ids, now / tz in the context)
plus the hand-written vectors for the nodes added in v1."""
import copy, json, os

HERE = os.path.dirname(os.path.abspath(__file__))
U1, U2 = "00000000-0000-4000-8000-000000000001", "00000000-0000-4000-8000-000000000002"

TYPES = {
    "rec": {**{k: {"type": t} for k, t in {
        "a": "text", "s": "text", "n": "number", "m": "number", "b": "bool", "d": "date", "e": "date",
        "t": "time", "ts": "datetime", "o": "user", "c": "choice", "mc": "multi"}.items()},
        "p": {"type": "link", "target": "tgt"}},
    "tgt": {k: {"type": t} for k, t in {"s": "text", "n": "number", "o": "user", "d": "date"}.items()},
    "chd": {"s": {"type": "text"}, "n": {"type": "number"}, "r": {"type": "link", "target": "rec"}},
}

def num(x):
    return str(int(x)) if float(x) == int(x) else repr(float(x))

def conv_expr(e):
    if isinstance(e, dict):
        if e.get("op") == "lit" and e.get("type") == "number":
            return {**e, "value": num(e["value"])}
        return {k: conv_expr(v) for k, v in e.items()}
    if isinstance(e, list):
        return [conv_expr(x) for x in e]
    return e

def conv_rec(r, top):
    f = dict(r["fields"])
    for k in ("n", "m"):
        if f.get(k) is not None:
            f[k] = num(f[k])
    out = {"fields": f}
    if top:
        target = (r.get("linked") or {}).get("p")
        f["p"] = 7 if target else None
        out["linked"] = {"p": conv_rec(target, False) if target else None}
    return out

cases = []
for c in json.load(open(os.path.join(HERE, "../s2/vectors.json"))):
    cases.append({"name": "v0: " + c["name"], "expr": conv_expr(c["expr"]), "record": conv_rec(c["record"], True),
                  "ctx": {**c["ctx"], "now": "2026-11-20T10:00:00Z", "tz": "Europe/Berlin"}, "expect": c["expect"]})

# ---- builders
F = lambda n: {"op": "field", "name": n}
L = lambda t, v: {"op": "lit", "type": t, "value": v}
T, N, D, C = (lambda v: L("text", v)), (lambda v: L("number", v)), (lambda v: L("date", v)), (lambda v: L("choice", v))
def op(name, **kw): return {"op": name, **kw}
def cmp(name, l, r, ci=False): return {"op": name, "left": l, "right": r, **({"ci": True} if ci else {})}
NOT = lambda e: op("not", arg=e)
TODAY = op("today")
dadd = lambda a, n, u: op("date_add", arg=a, n=n, unit=u)
dstart = lambda a, u: op("date_start", arg=a, unit=u)

BASE = {"fields": {"a": "Open order", "s": None, "n": "12.50", "m": None, "b": True, "d": "2026-11-20", "e": None,
                   "t": "08:30:00", "ts": "2026-11-20T23:30:00Z", "o": U1, "c": 2, "mc": [1, 3], "p": 7},
        "linked": {"p": {"fields": {"s": "x", "n": "1", "o": U2, "d": "2026-12-01"}}},
        "linking": {"chd.r": [{"fields": {"s": "open", "n": "5"}}, {"fields": {"s": "done", "n": None}}]}}
CTX = {"user": U1, "roles": ["editor"], "today": "2026-11-20", "now": "2026-11-20T10:00:00Z", "tz": "Europe/Berlin"}

def case(name, expr, expect, ctx=None, linking=True, **fields):
    rec = copy.deepcopy(BASE)
    rec["fields"].update(fields)
    if rec["fields"]["p"] is None:
        rec["linked"]["p"] = None
    if linking is not True:
        rec.pop("linking")
        if linking:
            rec["linking"] = {"chd.r": linking}
    cases.append({"name": name, "expr": expr, "record": rec, "ctx": {**CTX, **(ctx or {})}, "expect": expect})

BIG = "12345678901234567890.123456789"
case("number: trailing zeros do not matter", cmp("eq", F("n"), N("12.5")), True)
case("number: exact beyond double precision, eq", cmp("eq", F("n"), N(BIG[:-1] + "8")), False, n=BIG)
case("number: exact beyond double precision, gt", cmp("gt", F("n"), N(BIG[:-1] + "8")), True, n=BIG)
case("number: -0 equals 0", cmp("eq", F("n"), N("-0")), True, n="0")
case("number: order is numeric, not textual", cmp("lt", F("n"), N("10")), True, n="9")
case("number: negative order", cmp("lt", F("n"), N("-1")), True, n="-1.5")

case("text: eq is case-sensitive", cmp("eq", F("a"), T("open order")), False)
case("text: eq ci", cmp("eq", F("a"), T("open order"), ci=True), True)
case("text: ne ci on an empty field", cmp("ne", F("s"), T("x"), ci=True), True)
case("text: ne ci same word", cmp("ne", F("a"), T("OPEN ORDER"), ci=True), False)
case("text: in ci", op("in", value=F("a"), list=[T("x"), T("OPEN ORDER")], ci=True), True)
case("text: in without ci", op("in", value=F("a"), list=[T("OPEN ORDER")]), False)
case("text: ci with umlaut", cmp("eq", F("a"), T("zürich"), ci=True), True, a="ZÜRICH")
case("text: ci does not equate ß and ss", cmp("eq", F("a"), T("STRASSE"), ci=True), False, a="Straße")
case("text: ci Greek final sigma, whole word", cmp("eq", F("a"), T("οδος"), ci=True), True, a="ΟΔΟΣ")
case("text: contains", cmp("contains", F("a"), T("order")), True)
case("text: contains is case-sensitive", cmp("contains", F("a"), T("ORDER")), False)
case("text: contains ci", cmp("contains", F("a"), T("ORDER"), ci=True), True)
case("text: contains on an empty field", cmp("contains", F("s"), T("x")), False)
case("text: not contains on an empty field", NOT(cmp("contains", F("s"), T("x"))), True)
case("text: contains %, present", cmp("contains", F("a"), T("%")), True, a="50%")
case("text: contains %, absent", cmp("contains", F("a"), T("%")), False, a="abc")
case("text: contains _, absent", cmp("contains", F("a"), T("_")), False, a="abc")
case("text: contains _, present", cmp("contains", F("a"), T("_")), True, a="a_b")
case("text: contains backslash", cmp("contains", F("a"), T("\\")), True, a="a\\b")
case("text: contains backslash, absent", cmp("contains", F("a"), T("\\")), False, a="ab")
case("text: contains quote", cmp("contains", F("a"), T("'b")), True, a="o'brien")
case("text: starts_with", cmp("starts_with", F("a"), T("Open")), True)
case("text: starts_with is case-sensitive", cmp("starts_with", F("a"), T("open")), False)
case("text: starts_with ci", cmp("starts_with", F("a"), T("open"), ci=True), True)
case("text: starts_with % is literal", cmp("starts_with", F("a"), T("%")), False, a="abc")
case("text: ends_with", cmp("ends_with", F("a"), T("order")), True)
case("text: ends_with miss", cmp("ends_with", F("a"), T("Open")), False)
case("text: ends_with ci umlaut", cmp("ends_with", F("a"), T("ÜRICH"), ci=True), True, a="Zürich")

case("choice: eq", cmp("eq", F("c"), C(2)), True)
case("choice: in miss", op("in", value=F("c"), list=[C(1), C(3)]), False)
case("choice: ne on an empty field", cmp("ne", F("c"), C(3)), True, c=None)
case("multi: has_any hit", op("has_any", value=F("mc"), list=[C(3), C(4)]), True)
case("multi: has_any miss", op("has_any", value=F("mc"), list=[C(2), C(4)]), False)
case("multi: has_any with an empty list", op("has_any", value=F("mc"), list=[]), False)
case("multi: has_any on an empty field", op("has_any", value=F("mc"), list=[C(1)]), False, mc=None)
case("multi: not has_any on an empty field", NOT(op("has_any", value=F("mc"), list=[C(1)])), True, mc=None)
case("multi: has_all hit", op("has_all", value=F("mc"), list=[C(1), C(3)]), True)
case("multi: has_all miss", op("has_all", value=F("mc"), list=[C(1), C(2)]), False)
case("multi: has_all with an empty list", op("has_all", value=F("mc"), list=[]), True)
case("multi: has_all with an empty list on an empty field", op("has_all", value=F("mc"), list=[]), True, mc=None)
case("multi: has_all on an empty field", op("has_all", value=F("mc"), list=[C(1)]), False, mc=None)
case("multi: not has_all on an empty field", NOT(op("has_all", value=F("mc"), list=[C(1)])), True, mc=None)
case("multi: is_empty", op("is_empty", arg=F("mc")), True, mc=None)
case("multi: is_empty with options", op("is_empty", arg=F("mc")), False)

case("link: is_empty", op("is_empty", arg=F("p")), True, p=None)
case("link: eq id", cmp("eq", F("p"), L("link", 7)), True)
case("link: in miss", op("in", value=F("p"), list=[L("link", 1), L("link", 2)]), False)

AL = lambda cond: op("any_linking", table="chd", via="r", where=cond)
case("any_linking: one child matches", AL(cmp("eq", F("s"), T("open"))), True)
case("any_linking: no child matches", AL(cmp("eq", F("s"), T("missing"))), False)
case("any_linking: no children", AL(op("const", value=True)), False, linking=False)
case("any_linking: not, no children", NOT(AL(op("const", value=True))), True, linking=False)
case("any_linking: not, a child matches", NOT(AL(cmp("eq", F("s"), T("done")))), False)
case("any_linking: number condition", AL(cmp("gt", F("n"), N("4"))), True)
case("any_linking: child with an empty field", AL(op("is_empty", arg=F("n"))), True)
case("any_linking: every condition on the same child", AL(op("and", args=[cmp("eq", F("s"), T("done")), cmp("gt", F("n"), N("4"))])), False)
case("any_linking: session inside", AL(op("and", args=[op("has_role", roles=["editor"]), cmp("eq", F("s"), T("done"))])), True)
case("any_linking: session inside, role missing", AL(op("and", args=[op("has_role", roles=["admin"]), cmp("eq", F("s"), T("done"))])), False)

eqd = lambda v, lit: cmp("eq", v, D(lit))
case("date: start of week on a Friday", eqd(dstart(TODAY, "week"), "2026-11-16"), True)
case("date: start of week on a Sunday", eqd(dstart(D("2026-11-22"), "week"), "2026-11-16"), True)
case("date: start of week on a Monday", eqd(dstart(D("2026-11-23"), "week"), "2026-11-23"), True)
case("date: start of month", eqd(dstart(TODAY, "month"), "2026-11-01"), True)
case("date: start of quarter", eqd(dstart(TODAY, "quarter"), "2026-10-01"), True)
case("date: start of year", eqd(dstart(TODAY, "year"), "2026-01-01"), True)
case("date: add a month clamps to the end of February", eqd(dadd(D("2026-01-31"), 1, "month"), "2026-02-28"), True)
case("date: add a month in a leap year", eqd(dadd(D("2024-01-31"), 1, "month"), "2024-02-29"), True)
case("date: subtract a month clamps", eqd(dadd(D("2026-03-31"), -1, "month"), "2026-02-28"), True)
case("date: subtract a month across the year", eqd(dadd(D("2026-01-15"), -1, "month"), "2025-12-15"), True)
case("date: add a year to 29 February", eqd(dadd(D("2024-02-29"), 1, "year"), "2025-02-28"), True)
case("date: add a quarter clamps", eqd(dadd(D("2026-11-30"), 1, "quarter"), "2027-02-28"), True)
case("date: add a week to a field", eqd(dadd(F("d"), 1, "week"), "2026-11-27"), True)
case("date: add days across a month", eqd(dadd(F("d"), 11, "day"), "2026-12-01"), True)
MONTH = op("and", args=[cmp("ge", F("d"), dstart(TODAY, "month")), cmp("lt", F("d"), dadd(dstart(TODAY, "month"), 1, "month"))])
case("date: this month, inside", MONTH, True)
case("date: this month, first day of the next", MONTH, False, d="2026-12-01")
case("date: this month, last day", MONTH, True, d="2026-11-30")
case("date: this month, empty field", MONTH, False, d=None)
case("date: function of an empty field is empty", eqd(dadd(F("e"), 1, "day"), "2026-11-21"), False)
case("date: two empty results are equal", cmp("eq", dadd(F("e"), 1, "day"), F("e")), True)

case("time: lt", cmp("lt", F("t"), L("time", "12:00:00")), True)
case("time: eq", cmp("eq", F("t"), L("time", "08:30:00")), True)
case("time: gt on an empty field", cmp("gt", F("t"), L("time", "00:00:00")), False, t=None)

NOW = lambda m=0: op("now", offset_minutes=m)
case("datetime: after now", cmp("gt", F("ts"), NOW()), True)
case("datetime: before now", cmp("lt", F("ts"), NOW()), False)
case("datetime: now plus 15 hours", cmp("gt", F("ts"), NOW(900)), False)
case("datetime: eq literal", cmp("eq", F("ts"), L("datetime", "2026-11-20T23:30:00Z")), True)
DOF = op("date_of", arg=F("ts"))
case("datetime: date in Berlin is the next day", eqd(DOF, "2026-11-21"), True)
case("datetime: date in UTC", eqd(DOF, "2026-11-20"), True, ctx={"tz": "UTC"})
case("datetime: date in New York", eqd(DOF, "2026-11-20"), True, ctx={"tz": "America/New_York"})
case("datetime: date in Auckland", eqd(DOF, "2026-11-21"), True, ctx={"tz": "Pacific/Auckland"})
case("datetime: date on the day summer time starts", eqd(DOF, "2026-03-29"), True, ts="2026-03-29T00:30:00Z")
case("datetime: date in summer time", eqd(DOF, "2026-10-25"), True, ts="2026-10-24T22:30:00Z")
case("datetime: date just after summer time ends", eqd(DOF, "2026-10-25"), True, ts="2026-10-25T22:59:59Z")
case("datetime: created today", cmp("eq", DOF, TODAY), True, ts="2026-11-19T23:30:00Z")
case("datetime: date of an empty field", cmp("eq", DOF, TODAY), False, ts=None)
case("datetime: date of now in Kolkata", eqd(op("date_of", arg=NOW()), "2026-11-21"), True,
     ctx={"now": "2026-11-20T23:30:00Z", "tz": "Asia/Kolkata"})

out = os.path.join(HERE, "../../docs/spec/expression-ast-v1.vectors.json")
json.dump({"v": 1, "types": TYPES, "table": "rec", "cases": cases}, open(out, "w"), ensure_ascii=False, indent=1)
print(len(cases), "cases written")
