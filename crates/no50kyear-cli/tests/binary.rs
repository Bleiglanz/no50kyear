// SPDX-License-Identifier: MIT OR Apache-2.0

//! Runs the built binary.

use no50kyear_catalog::testing::TestDb;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Output, Stdio};

fn no50kyear() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_no50kyear"));
    // The tests decide what the environment says.
    for (name, _) in std::env::vars() {
        if name.starts_with("NO50KYEAR_") {
            c.env_remove(name);
        }
    }
    c
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

fn run(c: &mut Command) -> (i32, String, String) {
    let Output {
        status,
        stdout,
        stderr,
    } = c.output().unwrap();
    (status.code().unwrap_or(-1), text(&stdout), text(&stderr))
}

/// The harness is async; the tests here drive a process and are not.
fn block<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// The binary pointed at a test database, with nothing else in its environment.
fn no50kyear_on(t: &TestDb) -> Command {
    let mut c = no50kyear();
    c.env("NO50KYEAR_CONFIG", "").envs(t.env());
    c
}

/// A started server or worker. Killed when the test ends, also by a failed
/// assertion; an orphan would keep the output pipe of the test run open.
struct Running(std::process::Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Running {
    fn start(command: &mut Command) -> (Running, impl Iterator<Item = String> + use<>) {
        let mut child = command
            .env("NO50KYEAR_LOG_FORMAT", "json")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap())
            .lines()
            .map(Result::unwrap);
        (Running(child), lines)
    }

    /// Asks the process to stop as `systemctl stop` or a container runtime would.
    fn terminate(&mut self) -> std::process::ExitStatus {
        Command::new("kill")
            .arg("-TERM")
            .arg(self.0.id().to_string())
            .status()
            .unwrap();
        self.0.wait().unwrap()
    }
}

/// Reads log lines up to and including the first one that contains `part`.
fn until(lines: &mut impl Iterator<Item = String>, part: &str) -> Vec<String> {
    let mut seen = Vec::new();
    for line in lines {
        let hit = line.contains(part);
        seen.push(line);
        if hit {
            return seen;
        }
    }
    panic!("no log line with {part} in {seen:#?}");
}

