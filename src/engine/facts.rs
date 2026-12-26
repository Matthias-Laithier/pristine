use std::borrow::Cow;

use crate::checks::composition::architecture_a::extract_singleton_facts_from_parsed;
use crate::checks::composition::architecture_b::{contract_strings, extract_contract_hits, extract_rust_backend};
use crate::checks::core::clones_and_types::{
    extract_python_blocks, extract_rust_blocks, extract_script_blocks, extract_type_facts,
};
use crate::checks::core::placement::cohesion::module::input::{
    extract_cohesion_facts, extract_cohesion_facts_with_script_specs, extract_cohesion_facts_with_tree,
    is_pure_rust_barrel_with_tree,
};
use crate::checks::definitions::Fact;
use crate::checks::rules::dep_15_declared_deps::{extract_rust_dep_facts, has_rust_inline_tests};
use crate::imports::python_statements::{may_have_imports, python_imports_with_tree};
use crate::imports::rust_imports::extract_rust_imports;
use crate::imports::script_imports::specifiers::raw_script_specifiers;
use crate::reports::outcomes::CheckedOutcome;
use crate::syntax::{Language, ParsedFile};

use super::plan::FactNeeds;

#[derive(Clone, Copy)]
struct FactContext<'a> {
    shown_path: &'a str,
    parsed: &'a ParsedFile,
    needs: FactNeeds,
}

type Normalized<'a> = Option<Cow<'a, str>>;

fn normalize_newlines(text: &str) -> Cow<'_, str> {
    let bytes = text.as_bytes();
    let Some(mut cr) = memchr::memchr(b'\r', bytes) else {
        return Cow::Borrowed(text);
    };
    let (mut out, mut pos) = (String::with_capacity(bytes.len()), 0);
    loop {
        out.push_str(&text[pos..cr]);
        out.push('\n');
        pos = cr + 1 + usize::from(bytes.get(cr + 1) == Some(&b'\n'));
        let Some(off) = memchr::memchr(b'\r', &bytes[pos..]) else {
            out.push_str(&text[pos..]);
            return Cow::Owned(out);
        };
        cr = pos + off;
    }
}

fn normalized_text<'a>(ctx: FactContext<'a>) -> Normalized<'a> {
    let need =
        ctx.needs.contains(Fact::Contracts) || (ctx.parsed.language.is_script() && ctx.needs.contains(Fact::Cohesion));
    need.then(|| normalize_newlines(&ctx.parsed.text))
}

fn extract_reused_facts(ctx: FactContext<'_>, checked: &mut CheckedOutcome) {
    if ctx.parsed.is_test {
        return;
    }
    if ctx.needs.contains(Fact::Types) {
        checked.type_records = Some(extract_type_facts(ctx.parsed));
    }
    if ctx.needs.contains(Fact::Singletons) {
        checked.singleton_facts = extract_singleton_facts_from_parsed(ctx.parsed);
    }
}

fn extract_contracts(ctx: FactContext<'_>, normalized: Option<&Cow<'_, str>>, checked: &mut CheckedOutcome) {
    let Some(text) = normalized.filter(|_| ctx.needs.contains(Fact::Contracts)) else {
        return;
    };
    let is_borrowed_rust = ctx.parsed.language == Language::Rust && matches!(text, Cow::Borrowed(_));
    let hits = if is_borrowed_rust {
        contract_strings::extract_rust_contract_hits_with_tree(ctx.shown_path, text.as_ref(), &ctx.parsed.tree)
    } else {
        extract_contract_hits(ctx.shown_path, text.as_ref())
    };
    checked.contract_hits = Some(hits);
}

fn extract_python_blocks_into(ctx: FactContext<'_>, checked: &mut CheckedOutcome) {
    if ctx.parsed.is_test || !ctx.parsed.text.contains("def ") {
        return;
    }
    let (clones, structural) = (ctx.needs.contains(Fact::Clones), ctx.needs.contains(Fact::Structural));
    if clones || structural {
        (checked.py_blocks, checked.structural_blocks) = extract_python_blocks(ctx.parsed, clones, structural);
    }
}

fn extract_python(ctx: FactContext<'_>, normalized: Normalized<'_>, checked: &mut CheckedOutcome) {
    if ctx.needs.contains(Fact::Imports) && may_have_imports(&ctx.parsed.text) {
        checked.py_imports = python_imports_with_tree(&ctx.parsed.text, &ctx.parsed.tree)
            .into_iter()
            .map(|item| (item.line, item.level, item.module, item.names))
            .collect();
    }
    extract_python_blocks_into(ctx, checked);
    if !ctx.parsed.is_test && ctx.needs.contains(Fact::Cohesion) {
        checked.cohesion_facts = extract_cohesion_facts_with_tree(ctx.shown_path, &ctx.parsed.text, &ctx.parsed.tree);
    }
    extract_contracts(ctx, normalized.as_ref(), checked);
}

