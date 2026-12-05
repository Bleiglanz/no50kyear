// SPDX-License-Identifier: MIT OR Apache-2.0

//! Finds and reads the configuration file and the environment; the rules are
//! in `no50kyear_core::config`.

use anyhow::{Result, anyhow};
use no50kyear_core::config::{self, Config, Source};
use std::path::{Path, PathBuf};

const DEFAULT_FILE: &str = "/etc/no50kyear/no50kyear.toml";

/// The environment of the process, plus what No50kyear adds to it itself: the
/// files of generated role passwords.
#[derive(Default)]
struct Process {
    added: std::collections::HashMap<String, String>,
}

impl Source for Process {
    fn var(&self, name: &str) -> Option<String> {
        self.added
            .get(name)
            .cloned()
            .or_else(|| std::env::var(name).ok())
    }
    fn read_file(&self, path: &str) -> Result<String, String> {
        std::fs::read_to_string(path).map_err(|e| e.to_string())
    }
}

/// Returns the configuration and a few words on where it came from.
///
/// A file named with `--config` or `NO50KYEAR_CONFIG` must exist. The default
/// path is optional: without it, the environment alone configures No50kyear.
pub fn load(flag: Option<&Path>) -> Result<(Config, String)> {
    let named: Option<PathBuf> = flag.map(Path::to_path_buf).or_else(|| {
        std::env::var_os("NO50KYEAR_CONFIG")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    });
    let (text, origin) = match named {
        Some(path) => {
            let text = std::fs::read_to_string(&path).map_err(|e| {
                anyhow!(
                    "cannot read the configuration file {}: {e}\n",
                    path.display()
                )
            })?;
            (Some(text), format!("{} and environment", path.display()))
        }
        None => match std::fs::read_to_string(DEFAULT_FILE) {
            Ok(text) => (Some(text), format!("{DEFAULT_FILE} and environment")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (None, "environment only, no file".to_string())
            }
            Err(e) => {
                return Err(anyhow!(
                    "cannot read the configuration file {DEFAULT_FILE}: {e}\n"
                ));
            }
        },
    };
    let mut process = Process::default();
    if let Some((data_dir, roles, make)) =
        config::role_passwords_to_generate(text.as_deref(), &process)
    {
        for role in roles {
            if make {
                let path = generated_password(&data_dir, role)?;
                process.added.insert(format!("{role}_FILE"), path);
            } else if let Some(path) = made_earlier(&data_dir, role) {
                // `init` made it with the superuser; later runs need none.
                process.added.insert(format!("{role}_FILE"), path);
            }
        }
    }
    let config = config::load(text.as_deref(), &process).map_err(|e| anyhow!("{e}"))?;
    Ok((config, origin))
}

/// Where the generated password of a role is kept: `db-<role>.password` in
/// the data directory. `role` is the environment name of the password.
fn password_file(data_dir: &str, role: &str) -> std::path::PathBuf {
    let name = role
        .trim_start_matches("NO50KYEAR_DB_")
        .trim_end_matches("_PASSWORD")
        .to_ascii_lowercase();
    Path::new(data_dir).join(format!("db-{name}.password"))
}

/// The file of a role's password if an earlier run made it.
fn made_earlier(data_dir: &str, role: &str) -> Option<String> {
    let path = password_file(data_dir, role);
    path.is_file().then(|| path.display().to_string())
}

/// The file with the generated password of a role, made on first use (ADR 5
/// §2, Q46). `role` is the environment name of the password. Readable by the
/// owner of the file only; never printed.
fn generated_password(data_dir: &str, role: &str) -> Result<String> {
    use std::io::Write;
    let dir = Path::new(data_dir);
    let path = password_file(data_dir, role);
    let shown = path.display().to_string();
    std::fs::create_dir_all(dir)
        .map_err(|e| anyhow!("cannot create the data directory {data_dir}: {e}\n"))?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(&path) {
        Ok(mut file) => {
            file.write_all(no50kyear_auth::token::new_token().as_bytes())
                .map_err(|e| anyhow!("cannot write {shown}: {e}\n"))?;
            Ok(shown)
        }
        // Made by an earlier start, or by a process that started at the same moment.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(shown),
        Err(e) => Err(anyhow!("cannot create {shown}: {e}\n")),
    }
}
