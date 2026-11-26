#!/usr/bin/env python3
"""Checks every expression of a cases file against the JSON schema.
   validate.py [cases.json]   default: the hand-written vectors"""
import json, os, sys
from jsonschema import Draft202012Validator

here = os.path.dirname(os.path.abspath(__file__))
spec = os.path.join(here, "../../docs/spec")
schema = json.load(open(os.path.join(spec, "expression-ast-v1.schema.json")))
Draft202012Validator.check_schema(schema)
validator = Draft202012Validator(schema)
cases = json.load(open(sys.argv[1] if len(sys.argv) > 1 else os.path.join(spec, "expression-ast-v1.vectors.json")))["cases"]
bad = 0
for c in cases:
    errors = list(validator.iter_errors({"v": 1, "expr": c["expr"]}))
    if errors:
        bad += 1
        if bad <= 3:
            print("INVALID", c["name"], errors[0].message[:300])
# The schema must also refuse what the evaluators refuse.
refused = [
    {"op": "eq", "left": {"op": "field", "name": "a"}},
    {"op": "like", "left": {"op": "field", "name": "a"}, "right": {"op": "lit", "type": "text", "value": "x"}},
    {"op": "contains", "left": {"op": "field", "name": "a"}, "right": {"op": "field", "name": "s"}},
    {"op": "contains", "left": {"op": "field", "name": "a"}, "right": {"op": "lit", "type": "text", "value": ""}},
    {"op": "eq", "left": {"op": "field", "name": "n"}, "right": {"op": "lit", "type": "number", "value": 5}},
    {"op": "eq", "left": {"op": "field", "name": "n"}, "right": {"op": "lit", "type": "number", "value": "1e3"}},
    {"op": "date_start", "arg": {"op": "today"}, "unit": "day"},
    {"op": "has_any", "value": {"op": "field", "name": "mc"}, "list": [{"op": "lit", "type": "text", "value": "x"}]},
    {"op": "field", "name": "a"},
    {"op": "has_role", "roles": ["Admin; DROP"]},
    {"op": "eq", "left": {"op": "field", "name": "a; drop"}, "right": {"op": "lit", "type": "text", "value": "x"}},
    {"op": "and", "args": [], "extra": 1},
]
accepted = [r for r in refused if not list(validator.iter_errors({"v": 1, "expr": r}))]
print(f"{len(cases)} expressions checked, {bad} do not match the schema; "
      f"{len(refused) - len(accepted)} of {len(refused)} malformed expressions refused")
sys.exit(1 if bad or accepted else 0)
