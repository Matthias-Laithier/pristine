use crate::checks::boundaries::execution_a::common::Bindings;
use crate::clients::literals::string_content;
use crate::clients::script_imports::{binding_targets, import_bindings, is_type_only_import};
use crate::syntax::ParsedFile;

pub const SYNC_FS_METHODS: &[&str] = &[
    "readFileSync",
    "writeFileSync",
    "appendFileSync",
    "readdirSync",
    "statSync",
    "lstatSync",
    "accessSync",
    "existsSync",
    "unlinkSync",
    "mkdirSync",
    "rmSync",
    "renameSync",
    "copyFileSync",
    "openSync",
    "closeSync",
    "readSync",
    "writeSync",
    "realpathSync",
    "readlinkSync",
    "fsyncSync",
];
const SYNC_CHILD_PROCESS_METHODS: &[&str] = &["execSync", "spawnSync", "execFileSync"];
const SYNC_CRYPTO_METHODS: &[&str] = &["pbkdf2Sync", "scryptSync"];
const SYNC_ZLIB_METHODS: &[&str] = &["gzipSync", "gunzipSync", "deflateSync", "inflateSync"];

pub fn sync_methods(module: &str) -> Option<&'static [&'static str]> {
    match module {
        "fs" | "node:fs" => Some(SYNC_FS_METHODS),
        "child_process" | "node:child_process" => Some(SYNC_CHILD_PROCESS_METHODS),
        "crypto" | "node:crypto" => Some(SYNC_CRYPTO_METHODS),
        "zlib" | "node:zlib" => Some(SYNC_ZLIB_METHODS),
        _ => None,
    }
}

fn apply_targets(bindings: &mut Bindings, targets: Vec<(String, String)>, sync: bool, overridden: bool) {
    if sync {
        bindings.extend(targets);
    } else if overridden {
        for (name, _) in targets {
            bindings.remove(&name);
        }
    }
}

pub(super) fn script_sync_bindings(parsed: &ParsedFile) -> Bindings {
    let mut bindings = Bindings::default();
    for statement in parsed.nodes_of(&["import_statement"]) {
        if is_type_only_import(statement) {
            continue;
        }
        let Some(source) = string_content(parsed, statement.child_by_field_name("source")) else {
            continue;
        };
        let sync = sync_methods(source.split('/').next().unwrap_or("")).is_some();
        let overridden = !sync && bindings.keys().any(|name| parsed.node_text(statement).contains(name));
        for binding in import_bindings(statement) {
            let targets = binding_targets(parsed, binding, &source, true);
            apply_targets(&mut bindings, targets, sync, overridden);
        }
    }
    bindings
}
