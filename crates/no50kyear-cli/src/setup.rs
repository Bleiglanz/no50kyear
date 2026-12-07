// SPDX-License-Identifier: MIT OR Apache-2.0

//! `no50kyear setup` (release 1.3, PROGRESS Q167 (8)): the first
//! installation by questions, on every platform. It asks where things go,
//! writes the configuration file, runs `init` with the database superuser
//! for that one run (never written anywhere) and a generated password for
//! the first administrator, which it prints once; on Windows it offers to
//! install the service. Every question has a default (Enter takes it), and
//! the answers can come from a pipe: one line each.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use no50kyear_core::config::Secret;

use crate::{EXIT_CONFIG, Failure, bootstrap, settings};

/// Where the configuration, the data and the log go by default.
struct Defaults {
    config: &'static str,
    data_dir: &'static str,
}

fn defaults() -> Defaults {
    if cfg!(windows) {
        Defaults {
            config: r"C:\ProgramData\no50kyear\no50kyear.toml",
            data_dir: r"C:\ProgramData\no50kyear\data",
        }
    } else if cfg!(target_os = "macos") {
        Defaults {
            config: "/usr/local/etc/no50kyear/no50kyear.toml",
            data_dir: "/usr/local/var/no50kyear",
        }
    } else {
        Defaults {
            config: "/etc/no50kyear/no50kyear.toml",
            data_dir: "/var/lib/no50kyear",
        }
    }
}

/// The questions, read from `input`, asked on `output`.
struct Asking<'a> {
    input: &'a mut dyn BufRead,
    output: &'a mut dyn Write,
}

impl Asking<'_> {
    fn ask(&mut self, question: &str, default: &str) -> Result<String, Failure> {
        if default.is_empty() {
            write!(self.output, "{question}: ")
        } else {
            write!(self.output, "{question} [{default}]: ")
        }
        .and_then(|()| self.output.flush())
        .map_err(|e| Failure(1, format!("cannot write the question: {e}\n")))?;
        let mut line = String::new();
        let read = self
            .input
            .read_line(&mut line)
            .map_err(|e| Failure(1, format!("cannot read the answer: {e}\n")))?;
        if read == 0 {
            // The input ended: what is left takes its defaults, and a
            // question without one cannot be answered any more.
            writeln!(self.output).ok();
            if default.is_empty() {
                return Err(Failure(
                    EXIT_CONFIG,
                    format!("the input ended before \"{question}\" was answered\n"),
                ));
            }
        }
        let answer = line.trim();
        Ok(if answer.is_empty() {
            default.to_string()
        } else {
            answer.to_string()
        })
    }

    fn yes(&mut self, question: &str) -> Result<bool, Failure> {
        let answer = self.ask(&format!("{question} (y/n)"), "n")?;
        Ok(matches!(
            answer.to_lowercase().as_str(),
            "y" | "yes" | "j" | "ja"
        ))
    }
}

/// A TOML basic string.
fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What the answers say.
struct Answers {
    data_dir: String,
    listen: String,
    public_url: String,
    host: String,
    port: u16,
    name: String,
    superuser: String,
    admin_email: String,
}

/// The configuration file the answers make: no password in it — the role
/// passwords are made by `init` and kept in the data directory.
fn configuration(a: &Answers) -> String {
    let mut text = String::from(
        "# Written by `no50kyear setup`. The table of all settings is in\n\
         # deploy/README.md; `no50kyear doctor` prints what is in effect.\n\n[server]\n",
    );
    text.push_str(&format!("data_dir = {}\n", quoted(&a.data_dir)));
    text.push_str(&format!("listen = {}\n", quoted(&a.listen)));
    if !a.public_url.is_empty() {
        text.push_str(&format!("public_url = {}\n", quoted(&a.public_url)));
    }
    text.push_str("\n[database]\n");
    text.push_str(&format!("host = {}\n", quoted(&a.host)));
    text.push_str(&format!("port = {}\n", a.port));
    text.push_str(&format!("name = {}\n", quoted(&a.name)));
    text
}

