mod eagerness;
mod matching;
mod patterns;
mod scan;

use patterns::CHECK_ID;

use crate::checks::definitions::{CheckLanguages, FileCheck};

pub use scan::check_import_time_work;

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Import-Time External Work",
    summary: "Known env, file, network, process, signal, dotenv, asyncio primitive, and output work in eager module expressions. Python eager class expressions and JS/TS static fields, blocks and computed names are included. Main guards, tests and recognized entrypoints are exempt.",
    languages: CheckLanguages::All,
    run: check_import_time_work,
};
