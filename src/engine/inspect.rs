use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use crate::files::classification::{
    BINARY_SNIFF_BYTES, SKIP_BINARY_FILE, TEXT_ONLY_BINARY_SIGNATURES, is_generated, is_minified, skip_reason,
};
use crate::files::path_roles::is_test_path;
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::syntax::{Language, ParsedFile};

use super::facts::extract_facts;
use super::plan::{FactNeeds, FilePlan};

type Inspection = (Outcome, Option<[u8; 32]>);

fn read_head_stack(path: &Path, buf: &mut [u8; BINARY_SNIFF_BYTES]) -> std::io::Result<usize> {
    let mut file = File::open(path)?;
    file.read(buf)
}

fn is_binary_head(content: &[u8]) -> bool {
    let head = &content[..content.len().min(BINARY_SNIFF_BYTES)];
    memchr::memchr(0, head).is_some()
        || TEXT_ONLY_BINARY_SIGNATURES
            .iter()
            .any(|signature| content.starts_with(signature))
}

fn head_outcome(head: &[u8], known_reason: Option<&'static str>) -> Inspection {
    let outcome = if is_binary_head(head) {
        Outcome::Skipped(SKIP_BINARY_FILE.to_string())
    } else {
        match known_reason {
            Some(reason) => Outcome::Skipped(reason.to_string()),
            None => Outcome::Unsupported("no grammar for this file type".to_string()),
        }
    };
    (outcome, Some(blake3::hash(head).into()))
}

fn read_error_reason(err: &io::Error) -> String {
    if err.kind() == io::ErrorKind::PermissionDenied {
        return "could not read the file: Permission denied".to_string();
    }
    let message = err.to_string();
    let reason = message
        .rsplit_once(" (os error ")
        .filter(|(_, tail)| tail.ends_with(')'))
        .map_or(message.as_str(), |(head, _)| head);
    format!("could not read the file: {reason}")
}

fn inspect_head(path: &Path, known_reason: Option<&'static str>) -> Inspection {
    let mut head = [0u8; BINARY_SNIFF_BYTES];
    match read_head_stack(path, &mut head) {
        Ok(count) => head_outcome(&head[..count], known_reason),
        Err(err) => (Outcome::Unchecked(read_error_reason(&err)), None),
    }
}

fn read_content(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|err| read_error_reason(&err))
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

fn checked_file(parsed: &ParsedFile, plan: &mut FilePlan) -> CheckedOutcome {
    let language_plan = plan.plan(parsed.language);
    let mut visitor_findings = Vec::new();
    language_plan.visitors.run(parsed, &mut visitor_findings);
    let mut findings: Vec<_> = language_plan
        .direct
        .iter()
        .flat_map(|check| (check.run)(parsed))
        .collect();
    findings.extend(visitor_findings);
    CheckedOutcome::new(findings)
}

fn finish_inspection(
    shown_path: &str,
    parsed: ParsedFile,
    digest: [u8; 32],
    plan: &mut FilePlan,
    needs: FactNeeds,
) -> Inspection {
    let mut checked = checked_file(&parsed, plan);
    extract_facts(shown_path, &parsed, needs, &mut checked);
    (Outcome::checked(checked), Some(digest))
}

pub(super) fn inspect_file_impl(shown_path: &str, plan: &mut FilePlan, needs: FactNeeds) -> Inspection {
    let path = Path::new(shown_path);
    let language = Language::from_path(path);
    if let Some(reason) = skip_reason(path, b"") {
        return inspect_head(path, Some(reason));
    }
    let Some(language) = language else {
        return inspect_head(path, None);
    };
    let content = match read_content(path) {
        Ok(content) => content,
        Err(error) => return (Outcome::Unchecked(error), None),
    };
    let digest = blake3::hash(&content).into();
    if is_binary_head(&content) {
        return (Outcome::Skipped(SKIP_BINARY_FILE.to_string()), Some(digest));
    }
    let text = decode_content(content);
    if is_generated(&text) || is_minified(path, &text) {
        return (Outcome::Skipped("generated file".to_string()), Some(digest));
    }
    let parsed = match parse_source(shown_path, language, text) {
        Ok(parsed) => parsed,
        Err(error) => return (Outcome::Unchecked(error), None),
    };
    finish_inspection(shown_path, parsed, digest, plan, needs)
}

pub fn inspect_file(shown_path: &str) -> Outcome {
    inspect_file_impl(shown_path, &mut FilePlan::default(), FactNeeds::all()).0
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::read_error_reason;

    #[test]
    fn permission_denied_error_matches_python_suffix() {
        let synthetic = io::Error::new(io::ErrorKind::PermissionDenied, "denied");
        assert_eq!(
            read_error_reason(&synthetic),
            "could not read the file: Permission denied"
        );
        let with_os_suffix = io::Error::other("No such file or directory (os error 2)");
        assert_eq!(
            read_error_reason(&with_os_suffix),
            "could not read the file: No such file or directory"
        );
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_files_report_python_permission_denied_reason() {
        use std::fs::{self, File};
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use super::inspect_file;
        use crate::reports::outcomes::Outcome;

        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("pristine-inspect-perm-{}-{id}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let locked_py = dir.join("locked.py");
        let locked_unknown = dir.join("locked.unknownlang");
        fs::write(&locked_py, "value = 1\n").unwrap();
        fs::write(&locked_unknown, "raw\n").unwrap();
        fs::set_permissions(&locked_py, fs::Permissions::from_mode(0o000)).unwrap();
        fs::set_permissions(&locked_unknown, fs::Permissions::from_mode(0o000)).unwrap();

        let unreadable = File::open(&locked_py).is_err();
        let py_outcome = inspect_file(locked_py.to_str().unwrap());
        let unknown_outcome = inspect_file(locked_unknown.to_str().unwrap());

        fs::set_permissions(&locked_py, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(&locked_unknown, fs::Permissions::from_mode(0o644)).unwrap();
        let _ = fs::remove_dir_all(&dir);

        if unreadable {
            let expected = Outcome::Unchecked("could not read the file: Permission denied".into());
            assert_eq!(py_outcome, expected);
            assert_eq!(unknown_outcome, expected);
        }
    }
}
