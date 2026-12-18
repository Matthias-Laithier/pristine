use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use crate::checks::registry::file_checks_for;
use crate::files::classification::{BINARY_SNIFF_BYTES, is_generated, is_minified, skip_reason};
use crate::files::path_roles::is_test_path;
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::syntax::{Language, ParsedFile};

use super::facts::extract_facts;
use super::plan::{FactNeeds, is_selected};

type Inspection = (Outcome, Option<[u8; 32]>);

fn read_head_stack(path: &Path, buf: &mut [u8; BINARY_SNIFF_BYTES]) -> std::io::Result<usize> {
    let mut file = File::open(path)?;
    file.read(buf)
}

fn head_outcome(path: &Path, head: &[u8]) -> Inspection {
    let outcome = match skip_reason(path, head) {
        Some(reason) => Outcome::Skipped(reason.to_string()),
        None => Outcome::Unsupported("no grammar for this file type".to_string()),
    };
    (outcome, Some(blake3::hash(head).into()))
}

fn inspect_head(path: &Path) -> Inspection {
    let mut head = [0u8; BINARY_SNIFF_BYTES];
    match read_head_stack(path, &mut head) {
        Ok(count) => head_outcome(path, &head[..count]),
        Err(err) => (Outcome::Unchecked(format!("could not read the file: {err}")), None),
    }
}

fn read_content(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|err| format!("could not read the file: {err}"))
}

fn decode_content(content: Vec<u8>) -> String {
    match String::from_utf8(content) {
        Ok(text) => text,
        Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
    }
}

fn parse_source(shown_path: &str, language: Language, text: String) -> Result<ParsedFile, String> {
    let is_test = is_test_path(Path::new(shown_path));
    let parsed = ParsedFile::parse(shown_path.to_string(), language, text, is_test)?;
    if parsed.root().has_error() {
        return Err(format!(
            "could not parse as {}: the parser recovered from a syntax error",
            language.as_str()
        ));
    }
    Ok(parsed)
}

fn checked_file(parsed: &ParsedFile, only: &[String]) -> CheckedOutcome {
    let findings = file_checks_for(parsed.language)
        .iter()
        .filter(|check| is_selected(check.check_id, only))
        .flat_map(|check| (check.run)(parsed))
        .collect();
    CheckedOutcome::new(findings)
}

fn finish_inspection(
    shown_path: &str,
    parsed: ParsedFile,
    digest: [u8; 32],
    only: &[String],
    needs: FactNeeds,
) -> Inspection {
    let mut checked = checked_file(&parsed, only);
    extract_facts(shown_path, &parsed, needs, &mut checked);
    (Outcome::checked(checked), Some(digest))
}

pub(super) fn inspect_file_impl(shown_path: &str, only: &[String], needs: FactNeeds) -> Inspection {
    let path = Path::new(shown_path);
    let language = Language::from_path(path);
    if language.is_none() || skip_reason(path, b"").is_some() {
        return inspect_head(path);
    }
    let Some(language) = language else {
        return (Outcome::Unsupported("no grammar for this file type".to_string()), None);
    };
    let content = match read_content(path) {
        Ok(content) => content,
        Err(error) => return (Outcome::Unchecked(error), None),
    };
    let digest = blake3::hash(&content).into();
    if let Some(reason) = skip_reason(path, &content) {
        return (Outcome::Skipped(reason.to_string()), Some(digest));
    }
    let text = decode_content(content);
    if is_generated(&text) || is_minified(path, &text) {
        return (Outcome::Skipped("generated file".to_string()), Some(digest));
    }
    let parsed = match parse_source(shown_path, language, text) {
        Ok(parsed) => parsed,
        Err(error) => return (Outcome::Unchecked(error), None),
    };
    finish_inspection(shown_path, parsed, digest, only, needs)
}

pub fn inspect_file(shown_path: &str) -> Outcome {
    inspect_file_impl(shown_path, &[], FactNeeds::all()).0
}
