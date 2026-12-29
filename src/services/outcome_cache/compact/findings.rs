use serde::{Deserialize, Serialize};

use crate::reports::findings::{Finding, FindingKind, Severity};

use super::strings::{StringArena, StringInterner};

const VERIFICATION_FLAG: u8 = 2;

#[derive(Serialize, Deserialize)]
pub(super) struct CompactFinding {
    line: u32,
    check_id: u16,
    flags: u8,
    message: u32,
    path: Option<u32>,
}

pub(super) fn compact_finding(finding: &Finding, path: &str, strings: &mut StringInterner) -> Option<CompactFinding> {
    let check_id = u16::try_from(strings.intern(&finding.check_id)).ok()?;
    let divergent = (finding.path != path).then(|| strings.intern(&finding.path));
    Some(CompactFinding {
        line: u32::try_from(finding.line).unwrap_or(u32::MAX),
        check_id,
        flags: pack(finding.kind),
        message: strings.intern(&finding.message),
        path: divergent,
    })
}

#[inline]
pub(super) fn expand_finding(finding: CompactFinding, path: &str, strings: &StringArena) -> Option<Finding> {
    let kind = unpack(finding.flags);
    let path = match finding.path {
        Some(position) => strings.value(position)?.to_string(),
        None => path.to_string(),
    };
    Some(Finding {
        path,
        line: finding.line as usize,
        check_id: strings.value(u32::from(finding.check_id))?.to_string(),
        severity: Severity::Error,
        message: strings.value(finding.message)?.to_string(),
        kind,
    })
}

fn pack(kind: FindingKind) -> u8 {
    u8::from(kind == FindingKind::Verification) * VERIFICATION_FLAG
}

#[inline]
fn unpack(flags: u8) -> FindingKind {
    if flags & VERIFICATION_FLAG == 0 {
        FindingKind::Code
    } else {
        FindingKind::Verification
    }
}
