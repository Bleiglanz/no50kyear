// SPDX-License-Identifier: MIT OR Apache-2.0

//! The import parser (`no50kyear_records::import::parse`) on any bytes:
//! CSV, JSON or an XLSX workbook, chosen by the first byte as an upload's
//! name would. It must answer or refuse, never panic, and keep its limits.

#![no_main]

use libfuzzer_sys::fuzz_target;
use no50kyear_records::import::{COLUMNS_MAX, ROWS_JOB_MAX, parse};

fuzz_target!(|data: &[u8]| {
    let Some((&pick, bytes)) = data.split_first() else {
        return;
    };
    let name = match pick % 3 {
        0 => "upload.csv",
        1 => "upload.json",
        _ => "upload.xlsx",
    };
    if let Ok(parsed) = parse(bytes, name) {
        assert!(!parsed.header.is_empty() && parsed.header.len() <= COLUMNS_MAX);
        assert!(parsed.rows.len() <= ROWS_JOB_MAX);
        assert!(parsed.rows.iter().all(|row| row.len() == parsed.header.len()));
    }
});
