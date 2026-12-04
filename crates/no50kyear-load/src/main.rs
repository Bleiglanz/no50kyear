// SPDX-License-Identifier: MIT OR Apache-2.0

//! The load tests of plan 8.5 (PROGRESS Q158).
//!
//! `seed` builds a database at the target scale against a running server:
//! the structure through the pages, as an administrator would (the sample,
//! installed again and again, a wide table field by field), the rows by SQL
//! as the superuser (there is no faster way to ten million records, and
//! the history of a seed is not wanted). `run` plays people against the
//! server: each logs in and works in the main workspace — the grid, paging,
//! filters, search, sorting, the record form, cell edits, board moves —
//! while each also keeps the stream of live updates open and measures how
//! long an edit takes to reach it. `bulk` measures one import, one export
//! and one batch of PDFs, each a job.
//!
//! It talks to the server like a browser: cookies, the CSRF token of the
//! page, `HX-Request`. Each person comes from an address of their own
//! (`X-Forwarded-For`, the server must trust 127.0.0.1 as a proxy) so the
//! login limit per client does not count them as one.

mod http;
mod report;
mod seed;
mod work;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "no50kyear-load", about = "Load tests of No50kyear (plan 8.5)")]
struct Cli {
    /// The server, e.g. http://127.0.0.1:8090.
    #[arg(long, default_value = "http://127.0.0.1:8090")]
    url: String,
    /// Where `seed` writes and the others read what was made.
    #[arg(long, default_value = "load-state.json")]
    state: String,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Builds the data set (on a fresh database of an initialised instance).
    Seed(seed::Seed),
    /// Plays people against the server and prints the numbers.
    Run(work::Run),
    /// One import, one export and one batch of PDFs, as jobs.
    Bulk(work::Bulk),
    /// Gives the items rules with conditions (read: active ones; edit:
    /// those with a minimum stock), or takes the conditions away again.
    Rule(work::Rule),
    /// Opens the items of every workspace twice: the catalog cold, then warm.
    Tour,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let cli = Cli::parse();
    match cli.command {
        Command::Seed(seed) => seed::run(&cli.url, &cli.state, seed).await,
        Command::Run(run) => work::run(&cli.url, &cli.state, run).await,
        Command::Bulk(bulk) => work::bulk(&cli.url, &cli.state, bulk).await,
        Command::Rule(rule) => work::rule(&cli.url, &cli.state, rule).await,
        Command::Tour => work::tour(&cli.url, &cli.state).await,
    }
}
