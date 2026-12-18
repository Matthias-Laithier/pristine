use std::borrow::Cow;

use crate::checks::composition::architecture_a::extract_singleton_facts_from_parsed;
use crate::checks::composition::architecture_b::extract_contract_hits;
use crate::checks::core::clones_and_types::{
    extract_python_clone_blocks_with_tree, extract_python_structural_blocks, extract_rust_clone_blocks,
    extract_rust_structural_blocks, extract_script_clone_blocks, extract_script_structural_blocks, extract_type_facts,
};
use crate::checks::core::placement::{
    extract_cohesion_facts, extract_cohesion_facts_with_script_specs, extract_cohesion_facts_with_tree,
};
use crate::imports::python_statements::{may_have_imports, python_imports_with_tree};
use crate::imports::rust_imports::extract_rust_imports;
use crate::imports::script_imports::specifiers::raw_script_specifiers;
use crate::reports::outcomes::{CheckedOutcome, CohesionFacts, ScriptSpecifierRecord};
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
    if text.contains('\r') {
        Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(text)
    }
}

fn normalized_text<'a>(ctx: FactContext<'a>) -> Normalized<'a> {
    if ctx.needs.cohesion || ctx.needs.contracts {
        Some(normalize_newlines(&ctx.parsed.text))
    } else {
        None
    }
}

fn extract_reused_facts(ctx: FactContext<'_>, checked: &mut CheckedOutcome) {
    if ctx.parsed.is_test {
        return;
    }
    if ctx.needs.types {
        checked.type_records = Some(extract_type_facts(ctx.parsed));
    }
    if ctx.needs.singletons {
        checked.singleton_facts = extract_singleton_facts_from_parsed(ctx.parsed);
    }
}

fn extract_contracts(ctx: FactContext<'_>, normalized: Option<&Cow<'_, str>>, checked: &mut CheckedOutcome) {
    if !ctx.needs.contracts {
        return;
    }
    let Some(text) = normalized else {
        return;
    };
    checked.contract_hits = Some(extract_contract_hits(ctx.shown_path, text.as_ref()));
}

fn extract_python_blocks(ctx: FactContext<'_>, checked: &mut CheckedOutcome) {
    if ctx.parsed.is_test || !ctx.parsed.text.contains("def ") {
        return;
    }
    if ctx.needs.clones {
        checked.py_blocks = extract_python_clone_blocks_with_tree(ctx.parsed);
    }
    if ctx.needs.structural {
        checked.structural_blocks = extract_python_structural_blocks(ctx.parsed);
    }
}

fn extract_python(ctx: FactContext<'_>, normalized: Normalized<'_>, checked: &mut CheckedOutcome) {
    if ctx.needs.imports && may_have_imports(&ctx.parsed.text) {
        checked.py_imports = python_imports_with_tree(&ctx.parsed.text, &ctx.parsed.tree)
            .into_iter()
            .map(|item| (item.line, item.level, item.module, item.names))
            .collect();
    }
    extract_python_blocks(ctx, checked);
    if !ctx.parsed.is_test
        && ctx.needs.cohesion
        && let Some(text) = normalized.as_ref()
    {
        checked.cohesion_facts = extract_cohesion_facts_with_tree(ctx.shown_path, text.as_ref(), &ctx.parsed.tree);
    }
    extract_contracts(ctx, normalized.as_ref(), checked);
}

fn script_cohesion(ctx: FactContext<'_>, text: &str, specs: Option<&[ScriptSpecifierRecord]>) -> Option<CohesionFacts> {
    match specs {
        Some(specs) => extract_cohesion_facts_with_script_specs(ctx.shown_path, text, specs),
        None => extract_cohesion_facts(ctx.shown_path, text),
    }
}

fn extract_script_blocks(ctx: FactContext<'_>, normalized: Option<&Cow<'_, str>>, checked: &mut CheckedOutcome) {
    if ctx.parsed.is_test {
        return;
    }
    if ctx.needs.clones {
        checked.clone_blocks = extract_script_clone_blocks(ctx.parsed);
    }
    if ctx.needs.structural {
        checked.structural_blocks = extract_script_structural_blocks(ctx.parsed);
    }
    if ctx.needs.cohesion
        && let Some(text) = normalized
    {
        let specs = match text {
            Cow::Borrowed(_) => Some(checked.script_specs.as_slice()),
            Cow::Owned(_) => None,
        };
        let cohesion = script_cohesion(ctx, text.as_ref(), specs);
        checked.cohesion_facts = cohesion;
    }
}

fn extract_script(ctx: FactContext<'_>, normalized: Normalized<'_>, checked: &mut CheckedOutcome) {
    if ctx.needs.imports || (ctx.needs.cohesion && !ctx.parsed.is_test) {
        checked.script_specs = raw_script_specifiers(&ctx.parsed.text);
    }
    extract_script_blocks(ctx, normalized.as_ref(), checked);
    extract_contracts(ctx, normalized.as_ref(), checked);
}

fn extract_rust_blocks(ctx: FactContext<'_>, checked: &mut CheckedOutcome) {
    if ctx.parsed.is_test {
        return;
    }
    if ctx.needs.clones {
        checked.clone_blocks = extract_rust_clone_blocks(ctx.parsed)
            .into_iter()
            .map(|(name, line, digest)| (line, format!("{digest}\u{1f}{name}")))
            .collect();
    }
    if ctx.needs.structural {
        checked.structural_blocks = extract_rust_structural_blocks(ctx.parsed)
            .into_iter()
            .map(|(name, line, struct_h, exact_h, _)| (line, format!("{struct_h}\u{1f}{exact_h}\u{1f}{name}\u{1f}")))
            .collect();
    }
}

fn extract_rust(ctx: FactContext<'_>, normalized: Normalized<'_>, checked: &mut CheckedOutcome) {
    if ctx.needs.imports {
        checked.rust_imports = extract_rust_imports(&ctx.parsed.text, &ctx.parsed.tree);
    }
    extract_rust_blocks(ctx, checked);
    if !ctx.parsed.is_test
        && ctx.needs.cohesion
        && let Some(text) = normalized.as_ref()
    {
        checked.cohesion_facts = extract_cohesion_facts_with_tree(ctx.shown_path, text.as_ref(), &ctx.parsed.tree);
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
