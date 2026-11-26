#!/usr/bin/env bash
# ADR 6: applies migrations/0001_meta_v1.sql to a fresh database in the
# no50kyear-pg18 container, loads sample.sql and checks roles and constraints.
set -uo pipefail
cd "$(dirname "$0")"
DB=no50kyear_adr6
PASS=0; FAIL=0
pg() { podman exec -i no50kyear-pg18 psql -U "$1" -d "${2:-$DB}" -qAtX -v ON_ERROR_STOP=1; }
# run role token sql  → output, or the first error line
run() { printf "BEGIN;\nSELECT set_config('no50kyear.session', '%s', true) \\\\gset x_\n%s;\nROLLBACK;\n" "$2" "$3" | pg "$1" 2>&1 | grep -v '^$' | head -1; }
is() { # name role token sql expected
  local got; got=$(run "$2" "$3" "$4")
  if [ "$got" = "$5" ]; then PASS=$((PASS+1)); echo "ok   $1"; else FAIL=$((FAIL+1)); echo "FAIL $1 — got: ${got:0:140}"; fi; }
denied() { # name role token sql [pattern]
  local got; got=$(run "$2" "$3" "$4")
  if echo "$got" | grep -Eq "${5:-permission denied|row-level security|violates}"; then PASS=$((PASS+1)); echo "ok   $1"
  else FAIL=$((FAIL+1)); echo "FAIL $1 — got: ${got:0:140}"; fi; }

echo "DROP DATABASE IF EXISTS $DB WITH (FORCE); CREATE DATABASE $DB OWNER no50kyear_owner; REVOKE TEMPORARY ON DATABASE $DB FROM PUBLIC;" | pg postgres postgres
t0=$(date +%s%N)
if pg no50kyear_owner < ../../migrations/0001_meta_v1.sql; then echo "ok   migration applies ($(( ($(date +%s%N)-t0)/1000000 )) ms)"; PASS=$((PASS+1)); else echo "FAIL migration"; exit 1; fi
pg no50kyear_owner < sample.sql || { echo "FAIL sample data"; exit 1; }
echo "     $(echo "select count(*) || ' tables, ' || (select count(*) from pg_policies where schemaname='meta') || ' policies, ' || (select count(*) from pg_proc p join pg_namespace n on n.oid = pronamespace where nspname = 'meta') || ' functions' from pg_tables where schemaname='meta'" | pg no50kyear_owner)"
is "every table has row-level security enabled and forced" no50kyear_owner - "select count(*) from pg_class c join pg_namespace n on n.oid = relnamespace where nspname = 'meta' and relkind = 'r' and not (relrowsecurity and relforcerowsecurity)" 0

A=00000000-0000-7000-8000-00000000000a
echo; echo "## session functions"
is "alice: user id" no50kyear_app tok-alice "select meta.ctx_user()" $A
is "alice: admin in workspace 1" no50kyear_app tok-alice "select meta.ctx_roles(1)" "{admin}"
is "alice: editor in workspace 2" no50kyear_app tok-alice "select meta.ctx_roles(2)" "{editor}"
is "alice: nothing in workspace 3" no50kyear_app tok-alice "select meta.ctx_roles(3) is null" t
is "alice: workspaces" no50kyear_app tok-alice "select meta.ctx_workspaces()" "{1,2}"
is "alice: admin workspaces" no50kyear_app tok-alice "select meta.ctx_admin_workspaces()" "{1}"
is "alice: today in her time zone" no50kyear_app tok-alice "select meta.ctx_today() = (now() at time zone 'Europe/Berlin')::date" t
is "bob: base role and custom role" no50kyear_app tok-bob "select meta.ctx_roles(1)" "{viewer,r1}"
is "API key: role in its workspace" no50kyear_app tok-key "select meta.ctx_roles(1)" "{editor}"
is "API key: nothing in another workspace its principal belongs to" no50kyear_app tok-key "select meta.ctx_roles(2) is null and meta.ctx_workspaces() = '{1}'" t
is "disabled user: nothing" no50kyear_app tok-dave "select meta.ctx_user() is null and meta.ctx_roles(1) is null and meta.ctx_workspaces() = '{}'" t
is "idle-expired session: nothing" no50kyear_app tok-idle "select meta.ctx_user() is null and meta.ctx_roles(1) is null" t
is "absolutely expired session: nothing" no50kyear_app tok-abs "select meta.ctx_user() is null and meta.ctx_workspaces() = '{}'" t
is "unknown token: nothing" no50kyear_app guess "select meta.ctx_user() is null and meta.ctx_roles(1) is null and meta.ctx_today() is null" t
echo "update meta.workspace set state = 'archived' where id = 2" | pg no50kyear_owner
is "archived workspace: no roles" no50kyear_app tok-alice "select meta.ctx_roles(2) is null" t
echo "update meta.workspace set state = 'active' where id = 2" | pg no50kyear_owner

