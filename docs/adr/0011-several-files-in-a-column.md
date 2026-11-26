# ADR 11 — Several files of a record are an array column

Status: accepted 2026-11-23 (decided by the project owner, PROGRESS Q99). Replaces one sentence of ADR 6.

## Context

ADR 6 says: "`document` is one row per stored file; multi-file fields use a junction table in the workspace schema." The frozen catalog does not fit that sentence: `meta.field` has `CHECK ((type = 'link_many') = (physical_column IS NULL))`, so a field of type `files` must have a physical column. The plan (2.6) also names an "attachments tab per record when enabled for the table", which needs a place for the files of a record that belong to no field.

## Decision

1. A field of type `files` is a real column `f_<n> bigint[]` on the user table: the ids of its documents (`meta.document`) in the order they were put there, none twice, at most 50; no files is NULL. No foreign key, as for options, users and single files (PROGRESS Q89, Q98).
2. The column always has a GIN index: "which record holds this document" is asked by every download.
3. There is no junction table for files and no separate store of attachments. "Attachments enabled for a table" means: the table is created with a `files` field named "Attachments". It is a field like any other afterwards — it can be renamed, limited to roles, put into the trash.

The sentence of ADR 6 quoted above reads from now on: "`document` is one row per stored file; a field for several files holds their ids in an array column (ADR 11)." Nothing else of ADR 6 changes, and no migration is needed: the catalog allows this as it is.

## Consequences

- History, readable views, grants, trash and purge work for `files` as for every column; the engine has no special case beyond the type of the column and of its index.
- A document can be in several records and fields. Whether one is still held is found by looking at the file columns; the cleanup of documents that nothing holds does exactly that and must know every place a document id can be.
- There is no per-file data in a record (caption, order by anything but position). If that is ever wanted it needs a new decision.
- Restoring a workspace into another instance remaps document ids inside arrays too (ADR 6 §"open": not built).