fn temp_file(name: &str, content: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("no50kyear-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    path
}

#[test]
fn help_lists_the_ten_subcommands() {
    let (code, out, _) = run(no50kyear().arg("--help"));
    assert_eq!(code, 0);
    for name in [
        "serve", "worker", "init", "doctor", "migrate", "backup", "bundle", "restore", "admin",
        "setup",
    ] {
        assert!(
            out.lines().any(|l| l.trim_start().starts_with(name)),
            "{name} missing in:\n{out}"
        );
    }
}

#[test]
fn version_is_printed() {
    let (code, out, _) = run(no50kyear().arg("--version"));
    assert_eq!(code, 0);
    assert_eq!(
        out.trim(),
        format!("no50kyear {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn no_subcommand_is_a_usage_error() {
    let (code, _, err) = run(&mut no50kyear());
    assert_eq!(code, 2);
    assert!(err.contains("Usage: no50kyear"), "{err}");
}

#[test]
fn doctor_shows_the_configuration_without_secrets_and_the_database_state() {
    let t = block(TestDb::migrated());
    let file = temp_file("doctor.toml", "[server]\nlisten = \"127.0.0.1:9911\"\n");
    let (code, out, err) = run(no50kyear_on(&t).arg("doctor").arg("--config").arg(&file));
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        out.contains("configuration: ok") && out.contains("127.0.0.1:9911"),
        "{out}"
    );
    assert!(out.contains(&format!("/ {}", t.name)), "{out}");
    assert!(
        out.contains("database: ok") && out.contains("migrations: ok (at 47)"),
        "{out}"
    );
    // The installation itself: what a superuser provided, the roles, row-level security, disk.
    for line in [
        "privileges: ok",
        "roles: ok",
        "row-level security: ok",
        "structure follow-ups: ok",
        "disk space: ok",
        "server scripts: off",
        concat!("build                    ", env!("CARGO_PKG_VERSION")),
    ] {
        assert!(out.contains(line), "{line} is missing in:\n{out}");
    }
    // Switched on, a script runs in the binary (QuickJS, plan 6.3).
    let (code, on, err) = run(no50kyear_on(&t)
        .arg("doctor")
        .arg("--config")
        .arg(&file)
        .env("NO50KYEAR_SCRIPTS_SERVER", "true"));
    assert_eq!(code, 0, "{on}{err}");
    assert!(
        on.contains("server scripts: ok (2 at once; 1000 ms of JavaScript"),
        "{on}"
    );
    for secret in t
        .env()
        .iter()
        .filter(|(k, _)| k.ends_with("PASSWORD"))
        .map(|(_, v)| v)
    {
        assert!(
            !out.lines()
                .any(|l| l.split_whitespace().any(|w| w == secret)),
            "a password is shown:\n{out}"
        );
    }
}

#[test]
fn doctor_reports_pending_migrations_and_an_unreachable_database() {
    let t = block(TestDb::empty());
    let (code, out, _) = run(no50kyear_on(&t).arg("doctor"));
    assert_eq!(code, 1);
    assert!(
        out.contains("database: ok")
            && out.contains(
                "migrations: 47 pending [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47]; run `no50kyear migrate`"
            ),
        "{out}"
    );

    let (code, out, _) = run(no50kyear_on(&t)
        .arg("doctor")
        .env("NO50KYEAR_DB_APP_PASSWORD", "wrong-password"));
    assert_eq!(code, 1);
    assert!(
        out.contains("database: FAILED: cannot connect to PostgreSQL")
            && out.contains("as no50kyear_app"),
        "{out}"
    );
    assert!(!out.contains("wrong-password"), "{out}");

    let (code, out, _) = run(no50kyear().arg("doctor").env("NO50KYEAR_CONFIG", ""));
    if !std::path::Path::new("/etc/no50kyear/no50kyear.toml").exists() {
        assert_eq!(code, 1);
        assert!(
            out.contains("database: not checked, none is configured"),
            "{out}"
        );
    }
}

#[test]
fn migrate_applies_once_and_check_reports_the_state() {
    let t = block(TestDb::empty());
    let (code, out, err) = run(no50kyear_on(&t).arg("migrate").arg("--check"));
    assert_eq!(code, 6, "{out}{err}");
    assert!(
        out.contains(
            "pending: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47]"
        ),
        "{out}"
    );

    let (code, out, err) = run(no50kyear_on(&t).arg("migrate"));
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out.trim(),
        "applied migration(s) [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47]"
    );

    let (code, out, _) = run(no50kyear_on(&t).arg("migrate"));
    assert_eq!(code, 0);
    assert_eq!(out.trim(), "nothing to do: the database is at migration 47");

    let (code, out, _) = run(no50kyear_on(&t).arg("migrate").arg("--check"));
    assert_eq!(code, 0);
    assert!(
        out.contains(
            "applied: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47]"
        ) && out.contains("pending: []"),
        "{out}"
    );
}

#[test]
fn migrate_with_a_wrong_owner_password_fails_without_showing_it() {
    let t = block(TestDb::empty());
    let (code, _, err) = run(no50kyear_on(&t)
        .arg("migrate")
        .env("NO50KYEAR_DB_OWNER_PASSWORD", "wrong-password"));
    assert_eq!(code, 6, "{err}");
    assert!(
        err.contains("password authentication failed") && !err.contains("wrong-password"),
        "{err}"
    );
}

#[test]
fn serve_refuses_to_start_with_pending_migrations() {
    let t = block(TestDb::empty());
    let (code, out, err) = run(no50kyear_on(&t)
        .arg("serve")
        .env("NO50KYEAR_LISTEN", "127.0.0.1:0"));
    assert_eq!(code, 6, "{out}{err}");
    assert_eq!(
        err.trim(),
        "error: 47 database migration(s) pending ([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47]); run `no50kyear migrate` first"
    );
}

#[test]
fn serve_without_a_database_says_what_to_set() {
    if std::path::Path::new("/etc/no50kyear/no50kyear.toml").exists() {
        return;
    }
    let (code, _, err) = run(no50kyear().arg("serve").env("NO50KYEAR_CONFIG", ""));
    assert_eq!(code, 2);
    assert!(
        err.contains("no database is configured") && err.contains("NO50KYEAR_DB_HOST"),
        "{err}"
    );
}

#[test]
fn serve_with_an_unreachable_database_exits_with_5() {
    let t = block(TestDb::migrated());
    let (code, _, err) = run(no50kyear_on(&t)
        .arg("serve")
        .env("NO50KYEAR_DB_PORT", "1")
        .env("NO50KYEAR_LISTEN", "127.0.0.1:0"));
    assert_eq!(code, 5, "{err}");
    assert!(
        err.contains("cannot connect to PostgreSQL at") && err.contains(":1 as no50kyear_app"),
        "{err}"
    );
}

#[test]
fn an_invalid_configuration_lists_every_problem_and_exits_with_2() {
    let (code, out, err) = run(no50kyear()
        .arg("doctor")
        .env("NO50KYEAR_CONFIG", "")
        .env("NO50KYEAR_LISTEN", "nowhere")
        .env("NO50KYEAR_LOG_LEVEL", "loud"));
    // Without /etc/no50kyear/no50kyear.toml on the test machine only the environment counts.
    if std::path::Path::new("/etc/no50kyear/no50kyear.toml").exists() {
        return;
    }
    assert_eq!(code, 2, "{out}{err}");
    assert!(err.starts_with("the configuration is not valid:"), "{err}");
    assert!(
        err.contains("server.listen (NO50KYEAR_LISTEN)")
            && err.contains("log.level (NO50KYEAR_LOG_LEVEL)"),
        "{err}"
    );
}

#[test]
fn a_named_configuration_file_must_exist() {
    let (code, _, err) = run(no50kyear()
        .arg("serve")
        .arg("--config")
        .arg("/nonexistent/no50kyear.toml"));
    assert_eq!(code, 2);
    assert!(
        err.contains("cannot read the configuration file /nonexistent/no50kyear.toml"),
        "{err}"
    );
}

#[test]
fn an_unknown_key_in_the_file_is_refused() {
    let file = temp_file("typo.toml", "[server]\nlissten = \"127.0.0.1:1\"\n");
    let (code, _, err) = run(no50kyear().arg("doctor").arg("--config").arg(&file));
    assert_eq!(code, 2);
    assert!(err.contains("lissten"), "{err}");
}

#[cfg(unix)]
#[test]
fn serve_answers_logs_json_runs_workers_and_stops_on_sigterm() {
    let t = block(TestDb::migrated());
    let (mut child, mut lines) = Running::start(
        no50kyear_on(&t)
            .arg("serve")
            .env("NO50KYEAR_LISTEN", "127.0.0.1:0"),
    );
    // Port 0: the system picked one; the line says which.
    let start = until(&mut lines, "\"message\":\"listening\"");
    let listening = start.last().unwrap().clone();
    assert!(
        listening.contains("\"migration\":47") && listening.contains("\"workers\":4"),
        "{listening}"
    );
    let addr = listening
        .split("\"listen\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();

    let mut stream = TcpStream::connect(&addr).unwrap();
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
        .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(
        answer.starts_with("HTTP/1.1 200") && answer.ends_with("ok\n"),
        "{answer}"
    );
    assert!(answer.to_lowercase().contains("x-request-id:"), "{answer}");

    let logged = until(&mut lines, "\"message\":\"response\"");
    let request = logged.last().unwrap().clone();
    for part in [
        "\"status\":200",
        "\"path\":\"/healthz\"",
        "\"request_id\":\"",
    ] {
        assert!(request.contains(part), "{part} missing in {request}");
    }

    assert!(child.terminate().success());
    let mut rest: Vec<String> = start;
    rest.extend(logged);
    rest.extend(lines);
    assert!(
        rest.iter()
            .any(|l| l.contains("\"message\":\"worker started\"")),
        "{rest:#?}"
    );
    assert!(
        rest.iter()
            .any(|l| l.contains("\"message\":\"worker stopped\"")),
        "{rest:#?}"
    );
    assert!(
        rest.last().unwrap().contains("\"message\":\"stopped\""),
        "{rest:#?}"
    );
}

#[cfg(unix)]
#[test]
fn serve_with_zero_workers_runs_no_jobs() {
    let t = block(TestDb::migrated());
    let mut command = no50kyear_on(&t);
    command
        .arg("serve")
        .env("NO50KYEAR_LISTEN", "127.0.0.1:0")
        .env("NO50KYEAR_JOBS_WORKERS", "0");
    let (mut child, mut lines) = Running::start(&mut command);
    let start = until(&mut lines, "\"message\":\"listening\"");
    assert!(
        start.last().unwrap().contains("\"workers\":0"),
        "{start:#?}"
    );
    assert!(
        !start.iter().any(|l| l.contains("worker started")),
        "{start:#?}"
    );
    assert!(child.terminate().success());
    assert_eq!(
        block(t.count("SELECT count(*) FROM meta.job_schedule")),
        0,
        "no worker, no built-in schedules"
    );
}

#[cfg(unix)]
#[test]
fn worker_runs_a_queued_job_and_stops_on_sigterm() {
    let t = block(TestDb::migrated());
    block(t.owner_sql(
        "INSERT INTO meta.job (workspace_id, kind, payload, state, finished_at) \
           VALUES (NULL, 'old', '{}', 'done', now() - interval '60 days'); \
         INSERT INTO meta.job (workspace_id, kind, payload) VALUES (NULL, 'jobs.purge', '{\"days\": 30}')",
    ));
    let (mut child, mut lines) = Running::start(no50kyear_on(&t).arg("worker"));
    // The purge job logs what it removed.
    let seen = until(&mut lines, "finished jobs purged");
    assert!(
        seen.iter()
            .any(|l| l.contains("\"message\":\"worker started\"") && l.contains("jobs.purge")),
        "{seen:#?}"
    );
    assert!(seen.last().unwrap().contains("\"removed\":1"), "{seen:#?}");

    assert!(child.terminate().success());
    let rest: Vec<String> = lines.collect();
    assert!(
        rest.last().unwrap().contains("\"message\":\"stopped\""),
        "{rest:#?}"
    );

    let old = block(t.count("SELECT count(*) FROM meta.job WHERE kind = 'old'"));
    let schedules =
        block(t.count("SELECT count(*) FROM meta.job_schedule WHERE workspace_id IS NULL"));
    assert_eq!(
        (old, schedules),
        (0, 6),
        "the old job is gone and the built-in schedules exist"
    );
}

#[test]
fn a_worker_process_without_workers_is_a_configuration_error() {
    let t = block(TestDb::migrated());
    let (code, _, err) = run(no50kyear_on(&t)
        .arg("worker")
        .env("NO50KYEAR_JOBS_WORKERS", "0"));
    assert_eq!(code, 2);
    assert!(
        err.contains("jobs.workers") && err.contains("at least 1"),
        "{err}"
    );
}

// ---------------------------------------------------------------- admin, login

/// One HTTP request over a fresh connection; the whole answer as text.
fn http(addr: &str, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

/// The value of a cookie an answer sets.
fn cookie_of(answer: &str, name: &str) -> String {
    let marker = format!("set-cookie: {name}=");
    let line = answer
        .lines()
        .find(|l| l.to_lowercase().starts_with(&marker))
        .unwrap_or_else(|| panic!("no cookie {name} in {answer}"));
    line[marker.len()..].split(';').next().unwrap().to_string()
}

fn field_of(answer: &str, name: &str) -> String {
    let marker = format!("name=\"{name}\" value=\"");
    let start = answer
        .find(&marker)
        .unwrap_or_else(|| panic!("no field {name} in {answer}"))
        + marker.len();
    answer[start..].split('"').next().unwrap().to_string()
}

fn with_stdin(command: &mut Command, input: &str) -> (i32, String, String) {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        out.status.code().unwrap_or(-1),
        text(&out.stdout),
        text(&out.stderr),
    )
}

#[test]
fn admin_without_a_task_is_a_usage_error() {
    let (code, _, err) = run(no50kyear().arg("admin"));
    assert_eq!(code, 2);
    assert!(
        err.contains("create-user") && err.contains("reset-password"),
        "{err}"
    );
}

#[test]
fn create_user_says_what_is_wrong_with_its_input() {
    let t = block(TestDb::migrated());
    let (code, out, err) = with_stdin(
        no50kyear_on(&t).args([
            "admin",
            "create-user",
            "--email",
            "nobody",
            "--name",
            " ",
            "--locale",
            "fr",
            "--password-stdin",
        ]),
        "short\n",
    );
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(
        err.trim(),
        "error: --email is not an e-mail address; --name must have 1 to 200 characters; \
         --locale must be de or en; the password must have at least 10 characters"
    );
    let (code, _, err) = run(no50kyear_on(&t).args([
        "admin",
        "create-user",
        "--email",
        "a@example.org",
        "--name",
        "A",
        "--time-zone",
        "Mars/Olympus",
    ]));
    assert_eq!(code, 1);
    assert!(
        err.contains("--time-zone is not a time zone the database knows"),
        "{err}"
    );
    assert_eq!(block(t.count("SELECT count(*) FROM meta.usr")), 0);

    let (code, _, err) =
        run(no50kyear_on(&t).args(["admin", "reset-password", "--email", "a@example.org"]));
    assert_eq!(code, 1);
    assert_eq!(err.trim(), "error: no user has this e-mail address");

    // Without migrations there is nothing to create a user in.
    let empty = block(TestDb::empty());
    let (code, _, err) = run(no50kyear_on(&empty).args([
        "admin",
        "create-user",
        "--email",
        "a@example.org",
        "--name",
        "A",
    ]));
    assert_eq!(code, 6, "{err}");
}

#[cfg(unix)]
#[test]
fn a_user_created_on_the_command_line_logs_in_and_out_over_http() {
    let t = block(TestDb::migrated());
    let (code, out, err) = run(no50kyear_on(&t).args([
        "admin",
        "create-user",
        "--email",
        "anna@example.org",
        "--name",
        "Anna Schmidt",
        "--admin",
        "--locale",
        "de",
        "--time-zone",
        "Europe/Berlin",
    ]));
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.starts_with("created user anna@example.org ("), "{out}");
    let password = out
        .lines()
        .find_map(|l| l.strip_prefix("password: "))
        .expect("the generated password is printed")
        .to_string();
    assert_eq!(password.len(), 20);

    // The same address again.
    let (code, _, err) = run(no50kyear_on(&t).args([
        "admin",
        "create-user",
        "--email",
        "ANNA@example.org",
        "--name",
        "Other",
    ]));
    assert_eq!(code, 1);
    assert_eq!(
        err.trim(),
        "error: a user with this e-mail address exists already"
    );

    let (mut child, mut lines) = Running::start(
        no50kyear_on(&t)
            .arg("serve")
            .env("NO50KYEAR_LISTEN", "127.0.0.1:0"),
    );
    let start = until(&mut lines, "\"message\":\"listening\"");
    let addr = start
        .last()
        .unwrap()
        .split("\"listen\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap()
        .to_string();
    let get = |path: &str, cookie: &str| {
        http(
            &addr,
            &format!(
                "GET {path} HTTP/1.1\r\nHost: x\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n"
            ),
        )
    };
    let post = |path: &str, cookie: &str, form: &str| {
        http(
            &addr,
            &format!(
                "POST {path} HTTP/1.1\r\nHost: x\r\nCookie: {cookie}\r\n\
                 Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{form}",
                form.len()
            ),
        )
    };

    // Not logged in: to the login page, which is German for this browser's profile only after login.
    assert!(get("/", "x=1").starts_with("HTTP/1.1 303"));
    let page = get("/login", "x=1");
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    let visitor = format!(
        "no50kyear_visitor={}",
        cookie_of(&page, "no50kyear_visitor")
    );
    let form = format!(
        "_csrf={}&email=anna%40example.org&password={password}",
        field_of(&page, "_csrf")
    );
    // Without the token: refused.
    let refused = post(
        "/login",
        &visitor,
        &format!("email=anna%40example.org&password={password}"),
    );
    assert!(refused.starts_with("HTTP/1.1 403"), "{refused}");
    let answer = post("/login", &visitor, &form);
    assert!(answer.starts_with("HTTP/1.1 303"), "{answer}");
    let session = format!(
        "no50kyear_session={}",
        cookie_of(&answer, "no50kyear_session")
    );

    let home = get("/", &session);
    assert!(home.starts_with("HTTP/1.1 200"), "{home}");
    assert!(
        home.contains("<a href=\"/account\">Anna Schmidt</a>") && home.contains("Abmelden"),
        "{home}"
    );
    assert!(home.contains("/assets/"), "the page links its stylesheet");

    // The request log names the user of a request with a session.
    let user: String = block(async { sqlx_scalar(&t, "SELECT id::text FROM meta.usr").await });
    let mut logged = until(&mut lines, &format!("\"actor\":\"{user}\""));
    let line = logged.pop().unwrap();
    assert!(
        line.contains("\"path\":\"/\"") || line.contains("\"path\":\"/login\""),
        "{line}"
    );
    assert!(
        !line.contains(&session["no50kyear_session=".len()..]),
        "the token is not in the log"
    );

    // A new password from the command line ends the session.
    let (code, out, err) = with_stdin(
        no50kyear_on(&t).args([
            "admin",
            "reset-password",
            "--email",
            "anna@example.org",
            "--password-stdin",
        ]),
        "a completely new password\n",
    );
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        !out.contains("a completely new password"),
        "a given password is not echoed"
    );
    assert!(get("/", &session).starts_with("HTTP/1.1 303"));

    let page = get("/login", &visitor);
    let old = post(
        "/login",
        &visitor,
        &format!(
            "_csrf={}&email=anna%40example.org&password={password}",
            field_of(&page, "_csrf")
        ),
    );
    assert!(old.starts_with("HTTP/1.1 401"), "{old}");
    let new = post(
        "/login",
        &visitor,
        &format!(
            "_csrf={}&email=anna%40example.org&password=a+completely+new+password",
            field_of(&page, "_csrf")
        ),
    );
    assert!(new.starts_with("HTTP/1.1 303"), "{new}");
    let session = format!("no50kyear_session={}", cookie_of(&new, "no50kyear_session"));

    // Logout.
    let home = get("/", &session);
    let out = post(
        "/logout",
        &session,
        &format!("_csrf={}", field_of(&home, "_csrf")),
    );
    assert!(out.starts_with("HTTP/1.1 303"), "{out}");
    assert!(get("/", &session).starts_with("HTTP/1.1 303"));

    assert!(child.terminate().success());
    let rest: Vec<String> = lines.collect();
    assert!(
        rest.iter()
            .chain(&logged)
            .chain(&start)
            .all(|l| !l.contains(&password)),
        "no password in the log"
    );
}

async fn sqlx_scalar(t: &TestDb, sql: &str) -> String {
    use no50kyear_catalog::testing::scalar_text;
    scalar_text(t, sql).await
}

// ---------------------------------------------------------------- init

/// (user, password) of the superuser in `DATABASE_URL`.
fn superuser() -> (String, String) {
    let url = std::env::var("DATABASE_URL").expect("DATABASE_URL");
    let rest = url.split("://").nth(1).expect("a URL");
    let login = rest.split('@').next().expect("user:password@");
    let (user, password) = login.split_once(':').expect("user:password");
    (user.to_string(), password.to_string())
}

/// The binary pointed at a database that does not exist yet, on the test
/// server, with the passwords the roles of that server have.
fn no50kyear_for_new_database(t: &TestDb, name: &str) -> Command {
    let mut c = no50kyear_on(t);
    c.env("NO50KYEAR_DB_NAME", name)
        .env("NO50KYEAR_INIT_WAIT", "2");
    c
}

fn with_superuser(c: &mut Command) -> &mut Command {
    let (user, password) = superuser();
    c.env("NO50KYEAR_DB_SUPERUSER", user)
        .env("NO50KYEAR_DB_SUPERUSER_PASSWORD", password)
}

#[test]
fn init_prepares_an_empty_database_creates_the_first_administrator_and_can_be_repeated() {
    // A test database only to learn where the server is; `init` gets a name of its own.
    let t = block(TestDb::migrated());
    let name = format!("{}_init", t.name);
    let admin = |c: &mut Command| {
        with_superuser(c)
            .env("NO50KYEAR_ADMIN_EMAIL", "root@example.org")
            .env("NO50KYEAR_ADMIN_PASSWORD", "a first password")
            .arg("init");
    };

    let mut first = no50kyear_for_new_database(&t, &name);
    admin(&mut first);
    let (code, out, err) = run(&mut first);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains(&format!("created database {name}")), "{out}");
    assert!(
        out.contains(
            "applied migration(s) [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47]"
        ),
        "{out}"
    );
    assert!(
        out.contains("created the first administrator root@example.org"),
        "{out}"
    );
    assert!(out.contains("init done in "), "{out}");
    // The administrator's password is in nothing it says. (The superuser's
    // cannot be looked for: on a development server it is a word like "no50kyear".)
    assert!(
        !out.contains("a first password") && !err.contains("a first password"),
        "{out}{err}"
    );

    // Again: nothing is created a second time, and another administrator is not made.
    let mut second = no50kyear_for_new_database(&t, &name);
    with_superuser(&mut second)
        .env("NO50KYEAR_ADMIN_EMAIL", "other@example.org")
        .env("NO50KYEAR_ADMIN_PASSWORD", "another password")
        .arg("init");
    let (code, out, err) = run(&mut second);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        !out.contains("created") && !out.contains("applied"),
        "{out}"
    );

    // The database is what the rest of No50kyear expects: doctor is content, the
    // administrator exists, and the server starts without a superuser.
    let (code, out, _) = run(no50kyear_for_new_database(&t, &name).arg("doctor"));
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("migrations: ok (at 47)"), "{out}");
    let (code, _, err) = run(no50kyear_for_new_database(&t, &name).args([
        "admin",
        "create-user",
        "--email",
        "root@example.org",
        "--name",
        "Root",
    ]));
    assert_eq!(code, 1);
    assert!(
        err.contains("a user with this e-mail address exists already"),
        "{err}"
    );
    let (code, _, err) = run(no50kyear_for_new_database(&t, &name).args([
        "admin",
        "create-user",
        "--email",
        "other@example.org",
        "--name",
        "Other",
    ]));
    assert_eq!(
        code, 0,
        "the second run made no second administrator: {err}"
    );

    // `serve --init` on a prepared database: init says nothing was to do, then the server listens.
    let mut serving = no50kyear_for_new_database(&t, &name);
    serving
        .args(["serve", "--init"])
        .env("NO50KYEAR_LISTEN", "127.0.0.1:0");
    let (mut child, mut lines) = Running::start(&mut serving);
    let seen = until(&mut lines, "\"message\":\"listening\"");
    assert!(
        seen.iter().any(|line| line.starts_with("init done in ")),
        "{seen:#?}"
    );
    assert!(child.terminate().success());

    block(t.superuser_sql(&format!("DROP DATABASE \"{name}\" WITH (FORCE)")));
}