echo; echo "## catalog as no50kyear_app"
is "alice sees the tables of her workspaces" no50kyear_app tok-alice "select string_agg(internal_name, ',' order by id) from meta.tbl" "items,categories,suppliers"
is "carol sees only workspace 3" no50kyear_app tok-carol "select string_agg(workspace_id || ':' || internal_name, ',') from meta.tbl" "3:things"
is "carol sees no field, option, rule, view or migration of workspace 1" no50kyear_app tok-carol "select (select count(*) from meta.field where workspace_id = 1) + (select count(*) from meta.choice_option) + (select count(*) from meta.permission_rule) + (select count(*) from meta.view where workspace_id = 1) + (select count(*) from meta.structure_migration) + (select count(*) from meta.translation) + (select count(*) from meta.relation)" 0
is "without a token the catalog is empty" no50kyear_app "" "select (select count(*) from meta.workspace) + (select count(*) from meta.app) + (select count(*) from meta.tbl) + (select count(*) from meta.field) + (select count(*) from meta.view) + (select count(*) from meta.organization)" 0
is "alice sees her organization only" no50kyear_app tok-alice "select string_agg(name, ',') from meta.organization" "Acme"
is "the catalog of one workspace loads in one statement per table" no50kyear_app tok-alice "select count(*) from meta.field where workspace_id = 1" 9
is "members of a workspace through the function" no50kyear_app tok-alice "select string_agg(display_name, ',' order by display_name) from meta.workspace_members(1)" "Alice,Bob,Dave,Import key"
is "no member list of a foreign workspace" no50kyear_app tok-carol "select count(*) from meta.workspace_members(1)" 0
denied "cannot read users" no50kyear_app tok-alice "select * from meta.usr"
denied "cannot read sessions" no50kyear_app tok-alice "select * from meta.session"
denied "cannot read memberships" no50kyear_app tok-alice "select * from meta.membership"
denied "cannot read invitations" no50kyear_app tok-alice "select * from meta.invitation"
denied "cannot read the audit log" no50kyear_app tok-alice "select * from meta.audit_log"
denied "cannot change a table" no50kyear_app tok-alice "update meta.tbl set name = 'x'"
denied "cannot add a field" no50kyear_app tok-alice "insert into meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type) values (1, 1, 'x', 'x', 'f_99', 'text')"
denied "cannot delete a rule" no50kyear_app tok-alice "delete from meta.permission_rule"
denied "cannot change a workspace" no50kyear_app tok-alice "update meta.workspace set state = 'archived'"
is "admin saves a view" no50kyear_app tok-alice "insert into meta.view (workspace_id, tbl_id, name, internal_name, def) values (1, 1, 'Neu', 'neu', '{\"v\": 1}') returning internal_name" neu
denied "viewer cannot save a view" no50kyear_app tok-bob "insert into meta.view (workspace_id, tbl_id, name, internal_name, def) values (1, 1, 'Neu', 'neu', '{\"v\": 1}')"
is "viewer's update of a view changes nothing" no50kyear_app tok-bob "with u as (update meta.view set name = 'x' returning 1) select count(*) from u" 0
denied "admin of workspace 1 cannot save a view into workspace 3" no50kyear_app tok-alice "insert into meta.view (workspace_id, tbl_id, name, internal_name, def) values (3, 4, 'x', 'x', '{\"v\": 1}')"
denied "a view cannot point to a table of another workspace" no50kyear_app tok-alice "insert into meta.view (workspace_id, tbl_id, name, internal_name, def) values (1, 4, 'x', 'x', '{\"v\": 1}')"
denied "a definition without version is refused" no50kyear_app tok-alice "insert into meta.view (workspace_id, tbl_id, name, internal_name, def) values (1, 1, 'x', 'x', '{}')"
is "enqueue a job in the own workspace" no50kyear_app tok-alice "insert into meta.job (workspace_id, kind, created_by) values (1, 'export', meta.ctx_user()) returning state" queued
denied "cannot enqueue into a foreign workspace" no50kyear_app tok-alice "insert into meta.job (workspace_id, kind, created_by) values (3, 'export', meta.ctx_user())"
denied "cannot enqueue as someone else" no50kyear_app tok-bob "insert into meta.job (workspace_id, kind, created_by) values (1, 'export', '$A')"
denied "cannot enqueue an instance job" no50kyear_app tok-alice "insert into meta.job (workspace_id, kind, created_by) values (NULL, 'purge', meta.ctx_user())"
denied "cannot change a job" no50kyear_app tok-alice "update meta.job set state = 'done'"
is "upload record in the own workspace" no50kyear_app tok-alice "insert into meta.document (workspace_id, sha256, size_bytes, content_type, file_name, storage_key, created_by) values (1, sha256('x'), 1, 'text/plain', 'a.txt', 'k', meta.ctx_user()) returning state" uploaded
denied "no upload record in a foreign workspace" no50kyear_app tok-alice "insert into meta.document (workspace_id, sha256, size_bytes, content_type, file_name, storage_key, created_by) values (3, sha256('x'), 1, 'text/plain', 'a.txt', 'k', meta.ctx_user())"
is "audit entry as oneself" no50kyear_app tok-alice "with i as (insert into meta.audit_log (actor, workspace_id, action) values (meta.ctx_user(), 1, 'export') returning 1) select count(*) from i" 1
denied "no audit entry in another name" no50kyear_app tok-bob "insert into meta.audit_log (actor, action) values ('$A', 'login')"
denied "cannot create a function in meta" no50kyear_app tok-alice "create function meta.x() returns int language sql as 'select 1'"

