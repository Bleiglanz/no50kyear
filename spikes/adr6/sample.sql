-- Sample catalog for the checks: two organizations, three workspaces, part of
-- the Inventory app. Run as no50kyear_owner after the migration.
\set alice '00000000-0000-7000-8000-00000000000a'
\set bob   '00000000-0000-7000-8000-00000000000b'
\set carol '00000000-0000-7000-8000-00000000000c'
\set dave  '00000000-0000-7000-8000-00000000000d'
\set key   '00000000-0000-7000-8000-0000000000e1'
INSERT INTO meta.organization (name) VALUES ('Acme'), ('Other');
INSERT INTO meta.usr (id, kind, email, display_name, time_zone, state) VALUES
  (:'alice', 'person', 'alice@example.org', 'Alice', 'Europe/Berlin', 'active'),
  (:'bob',   'person', 'bob@example.org',   'Bob',   'UTC', 'active'),
  (:'carol', 'person', 'carol@example.org', 'Carol', 'America/New_York', 'active'),
  (:'dave',  'person', 'dave@example.org',  'Dave',  'UTC', 'disabled'),
  (:'key',   'api_key', NULL, 'Import key', 'UTC', 'active');
INSERT INTO meta.workspace (organization_id, name, internal_name, schema_name) VALUES
  (1, 'Inventory', 'inventory', 'ws_1'), (1, 'Sandbox', 'sandbox', 'ws_2'), (2, 'Other', 'other', 'ws_3');
INSERT INTO meta.role (organization_id, name) VALUES (1, 'Warehouse');
INSERT INTO meta.membership VALUES
  (1, :'alice', 'admin'), (2, :'alice', 'editor'), (1, :'bob', 'viewer'), (3, :'carol', 'admin'),
  (1, :'dave', 'admin'), (1, :'key', 'editor'), (2, :'key', 'editor');
INSERT INTO meta.role_assignment VALUES (1, :'bob', 1);
INSERT INTO meta.session (token_hash, user_id, kind, workspace_id, expires_at, absolute_expires_at) VALUES
  (sha256('tok-alice'), :'alice', 'browser', NULL, now() + interval '1 hour', now() + interval '30 days'),
  (sha256('tok-bob'),   :'bob',   'browser', NULL, now() + interval '1 hour', 'infinity'),
  (sha256('tok-carol'), :'carol', 'browser', NULL, now() + interval '1 hour', 'infinity'),
  (sha256('tok-dave'),  :'dave',  'browser', NULL, now() + interval '1 hour', 'infinity'),
  (sha256('tok-key'),   :'key',   'api_key', 1,    'infinity', 'infinity'),
  (sha256('tok-idle'),  :'alice', 'browser', NULL, now() - interval '1 minute', 'infinity'),
  (sha256('tok-abs'),   :'alice', 'browser', NULL, now() + interval '1 hour', now() - interval '1 minute');

-- Workspace 1: items, categories, suppliers.
INSERT INTO meta.app (workspace_id, name, internal_name) VALUES (1, 'Lager', 'inventory'), (3, 'Other app', 'other');
INSERT INTO meta.tbl (workspace_id, app_id, name, internal_name, physical_name) VALUES
  (1, 1, 'Artikel', 'items', 't_1'), (1, 1, 'Kategorien', 'categories', 't_2'), (1, 1, 'Lieferanten', 'suppliers', 't_3'),
  (3, 2, 'Things', 'things', 't_1');
INSERT INTO meta.relation (workspace_id, kind, on_delete, junction_name) VALUES
  (1, 'one', 'restrict', NULL), (1, 'many_to_many', 'cascade', 't_9');
INSERT INTO meta.field (workspace_id, tbl_id, name, internal_name, physical_column, type, position, required, searchable,
                        relation_id, relation_side, target_tbl_id) VALUES
  (1, 1, 'Name', 'name', 'f_10', 'text', 1, true, true, NULL, NULL, NULL),
  (1, 1, 'Bestand', 'stock', 'f_11', 'number', 2, false, false, NULL, NULL, NULL),
  (1, 1, 'Status', 'status', 'f_12', 'choice', 3, false, false, NULL, NULL, NULL),
  (1, 1, 'Kategorie', 'category', 'f_13', 'link_one', 4, false, false, 1, 'a', 2),
  (1, 2, 'Artikel', 'items', NULL, 'link_many', 2, false, false, 1, 'b', 1),
  (1, 2, 'Name', 'name', 'f_20', 'text', 1, true, true, NULL, NULL, NULL),
  (1, 1, 'Lieferanten', 'suppliers', NULL, 'link_many', 5, false, false, 2, 'a', 3),
  (1, 3, 'Artikel', 'items', NULL, 'link_many', 2, false, false, 2, 'b', 1),
  (1, 3, 'Name', 'name', 'f_30', 'text', 1, true, true, NULL, NULL, NULL),
  (3, 4, 'Name', 'name', 'f_10', 'text', 1, false, false, NULL, NULL, NULL);
UPDATE meta.tbl SET display_field_id = 1 WHERE id = 1;
INSERT INTO meta.choice_option (workspace_id, field_id, label, color, position) VALUES
  (1, 3, 'aktiv', '#2a9d8f', 1), (1, 3, 'gesperrt', '#e76f51', 2), (1, 3, 'ausgelaufen', NULL, 3);
INSERT INTO meta.translation VALUES (1, 'choice_option', 1, 'en', 'active'), (1, 'tbl', 1, 'en', 'Items');
INSERT INTO meta.permission_rule (workspace_id, tbl_id, action, roles, condition) VALUES
  (1, 1, 'read', '{editor,viewer,r1}',
   '{"v": 1, "expr": {"op": "ne", "left": {"op": "field", "name": "status"}, "right": {"op": "lit", "type": "choice", "value": 2}}}'),
  (1, 1, 'edit', '{editor}', NULL);
INSERT INTO meta.view (workspace_id, tbl_id, name, internal_name, is_default, def) VALUES
  (1, 1, 'Alle', 'all', true, '{"v": 1, "columns": ["name", "stock", "status"], "sort": [{"field": "name"}]}'),
  (3, 4, 'All', 'all', true, '{"v": 1, "columns": ["name"]}');
INSERT INTO meta.form_layout (workspace_id, tbl_id, name, is_default, def) VALUES
  (1, 1, 'Standard', true, '{"v": 1, "tabs": []}');
INSERT INTO meta.structure_migration (workspace_id, actor, class, statements, before, after) VALUES
  (1, :'alice', 'instant', '["CREATE TABLE ws_1.t_1 (…)"]', '{}', '{}');
