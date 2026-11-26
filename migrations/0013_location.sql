-- SPDX-License-Identifier: MIT OR Apache-2.0
--
-- Location (plan 3.5): the column of a location field is one value of this
-- type — an address, and a point given by latitude and longitude (WGS 84,
-- degrees). Either part may be missing, but a point has both coordinates
-- (the column's CHECK, made by the engine, holds it to that and to the
-- ranges). One column per field, as for every other type (PROGRESS Q117):
-- whatever walks the fields of a table — statements, history, backup,
-- trash — keeps working. A value whose parts are all missing is never
-- written: no value is NULL. Mind that `x IS NOT NULL` is false for a
-- value of this type that lacks one part; ask `NOT (x IS NULL)`.

-- Written to run again on a database that has it (CREATE TYPE has no
-- IF NOT EXISTS).
DO $nx$
BEGIN
  IF to_regtype('meta.location') IS NULL THEN
    CREATE TYPE meta.location AS (
      address text,
      lat     double precision,
      lon     double precision
    );
  END IF;
END
$nx$;

GRANT USAGE ON TYPE meta.location TO no50kyear_app;