echo; echo "## no50kyear_auth"
is "creates a session" no50kyear_auth - "insert into meta.session (token_hash, user_id, kind, expires_at) values (sha256('new'), '$A', 'browser', now() + interval '1 hour') returning kind" browser
is "changes a membership" no50kyear_auth - "with u as (update meta.membership set base_role = 'editor' where workspace_id = 1 and user_id = '00000000-0000-7000-8000-00000000000b' returning 1) select count(*) from u" 1
is "reads users for login" no50kyear_auth - "select display_name from meta.usr where lower(email) = 'alice@example.org'" Alice
denied "cannot read the structure" no50kyear_auth - "select * from meta.field"
denied "cannot change a workspace" no50kyear_auth - "update meta.workspace set name = 'x'"
denied "cannot read user data definitions" no50kyear_auth - "select * from meta.view"

echo; echo "## constraints (as owner)"
O=no50kyear_owner
denied "field of workspace 1 on a table of workspace 3" $O - "insert into meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type) values (1, 4, 'x', 'x', 'f_99', 'text')" "foreign key"
denied "link to a table of another workspace" $O - "insert into meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type, relation_id, relation_side, target_tbl_id) values (1, 1, 'x', 'x', 'f_99', 'link_one', 1, 'a', 4)" "foreign key|unique"
denied "link field without relation" $O - "insert into meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type) values (1, 1, 'x', 'x', 'f_99', 'link_one')" "check"
denied "link-many field with a column" $O - "insert into meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type, relation_id, relation_side, target_tbl_id) values (1, 2, 'x', 'x', 'f_99', 'link_many', 2, 'a', 1)" "check|unique"
denied "second field with the same internal name" $O - "insert into meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type) values (1, 1, 'Name 2', 'name', 'f_99', 'text')" "unique"
is "a pending column may carry the name of the field it replaces" $O - "insert into meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type, state, replaces_field_id) values (1, 1, 'Bestand', 'stock', 'f_99', 'text', 'pending', 2) returning state" pending
denied "internal name with capitals and space" $O - "insert into meta.tbl (workspace_id, app_id, name, internal_name, physical_name) values (1, 1, 'x', 'Item Name', 't_50')" "internal_name"
denied "physical name that is not t_<n>" $O - "insert into meta.tbl (workspace_id, app_id, name, internal_name, physical_name) values (1, 1, 'x', 'x', 'items; drop')" "check"
denied "two tables with one physical name in a workspace" $O - "insert into meta.tbl (workspace_id, app_id, name, internal_name, physical_name) values (1, 1, 'x', 'x', 't_1')" "unique"
is "the same physical name in another workspace is fine" $O - "select count(*) from meta.tbl where physical_name = 't_1'" 2
denied "two default views of one table" $O - "insert into meta.view (workspace_id, tbl_id, name, internal_name, is_default, def) values (1, 1, 'x', 'x', true, '{\"v\": 1}')" "unique"
denied "second rule for the same action" $O - "insert into meta.permission_rule (workspace_id, tbl_id, action, roles) values (1, 1, 'read', '{viewer}')" "unique"
denied "after-condition on a read rule" $O - "insert into meta.permission_rule (workspace_id, tbl_id, action, roles, after_condition) values (1, 2, 'read', '{viewer}', '{\"v\": 1, \"expr\": {\"op\": \"const\", \"value\": true}}')" "check"
denied "role token that is not a role" $O - "insert into meta.permission_rule (workspace_id, tbl_id, action, roles) values (1, 2, 'read', '{\"admin; drop\"}')" "role_token"
denied "condition without version" $O - "insert into meta.permission_rule (workspace_id, tbl_id, action, roles, condition) values (1, 2, 'read', '{viewer}', '{\"op\": \"const\"}')" "check"
denied "unknown time zone" $O - "update meta.usr set time_zone = 'Mars/Olympus'" "time zone"
denied "person without e-mail" $O - "insert into meta.usr (display_name) values ('x')" "check"
denied "two users with the same e-mail in different case" $O - "insert into meta.usr (email, display_name) values ('ALICE@example.org', 'x')" "unique"
denied "API key session without workspace" $O - "insert into meta.session (token_hash, user_id, kind, expires_at) values (sha256('k'), '$A', 'api_key', 'infinity')" "check"
denied "role assignment without membership" $O - "insert into meta.role_assignment values (3, '$A', 1)" "foreign key"
is "deleting a workspace removes its catalog" $O - "delete from meta.workspace where id = 1; select (select count(*) from meta.app where workspace_id = 1) + (select count(*) from meta.tbl where workspace_id = 1) + (select count(*) from meta.field where workspace_id = 1) + (select count(*) from meta.choice_option) + (select count(*) from meta.view where workspace_id = 1) + (select count(*) from meta.membership where workspace_id = 1) + (select count(*) from meta.session where workspace_id = 1)" 0

echo; echo "$PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