#[test]
fn init_without_a_superuser_says_what_an_administrator_has_to_run() {
    let t = block(TestDb::migrated());
    let name = format!("{}_missing", t.name);
    // The database does not exist, and No50kyear was given nobody who could create it.
    let (code, out, err) = run(no50kyear_for_new_database(&t, &name).arg("init"));
    assert_eq!(code, 4, "{out}{err}");
    assert!(
        err.contains("No superuser is configured (NO50KYEAR_DB_SUPERUSER)"),
        "{err}"
    );
    for statement in [
        "CREATE ROLE no50kyear_owner LOGIN BYPASSRLS PASSWORD '<password of no50kyear_owner>';",
        &format!("CREATE DATABASE \"{name}\" OWNER no50kyear_owner;"),
        "CREATE EXTENSION IF NOT EXISTS pg_trgm;",
        &format!("REVOKE TEMPORARY ON DATABASE \"{name}\" FROM PUBLIC;"),
    ] {
        assert!(err.contains(statement), "{statement} is missing in:\n{err}");
    }
    // The same text without trying anything, for the administrator's own script.
    let (code, out, _) = run(no50kyear_for_new_database(&t, &name).args(["init", "--print-sql"]));
    assert_eq!(code, 0);
    assert!(out.starts_with("-- Run as a PostgreSQL superuser"), "{out}");
    assert!(out.contains("GRANT CONNECT ON DATABASE"), "{out}");
    // Placeholders, not the passwords of this installation.
    assert!(!out.contains("PASSWORD 'owner'"), "{out}");

    // A database that exists but was not prepared: each missing piece is named.
    block(t.superuser_sql(&format!("CREATE DATABASE \"{name}\" OWNER no50kyear_owner")));
    let (code, _, err) = run(no50kyear_for_new_database(&t, &name).arg("init"));
    assert_eq!(code, 4, "{err}");
    assert!(err.contains("A superuser has to run:"), "{err}");
    assert!(
        err.contains("CREATE EXTENSION pg_trgm;") && err.contains("CREATE EXTENSION btree_gist;"),
        "{err}"
    );
    assert!(
        err.contains(&format!(
            "REVOKE TEMPORARY ON DATABASE \"{name}\" FROM PUBLIC;"
        )) || err.contains(&format!("REVOKE TEMPORARY ON DATABASE {name} FROM PUBLIC;")),
        "{err}"
    );
    // Nothing was migrated into a database that is not ready.
    let (code, out, _) = run(no50kyear_for_new_database(&t, &name).args(["migrate", "--check"]));
    assert_eq!(code, 6, "{out}");
    block(t.superuser_sql(&format!("DROP DATABASE \"{name}\" WITH (FORCE)")));
}