fn ask_all(asking: &mut Asking) -> Result<Answers, Failure> {
    let d = defaults();
    let data_dir = asking.ask(
        "Data directory (files, backups, role passwords)",
        d.data_dir,
    )?;
    let listen = asking.ask("Address to listen on", "127.0.0.1:8080")?;
    let public_url = asking.ask(
        "Address people use, e.g. https://data.example.org (empty: none yet)",
        "",
    )?;
    let host = asking.ask("PostgreSQL 18 server", "127.0.0.1")?;
    let port = loop {
        let given = asking.ask("Its port", "5432")?;
        match given.parse::<u16>() {
            Ok(port) if port > 0 => break port,
            _ => writeln!(asking.output, "A port is a number from 1 to 65535.").ok(),
        };
    };
    let name = asking.ask(
        "Name of the database (made if it is not there)",
        "no50kyear",
    )?;
    let superuser_default = std::env::var("NO50KYEAR_DB_SUPERUSER")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "postgres".into());
    let superuser = asking.ask(
        "A superuser of that server, for this one run",
        &superuser_default,
    )?;
    let admin_email = loop {
        let given = asking.ask("E-mail address of the first administrator", "")?;
        if given.contains('@') && !given.contains(char::is_whitespace) {
            break given;
        }
        writeln!(asking.output, "That is not an e-mail address.").ok();
    };
    Ok(Answers {
        data_dir,
        listen,
        public_url,
        host,
        port,
        name,
        superuser,
        admin_email,
    })
}

/// The whole of `setup`. `flag` is `--config`: where the file is written.
pub async fn run(flag: Option<&Path>) -> Result<(), Failure> {
    let (config, answers, password) = questions(flag)?;
    install(&config, &answers, password).await
}

/// The questions: where the file goes, the answers, the superuser's password.
fn questions(flag: Option<&Path>) -> Result<(PathBuf, Answers, String), Failure> {
    let mut input = std::io::stdin().lock();
    let mut stdout = std::io::stdout();
    let mut asking = Asking {
        input: &mut input,
        output: &mut stdout,
    };
    writeln!(
        asking.output,
        "No50kyear setup: a few questions, then the database is prepared.\n\
         Enter takes what is in brackets.\n"
    )
    .ok();
    let config = match flag {
        Some(path) => path.to_path_buf(),
        None => PathBuf::from(asking.ask("Configuration file to write", defaults().config)?),
    };
    if config.exists() {
        return Err(Failure(
            EXIT_CONFIG,
            format!(
                "{} is there already: setup writes a new installation only. \
                 Change that file, or run `no50kyear --config {} init`.\n",
                config.display(),
                config.display()
            ),
        ));
    }
    let answers = ask_all(&mut asking)?;
    // The superuser's password: from the environment if it is there (it is
    // then not typed where others can see it), else asked.
    let password = match std::env::var("NO50KYEAR_DB_SUPERUSER_PASSWORD") {
        Ok(password) if !password.is_empty() => password,
        _ => asking.ask(
            &format!(
                "Password of {} (shown as you type; or set NO50KYEAR_DB_SUPERUSER_PASSWORD before)",
                answers.superuser
            ),
            "",
        )?,
    };
    Ok((config, answers, password))
}