fn extract_script_blocks_into(ctx: FactContext<'_>, normalized: Option<&Cow<'_, str>>, checked: &mut CheckedOutcome) {
    if ctx.parsed.is_test {
        return;
    }
    let (clones, structural) = (ctx.needs.contains(Fact::Clones), ctx.needs.contains(Fact::Structural));
    if clones || structural {
        (checked.clone_blocks, checked.structural_blocks) = extract_script_blocks(ctx.parsed, clones, structural);
    }
    if let Some(text) = normalized.filter(|_| ctx.needs.contains(Fact::Cohesion)) {
        checked.cohesion_facts = if matches!(text, Cow::Borrowed(_)) {
            extract_cohesion_facts_with_script_specs(ctx.shown_path, text.as_ref(), &checked.script_specs)
        } else {
            extract_cohesion_facts(ctx.shown_path, text.as_ref())
        };
    }
}

fn extract_script(ctx: FactContext<'_>, normalized: Normalized<'_>, checked: &mut CheckedOutcome) {
    if ctx.needs.contains(Fact::Imports) || (ctx.needs.contains(Fact::Cohesion) && !ctx.parsed.is_test) {
        checked.script_specs = raw_script_specifiers(&ctx.parsed.text);
    }
    extract_script_blocks_into(ctx, normalized.as_ref(), checked);
    extract_contracts(ctx, normalized.as_ref(), checked);
}

fn extract_rust_blocks_into(ctx: FactContext<'_>, checked: &mut CheckedOutcome) {
    let (clones, structural) = (ctx.needs.contains(Fact::Clones), ctx.needs.contains(Fact::Structural));
    if ctx.parsed.is_test || (!clones && !structural) {
        return;
    }
    let (clones, structural) = extract_rust_blocks(ctx.parsed, clones, structural);
    checked.clone_blocks = clones
        .into_iter()
        .map(|(name, line, digest)| (line, format!("{digest}\u{1f}{name}")))
        .collect();
    let fmt = |(name, line, struct_h, exact_h, _)| (line, format!("{struct_h}\u{1f}{exact_h}\u{1f}{name}\u{1f}"));
    checked.structural_blocks = structural.into_iter().map(fmt).collect();
}

fn extract_rust(ctx: FactContext<'_>, normalized: Normalized<'_>, checked: &mut CheckedOutcome) {
    if ctx.needs.contains(Fact::Imports) {
        checked.rust_imports = extract_rust_imports(&ctx.parsed.text, &ctx.parsed.tree);
        checked.rust_inline_tests = Some(has_rust_inline_tests(&ctx.parsed.text));
        checked.rust_dep_facts = Some(extract_rust_dep_facts(ctx.parsed, &checked.rust_imports));
    }
    if ctx.needs.contains(Fact::RustBackend) {
        checked.rust_backend = Some(extract_rust_backend(ctx.parsed));
    }
    extract_rust_blocks_into(ctx, checked);
    if ctx.needs.contains(Fact::Cohesion) {
        if !ctx.parsed.is_test {
            checked.cohesion_facts =
                extract_cohesion_facts_with_tree(ctx.shown_path, &ctx.parsed.text, &ctx.parsed.tree);
        }
        let has_clusters = checked.cohesion_facts.as_ref().is_some_and(|(c, _)| !c.is_empty());
        checked.rust_pure_barrel =
            Some(!has_clusters && is_pure_rust_barrel_with_tree(&ctx.parsed.text, &ctx.parsed.tree));
    }
    extract_contracts(ctx, normalized.as_ref(), checked);
}

pub(super) fn extract_facts(shown_path: &str, parsed: &ParsedFile, needs: FactNeeds, checked: &mut CheckedOutcome) {
    let ctx = FactContext {
        shown_path,
        parsed,
        needs,
    };
    extract_reused_facts(ctx, checked);
    let normalized = normalized_text(ctx);
    match parsed.language {
        Language::Python => extract_python(ctx, normalized, checked),
        Language::TypeScript | Language::Tsx | Language::JavaScript => extract_script(ctx, normalized, checked),
        Language::Rust => extract_rust(ctx, normalized, checked),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_and_rust_cohesion_preserve_crlf_offsets_with_tree() {
        let needs = FactNeeds::from_facts(&[Fact::Cohesion, Fact::Contracts], false);
        let py = "def a1():\r\n    return 1\r\ndef a2():\r\n    return a1()\r\ndef b1():\r\n    return 2\r\ndef b2():\r\n    return b1()\r\n";
        let rs = "pub fn a1() -> i32 { 1 }\r\npub fn a2() -> i32 { a1() }\r\npub fn b1() -> i32 { 2 }\r\npub fn b2() -> i32 { b1() }\r\n";
        for (path, lang, src) in [
            ("src/mixed.py", Language::Python, py),
            ("src/mixed.rs", Language::Rust, rs),
        ] {
            let parsed = ParsedFile::parse(path.into(), lang, src.into(), false).expect("parse");
            let mut out = CheckedOutcome::new(Vec::new());
            extract_facts(path, &parsed, needs, &mut out);
            assert_eq!(out.cohesion_facts, Some(("a1,a2|b1,b2".into(), String::new())));
        }
    }
}