#[test]
fn init_fails_fast_on_a_wrong_password_and_gives_up_on_a_server_that_is_not_there() {
    let t = block(TestDb::migrated());
    let name = format!("{}_never", t.name);
    let mut wrong = no50kyear_for_new_database(&t, &name);
    wrong
        .env("NO50KYEAR_DB_SUPERUSER", "postgres")
        .env("NO50KYEAR_DB_SUPERUSER_PASSWORD", "not the password")
        .arg("init");
    let started = std::time::Instant::now();
    let (code, out, err) = run(&mut wrong);
    assert_eq!(code, 4, "{out}{err}");
    assert!(
        err.contains("connecting as postgres to database postgres"),
        "{err}"
    );
    assert!(!err.contains("not the password"), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(2));

    let mut nowhere = no50kyear_for_new_database(&t, &name);
    nowhere
        .env("NO50KYEAR_DB_PORT", "1")
        .env("NO50KYEAR_INIT_WAIT", "1")
        .arg("init");
    let (code, out, err) = run(&mut nowhere);
    assert_eq!(code, 5, "{out}{err}");
    assert!(out.contains("waiting for PostgreSQL at"), "{out}");
    assert!(err.contains("after 1 s"), "{err}");

    // A first administrator whose password is too short is a configuration error, named as such.
    let created = format!("{}_short", t.name);
    let mut short = no50kyear_for_new_database(&t, &created);
    with_superuser(&mut short)
        .env("NO50KYEAR_ADMIN_EMAIL", "root@example.org")
        .env("NO50KYEAR_ADMIN_PASSWORD", "short")
        .arg("init");
    let (code, _, err) = run(&mut short);
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("the first administrator") && err.contains("at least 10 characters"),
        "{err}"
    );
    block(t.superuser_sql(&format!(
        "DROP DATABASE IF EXISTS \"{created}\" WITH (FORCE)"
    )));
}