/// The file written, `init` run, and on Windows the service if wanted.
async fn install(config: &Path, answers: &Answers, password: String) -> Result<(), Failure> {
    if let Some(dir) = config.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|e| Failure(EXIT_CONFIG, format!("cannot make {}: {e}\n", dir.display())))?;
    }
    std::fs::create_dir_all(&answers.data_dir).map_err(|e| {
        Failure(
            EXIT_CONFIG,
            format!("cannot make the data directory {}: {e}\n", answers.data_dir),
        )
    })?;
    std::fs::write(config, configuration(answers)).map_err(|e| {
        Failure(
            EXIT_CONFIG,
            format!("cannot write {}: {e}\n", config.display()),
        )
    })?;
    println!("wrote {}", config.display());

    // `init` from that file, with the superuser and the first
    // administrator for this run only.
    let (mut loaded, _) =
        settings::load(Some(config)).map_err(|e| Failure(EXIT_CONFIG, format!("{e:#}")))?;
    let admin_password = no50kyear_auth::password::generate();
    if let Some(db) = loaded.database.as_mut() {
        db.superuser = Some((answers.superuser.clone(), Secret::new(password)));
    }
    loaded.instance.first_admin = Some((
        answers.admin_email.clone(),
        Secret::new(admin_password.clone()),
    ));
    // A failed init leaves no file behind, so that setup can run again.
    if let Err(failure) = bootstrap::run(&loaded).await {
        let _ = std::fs::remove_file(config);
        return Err(failure);
    }
    println!(
        "\nThe first administrator is {} with the password\n\n    {admin_password}\n\n\
         It is shown this once: sign in with it and change it.",
        answers.admin_email
    );

    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout();
    let mut asking = Asking {
        input: &mut stdin,
        output: &mut stdout,
    };
    if cfg!(windows) && asking.yes("Install it as a Windows service now?")? {
        #[cfg(windows)]
        {
            let said = crate::winservice::install(config, None).map_err(|e| Failure(1, e))?;
            println!("{said}");
            println!(
                "Let the service write its directory, then start it:\n\
                 \x20   icacls {} /grant \"NT SERVICE\\no50kyear:(OI)(CI)M\"\n\
                 \x20   sc.exe start no50kyear",
                Path::new(&answers.data_dir)
                    .parent()
                    .unwrap_or(Path::new(&answers.data_dir))
                    .display()
            );
        }
        return Ok(());
    }
    println!(
        "\nStart it with `no50kyear --config {} serve`{}.",
        config.display(),
        if cfg!(windows) {
            ", or later as a service with `service install`"
        } else {
            ", or as a service (operator guide, \"Install\")"
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_make_a_configuration_the_loader_reads() {
        let a = Answers {
            data_dir: r#"C:\Data "x""#.into(),
            listen: "0.0.0.0:8080".into(),
            public_url: String::new(),
            host: "db".into(),
            port: 5433,
            name: "no50kyear".into(),
            superuser: "postgres".into(),
            admin_email: "a@example.org".into(),
        };
        let text = configuration(&a);
        assert!(text.contains(r#"data_dir = "C:\\Data \"x\"""#), "{text}");
        assert!(!text.contains("public_url"));
        assert!(text.contains("port = 5433"));
    }

    #[test]
    fn empty_answers_take_the_defaults_and_wrong_ones_are_asked_again() {
        let mut input: &[u8] = b"\n\n\n\nseventy\n5440\n\n\nnot an address\nroot@example.org\n";
        let mut output = Vec::new();
        let mut asking = Asking {
            input: &mut input,
            output: &mut output,
        };
        let Ok(a) = ask_all(&mut asking) else {
            panic!("the questions failed")
        };
        assert_eq!(a.data_dir, defaults().data_dir);
        assert_eq!((a.listen.as_str(), a.port), ("127.0.0.1:8080", 5440));
        assert_eq!(a.admin_email, "root@example.org");
        let said = String::from_utf8(output).unwrap();
        assert!(said.contains("A port is a number"), "{said}");
        assert!(said.contains("That is not an e-mail address."), "{said}");
    }

    #[test]
    fn input_that_ends_before_a_question_without_default_is_an_error() {
        let mut input: &[u8] = b"\n\n\n";
        let mut output = Vec::new();
        let mut asking = Asking {
            input: &mut input,
            output: &mut output,
        };
        let Err(Failure(code, message)) = ask_all(&mut asking) else {
            panic!("the questions went on without input")
        };
        assert_eq!(code, EXIT_CONFIG);
        assert!(message.contains("input ended"), "{message}");
    }
}
