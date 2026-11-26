# Browser tests

Tests that use No50kyear in a real browser (plan 2.14, PROGRESS Q26). They
are test-only: nothing in this directory is part of the binary, and Node is
needed for nothing else.

    cd e2e
    npm ci
    npx playwright install chromium firefox
    npx playwright test                       # both browsers
    npx playwright test --project=chromium

`server.sh` starts the server the tests use: a database `no50kyear_e2e` on
the development PostgreSQL (`DATABASE_URL`, default the container of
PROGRESS Q1), dropped and made anew on every run, listening on
`127.0.0.1:8099`. The administrator's password is generated per run.

Everything a run leaves is in `e2e/.state` (ignored by git): the server's
log (`server.log`), a picture of every page looked at (`shots/`), and for a
failed test its trace (`results/`).

The tests of a file build on each other and both browsers share the one
database, so a test must not expect what another browser may have changed.
The login is rate-limited: tests call `login` of `tests/helpers.js`, which
logs in once per run and shares the session.