#[test]
fn doctor_finds_a_table_without_forced_row_security_and_a_role_that_is_too_strong() {
    let t = block(TestDb::migrated());
    // A table in a workspace schema that someone created by hand, and an extension that went missing.
    block(t.owner_sql(
        "CREATE SCHEMA ws_77; CREATE TABLE ws_77.t_1 (id bigint); \
         ALTER TABLE meta.setting NO FORCE ROW LEVEL SECURITY",
    ));
    block(t.superuser_sql("DROP EXTENSION btree_gist"));
    let (code, out, _) = run(no50kyear_on(&t).arg("doctor"));
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("privileges: a superuser has to run:\n  CREATE EXTENSION btree_gist;"),
        "{out}"
    );
    assert!(
        out.contains("row-level security: NOT forced on 2 table(s):\n  meta.setting\n  ws_77.t_1"),
        "{out}"
    );
    assert!(out.contains("roles: ok"), "{out}");
    // The problems are named; the checks that pass still say so.
    assert!(
        out.contains("migrations: ok") && out.contains("disk space: ok"),
        "{out}"
    );
}

#[test]
fn role_passwords_that_are_not_given_are_generated_once_and_kept_in_the_data_directory() {
    let dir = std::env::temp_dir().join(format!("no50kyear-test-data-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // No server behind this port: nothing in any database is touched by this test.
    let doctor = || {
        let mut c = no50kyear();
        c.env("NO50KYEAR_CONFIG", "")
            .env("NO50KYEAR_DB_HOST", "127.0.0.1")
            .env("NO50KYEAR_DB_PORT", "1")
            .env("NO50KYEAR_DB_SUPERUSER", "postgres")
            .env("NO50KYEAR_DB_SUPERUSER_PASSWORD", "of the superuser")
            .env("NO50KYEAR_DB_APP_PASSWORD", "given by hand")
            .env("NO50KYEAR_DATA_DIR", &dir)
            .arg("doctor");
        run(&mut c)
    };
    let (code, out, err) = doctor();
    assert_eq!(code, 1, "{out}{err}");
    assert!(
        out.contains("configuration: ok")
            && out.contains("role passwords           set (not shown)"),
        "{out}"
    );
    // Owner and auth were not given: one file each. The app password was given: no file.
    let read = |name: &str| std::fs::read_to_string(dir.join(name));
    let owner = read("db-owner.password").unwrap();
    let auth = read("db-auth.password").unwrap();
    assert!(read("db-app.password").is_err());
    assert_eq!((owner.len(), auth.len()), (43, 43));
    assert_ne!(owner, auth);
    assert!(
        !out.contains(&owner) && !out.contains(&auth) && !err.contains(&owner),
        "{out}{err}"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.join("db-owner.password"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // The next start finds them and makes no new ones.
    doctor();
    assert_eq!(read("db-owner.password").unwrap(), owner);
    assert_eq!(read("db-auth.password").unwrap(), auth);
    std::fs::remove_dir_all(&dir).unwrap();

    // Without a data directory there is nowhere to keep them: the configuration says what is missing.
    let mut c = no50kyear();
    c.env("NO50KYEAR_CONFIG", "")
        .env("NO50KYEAR_DB_HOST", "127.0.0.1")
        .env("NO50KYEAR_DB_SUPERUSER", "postgres")
        .env("NO50KYEAR_DB_SUPERUSER_PASSWORD", "of the superuser")
        .arg("doctor");
    let (code, _, err) = run(&mut c);
    assert_eq!(code, 2);
    assert!(err.contains("database.owner_password (NO50KYEAR_DB_OWNER_PASSWORD or NO50KYEAR_DB_OWNER_PASSWORD_FILE) is not set"), "{err}");
}

#[test]
fn backup_and_restore_say_what_is_missing_and_leave_nothing_behind() {
    let t = block(TestDb::empty());
    let (code, _, err) = run(no50kyear_on(&t).arg("migrate"));
    assert_eq!(code, 0, "{err}");
    let dir = std::env::temp_dir().join(format!("no50kyear-cli-backup-{}", t.name));
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("none.zip");

    // A workspace that is not there.
    let (code, _, err) = run(no50kyear_on(&t)
        .arg("backup")
        .arg("7")
        .arg("--out")
        .arg(&out));
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("backup of workspace 7 failed: workspace.not_found"),
        "{err}"
    );
    assert!(!out.exists());
    // Without a place to write to.
    let (code, _, err) = run(no50kyear_on(&t).arg("backup").arg("7"));
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--out FILE"), "{err}");

    // A restore in nobody's name, and of a file that is no backup.
    let broken = dir.join("broken.zip");
    std::fs::write(&broken, b"not an archive").unwrap();
    let (code, _, err) = run(no50kyear_on(&t)
        .arg("restore")
        .arg(&broken)
        .arg("--organization")
        .arg("1")
        .arg("--as")
        .arg("nobody@example.org"));
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("--as nobody@example.org: there is no active user with this address"),
        "{err}"
    );
    let (code, _, err) = run(no50kyear_on(&t).arg("restore").arg(&broken));
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--organization"), "{err}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn restore_with_adopt_makes_everything_the_restorers_and_adds_nobody() {
    let t = block(block(TestDb::migrated()).with_inventory());
    let (code, _, err) = run(no50kyear_on(&t).args([
        "admin",
        "create-user",
        "--email",
        "builder@example.org",
        "--name",
        "Builder",
    ]));
    assert_eq!(code, 0, "{err}");
    block(t.owner_sql(
        "INSERT INTO meta.organization_member \
         SELECT 1, id, true FROM meta.usr WHERE email = 'builder@example.org'",
    ));
    let sample =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/samples/inventory.zip");
    let people = || block(t.count("SELECT count(*) FROM meta.usr WHERE kind = 'person'"));
    let before = people();

    // Adopted: the sample's records and automations are the builder's, and no
    // placeholder is made for the people the backup names.
    let (code, out, err) = run(no50kyear_on(&t)
        .arg("restore")
        .arg(&sample)
        .args(["--organization", "1", "--as", "builder@example.org"])
        .args(["--name", "Adopted", "--adopt"]));
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("restored as workspace"), "{out}");
    assert_eq!(people(), before);
    let adopted = block(t.count("SELECT id FROM meta.workspace WHERE name = 'Adopted'"));
    let items = block(no50kyear_catalog::testing::scalar_text(
        &t,
        &format!(
            "SELECT w.schema_name || '.' || t.physical_name FROM meta.tbl t \
             JOIN meta.workspace w ON w.id = t.workspace_id \
             WHERE w.id = {adopted} AND t.internal_name = 'items'"
        ),
    ));
    assert_eq!(
        block(t.count(&format!(
            "SELECT count(*) FROM {items} WHERE created_by IS DISTINCT FROM \
             (SELECT id FROM meta.usr WHERE email = 'builder@example.org')"
        ))),
        0
    );
    assert!(block(t.count(&format!("SELECT count(*) FROM {items}"))) > 0);
    assert_eq!(
        block(t.count(&format!(
            "SELECT count(*) FROM meta.membership WHERE workspace_id = {adopted}"
        ))),
        1
    );

    // Without it, the backup's author comes along as a placeholder.
    let (code, out, err) = run(no50kyear_on(&t).arg("restore").arg(&sample).args([
        "--organization",
        "1",
        "--as",
        "builder@example.org",
    ]));
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(people(), before + 1);

    // A replacement keeps its members; adopting is for a new workspace only.
    let (code, _, err) = run(no50kyear_on(&t).arg("restore").arg(&sample).args([
        "--replace",
        "1",
        "--as",
        "builder@example.org",
        "--adopt",
    ]));
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--adopt"), "{err}");
}

#[test]
fn an_app_is_exported_as_a_bundle_and_restored_as_a_workspace_of_its_own() {
    let t = block(block(TestDb::migrated()).with_inventory());
    let (code, _, err) = run(no50kyear_on(&t).args([
        "admin",
        "create-user",
        "--email",
        "builder@example.org",
        "--name",
        "Builder",
    ]));
    assert_eq!(code, 0, "{err}");
    block(t.owner_sql(
        "INSERT INTO meta.organization_member \
         SELECT 1, id, true FROM meta.usr WHERE email = 'builder@example.org'",
    ));
    let sample =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/samples/inventory.zip");
    let (code, out, err) = run(no50kyear_on(&t).arg("restore").arg(&sample).args([
        "--organization",
        "1",
        "--as",
        "builder@example.org",
        "--adopt",
    ]));
    assert_eq!(code, 0, "{out}{err}");
    let from = block(t.count("SELECT max(id) FROM meta.workspace"));
    let bundle = std::env::temp_dir().join(format!("no50kyear-bundle-{}.zip", std::process::id()));

    // Only an administrator of the workspace exports it.
    let (code, _, err) = run(no50kyear_on(&t)
        .args(["bundle", "export", &from.to_string(), "inventory", "--data"])
        .arg("--out")
        .arg(&bundle)
        .args(["--as", "nobody@example.org"]));
    assert_eq!(code, 2, "{err}");
    let (code, out, err) = run(no50kyear_on(&t)
        .args(["bundle", "export", &from.to_string(), "inventory", "--data"])
        .arg("--out")
        .arg(&bundle)
        .args(["--as", "builder@example.org"]));
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("wrote the bundle of app inventory"), "{out}");

    // Into the same workspace: its tables are there.
    let (code, _, err) = run(no50kyear_on(&t)
        .args(["bundle", "import"])
        .arg(&bundle)
        .args([
            "--workspace",
            &from.to_string(),
            "--as",
            "builder@example.org",
        ]));
    assert_eq!(code, 2, "{err}");
    assert!(
        err.contains("bundle.tables_taken") && err.contains("categories"),
        "{err}"
    );
    // Over the app it came from: everything is alike, nothing is listed.
    let (code, out, err) = run(no50kyear_on(&t)
        .args(["bundle", "import"])
        .arg(&bundle)
        .args(["--workspace", &from.to_string(), "--into", "inventory"])
        .args(["--as", "builder@example.org"]));
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(
        out.trim(),
        format!("imported over app inventory of workspace {from}:")
    );
    // A bundle replaces no workspace.
    let (code, _, err) = run(no50kyear_on(&t).arg("restore").arg(&bundle).args([
        "--replace",
        &from.to_string(),
        "--as",
        "builder@example.org",
    ]));
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("restore.app_bundle"), "{err}");

    // Restored, it is a workspace named after the app, with its records.
    let (code, out, err) = run(no50kyear_on(&t).arg("restore").arg(&bundle).args([
        "--organization",
        "1",
        "--as",
        "builder@example.org",
        "--adopt",
    ]));
    assert_eq!(code, 0, "{out}{err}");
    let made = block(t.count("SELECT max(id) FROM meta.workspace"));
    assert!(made > from);
    assert_eq!(
        block(no50kyear_catalog::testing::scalar_text(
            &t,
            &format!("SELECT name FROM meta.workspace WHERE id = {made}")
        )),
        "Inventory"
    );
    for table in ["items", "stock_movements"] {
        assert_eq!(
            block(t.count(&format!("SELECT count(*) FROM ws_{made}_v.{table}"))),
            block(t.count(&format!("SELECT count(*) FROM ws_{from}_v.{table}"))),
            "{table}"
        );
    }
    let _ = std::fs::remove_file(&bundle);
}

