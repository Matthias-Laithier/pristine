use memchr::memmem;

use super::clauses::{SpecifierMatch, match_export, match_import, match_require, match_url};
use super::lex::{skip_backtick, skip_block_comment, skip_line_comment, skip_quoted};

pub const TEMPLATE_INTERPOLATION: &str = "${";
pub const MAX_NAMED_IMPORT_LINES: usize = 20;

const TAG_NONE: u8 = 0;
const TAG_SQUOTE: u8 = 1;
const TAG_DQUOTE: u8 = 2;
const TAG_BQUOTE: u8 = 3;
const TAG_SLASH: u8 = 4;
const TAG_IMPORT: u8 = 5;
const TAG_EXPORT: u8 = 6;
const TAG_REQUIRE: u8 = 7;
const TAG_NEW: u8 = 8;

const INTERESTING_IMPORT_ONLY: [u8; 256] = {
    let mut table = [TAG_NONE; 256];
    table[b'\'' as usize] = TAG_SQUOTE;
    table[b'"' as usize] = TAG_DQUOTE;
    table[b'`' as usize] = TAG_BQUOTE;
    table[b'/' as usize] = TAG_SLASH;
    table[b'i' as usize] = TAG_IMPORT;
    table
};

const INTERESTING_IMPORT_EXPORT: [u8; 256] = {
    let mut table = INTERESTING_IMPORT_ONLY;
    table[b'e' as usize] = TAG_EXPORT;
    table
};

const INTERESTING_FULL: [u8; 256] = {
    let mut table = INTERESTING_IMPORT_EXPORT;
    table[b'r' as usize] = TAG_REQUIRE;
    table[b'n' as usize] = TAG_NEW;
    table
};

pub(super) struct ScanPlan {
    pub(super) limit: usize,
    pub(super) has_import: bool,
    pub(super) has_require: bool,
    pub(super) has_export: bool,
    pub(super) has_url: bool,
}

#[derive(Default)]
struct TriviaWatermarks {
    squote_fail_until: usize,
    dquote_fail_until: usize,
    btick_eof_failed: bool,
    block_comment_eof_failed: bool,
}

impl TriviaWatermarks {
    #[inline]
    fn skip_quote(&mut self, bytes: &[u8], pos: usize, quote: u8) -> usize {
        let watermark = if quote == b'\'' {
            &mut self.squote_fail_until
        } else {
            &mut self.dquote_fail_until
        };
        if pos < *watermark {
            return pos + 1;
        }
        match skip_quoted(bytes, pos, quote) {
            Ok(end) => end,
            Err(stop) => {
                *watermark = stop;
                pos + 1
            }
        }
    }

    #[inline]
    fn skip_btick(&mut self, bytes: &[u8], pos: usize) -> usize {
        if self.btick_eof_failed {
            return pos + 1;
        }
        match skip_backtick(bytes, pos) {
            Some(end) => end,
            None => {
                self.btick_eof_failed = true;
                pos + 1
            }
        }
    }

    #[inline]
    fn skip_slash(&mut self, bytes: &[u8], pos: usize) -> usize {
        match bytes.get(pos + 1).copied() {
            Some(b'/') => skip_line_comment(bytes, pos),
            Some(b'*') if self.block_comment_eof_failed => pos + 1,
            Some(b'*') => match skip_block_comment(bytes, pos) {
                Some(end) => end,
                None => {
                    self.block_comment_eof_failed = true;
                    pos + 1
                }
            },
            _ => pos + 1,
        }
    }

    #[inline]
    fn skip(&mut self, bytes: &[u8], pos: usize, tag: u8) -> usize {
        match tag {
            TAG_SQUOTE => self.skip_quote(bytes, pos, b'\''),
            TAG_DQUOTE => self.skip_quote(bytes, pos, b'"'),
            TAG_BQUOTE => self.skip_btick(bytes, pos),
            TAG_SLASH => self.skip_slash(bytes, pos),
            _ => pos + 1,
        }
    }
}

fn last_export(bytes: &[u8]) -> Option<usize> {
    memmem::rfind(bytes, b"from")
        .filter(|&from| from > 0)
        .and_then(|from| memmem::rfind(&bytes[..from], b"export"))
}

pub(super) fn build_scan_plan(text: &str) -> Option<ScanPlan> {
    let bytes = text.as_bytes();
    let last_import = memmem::rfind(bytes, b"import");
    let last_require = memmem::rfind(bytes, b"require");
    let last_export = last_export(bytes);
    let limit = [last_import, last_require, last_export].into_iter().flatten().max()?;
    let has_url = last_import.is_some_and(|idx| {
        let search_end = (idx + b"import.meta.url".len()).min(bytes.len());
        memmem::find(&bytes[..search_end], b"import.meta.url").is_some()
    });
    Some(ScanPlan {
        limit,
        has_import: last_import.is_some(),
        has_require: last_require.is_some(),
        has_export: last_export.is_some(),
        has_url,
    })
}

fn dispatch_table(plan: &ScanPlan) -> &'static [u8; 256] {
    if plan.has_require || plan.has_url {
        &INTERESTING_FULL
    } else if plan.has_export {
        &INTERESTING_IMPORT_EXPORT
    } else {
        &INTERESTING_IMPORT_ONLY
    }
}

#[inline]
fn try_keyword<'a>(text: &'a str, pos: usize, tag: u8, plan: &ScanPlan) -> Option<SpecifierMatch<'a>> {
    match tag {
        TAG_IMPORT if plan.has_import => match_import(text, pos),
        TAG_EXPORT if plan.has_export => match_export(text, pos),
        TAG_REQUIRE if plan.has_require => match_require(text, pos),
        TAG_NEW if plan.has_url => match_url(text, pos),
        _ => None,
    }
}

pub(super) fn scan_matches<'a>(text: &'a str, plan: &ScanPlan, mut on_match: impl FnMut(SpecifierMatch<'a>)) {
    let bytes = text.as_bytes();
    let table = dispatch_table(plan);
    let mut watermarks = TriviaWatermarks::default();
    let mut pos = 0usize;
    while pos <= plan.limit {
        let tag = table[bytes[pos] as usize];
        if tag == TAG_NONE {
            pos += 1;
            continue;
        }
        if tag <= TAG_SLASH {
            pos = watermarks.skip(bytes, pos, tag);
            continue;
        }
        let Some(found) = try_keyword(text, pos, tag, plan) else {
            pos += 1;
            continue;
        };
        pos = found.end;
        on_match(found);
    }
}