/// Release 1.3 (PROGRESS Q167 (8)): `setup` asks its questions (here from a
/// pipe), writes the configuration file, prepares a new database through
/// `init` and prints the first administrator's password once; a second run
/// over the same file refuses.
#[test]
fn setup_writes_the_configuration_and_prepares_the_database() {
    let t = block(TestDb::migrated());
    let name = format!("{}_setup", t.name);
    let dir = std::env::temp_dir().join(format!("no50kyear-setup-{}", t.name));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("etc").join("no50kyear.toml");
    let data = dir.join("data");
    // Data directory, listen, public address, server, port, database,
    // superuser, administrator. The database settings of the test server
    // come from the environment, which goes before the file.
    let answers = format!(
        "{}\n127.0.0.1:8099\n\n\n\n{name}\n\nroot@example.org\n",
        data.display()
    );
    let setup = |answers: &str| {
        let mut c = no50kyear_for_new_database(&t, &name);
        with_superuser(&mut c)
            .arg("--config")
            .arg(&file)
            .arg("setup");
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(answers.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        (
            out.status.code().unwrap_or(-1),
            text(&out.stdout),
            text(&out.stderr),
        )
    };
    let (code, out, err) = setup(&answers);
    assert_eq!(code, 0, "{out}{err}");
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(written.contains(&format!("name = \"{name}\"")), "{written}");
    assert!(written.contains("listen = \"127.0.0.1:8099\""), "{written}");
    assert!(
        !written.contains("password"),
        "no password in the file: {written}"
    );
    assert!(out.contains(&format!("created database {name}")), "{out}");
    assert!(
        out.contains("created the first administrator root@example.org"),
        "{out}"
    );
    let password = out
        .split("with the password\n\n    ")
        .nth(1)
        .and_then(|rest| rest.lines().next())
        .expect("the password, once");
    assert!(password.len() >= 16, "{password}");
    let (code, out, _) = run(no50kyear_for_new_database(&t, &name)
        .arg("--config")
        .arg(&file)
        .arg("doctor"));
    assert_eq!(code, 0, "{out}");
    // The file is there: setup does not write over it.
    let (code, _, err) = setup(&answers);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("is there already"), "{err}");
    block(t.superuser_sql(&format!("DROP DATABASE \"{name}\" WITH (FORCE)")));

    // A wrong superuser password: init fails, and the file is gone again.
    let other = dir.join("other.toml");
    let mut c = no50kyear_for_new_database(&t, &format!("{name}_2"));
    with_superuser(&mut c)
        .env("NO50KYEAR_DB_SUPERUSER_PASSWORD", "not the password")
        .arg("--config")
        .arg(&other)
        .arg("setup");
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(answers.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_ne!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert!(!other.exists(), "the file of a failed setup is left");
    let _ = std::fs::remove_dir_all(&dir);
}
