mod clean;
mod components;

use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};
use rustc_hash::FxHashMap;

use super::MIN_CLUSTER_SIZE;
use clean::clean_script;
use components::Components;

static SCRIPT_DECL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    RegexBuilder::new(
        r"^(?P<export>export\s+(?:default\s+)?)?(?:declare\s+)?(?:async\s+)?(?:function\*?|const|let|var|class|interface|type|enum)\s+(?P<name>[A-Za-z_$][\w$]*)",
    )
    .multi_line(true)
    .build()
    .ok()
});
static IDENTIFIERS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\b[A-Za-z_$][\w$]*\b").ok());

fn declarations<'a>(pattern: &Regex, cleaned: &'a str) -> Vec<(usize, bool, &'a str)> {
    pattern
        .captures_iter(cleaned)
        .filter_map(|captures| {
            let whole = captures.get(0)?;
            let name = captures.name("name")?.as_str();
            Some((whole.start(), captures.name("export").is_some(), name))
        })
        .collect()
}

fn is_ascii_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn scan_ascii_identifiers<'a>(slice: &'a str, mut on_ident: impl FnMut(&'a str) -> bool) -> bool {
    let bytes = slice.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if !is_ascii_word(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < bytes.len() && is_ascii_word(bytes[i]) {
            i += 1;
        }
        if !bytes[start].is_ascii_digit() && on_ident(&slice[start..i]) {
            return true;
        }
    }
    false
}

fn scan_references<'a>(
    slice: &'a str,
    owner: usize,
    declared: &FxHashMap<&'a str, usize>,
    components: &mut Components,
    limit: usize,
) -> bool {
    let mut visit = |candidate: &str| -> bool {
        let Some(&target) = declared.get(candidate) else {
            return false;
        };
        target != owner && components.link(owner, target) > limit
    };
    if slice.is_ascii() && memchr::memchr(b'$', slice.as_bytes()).is_none() {
        return scan_ascii_identifiers(slice, visit);
    }
    let Some(pattern) = IDENTIFIERS.as_ref() else {
        return false;
    };
    pattern.find_iter(slice).any(|found| visit(found.as_str()))
}

fn format_clusters(public_names: &[(&str, usize)], components: &mut Components, limit: usize) -> String {
    let mut groups: FxHashMap<usize, Vec<&str>> = FxHashMap::default();
    for &(name, id) in public_names {
        groups.entry(components.root(id)).or_default().push(name);
    }
    let mut clusters: Vec<Vec<&str>> = groups.into_values().collect();
    if clusters.iter().any(|cluster| cluster.len() > limit) {
        return String::new();
    }
    for cluster in &mut clusters {
        cluster.sort_unstable();
    }
    clusters.sort_unstable_by(|a, b| a[0].cmp(b[0]));
    clusters
        .iter()
        .map(|cluster| cluster.join(","))
        .collect::<Vec<_>>()
        .join("|")
}

pub(crate) fn script_clusters(text: &str, min_public: usize) -> String {
    if text.matches("export").count() < min_public {
        return String::new();
    }
    let Some(pattern) = SCRIPT_DECL.as_ref() else {
        return String::new();
    };
    let cleaned = clean_script(text);
    let declarations = declarations(pattern, &cleaned);
    let (declared, public_flags, public_names) = index_declarations(&declarations);
    if public_names.len() < min_public {
        return String::new();
    }
    let limit = public_names.len().saturating_sub(MIN_CLUSTER_SIZE);
    let mut components = Components::new(public_flags.len(), &public_flags);
    for (index, &(start, _, name)) in declarations.iter().enumerate() {
        let end = declarations.get(index + 1).map_or(cleaned.len(), |(next, _, _)| *next);
        if scan_references(&cleaned[start..end], declared[name], &declared, &mut components, limit) {
            return String::new();
        }
    }
    format_clusters(&public_names, &mut components, limit)
}

type IndexedDecls<'a> = (FxHashMap<&'a str, usize>, Vec<bool>, Vec<(&'a str, usize)>);

fn index_declarations<'a>(declarations: &[(usize, bool, &'a str)]) -> IndexedDecls<'a> {
    let mut declared: FxHashMap<&'a str, usize> = FxHashMap::default();
    let mut public_flags = Vec::new();
    let mut public_names = Vec::new();
    for &(_, exported, name) in declarations {
        let id = *declared.entry(name).or_insert_with(|| {
            public_flags.push(false);
            public_flags.len() - 1
        });
        if exported && !public_flags[id] {
            public_flags[id] = true;
            public_names.push((name, id));
        }
    }
    (declared, public_flags, public_names)
}

#[cfg(test)]
mod tests {
    use super::script_clusters;

    #[test]
    fn clusters_exported_script_symbols_and_template_references() {
        let source =
            "export const a1 = 1;\nexport const a2 = () => a1;\nexport const b1 = 2;\nexport const b2 = () => b1;\n";
        assert_eq!(script_clusters(source, 4), "a1,a2|b1,b2");
        let templated = "const PREFIX = 'p';\nexport const a1 = () => `${PREFIX}:1`;\nexport const a2 = () => a1();\nexport const b1 = () => `${PREFIX}:2`;\nexport const b2 = () => b1();\n";
        assert_eq!(script_clusters(templated, 4), "");
    }

    #[test]
    fn dollar_and_unicode_identifiers_match_regex_boundaries() {
        let dollar =
            "export const $a1 = 1;\nexport const a2 = () => $a1;\nexport const b1 = 2;\nexport const b2 = () => b1;\n";
        assert_eq!(script_clusters(dollar, 4), "$a1|a2|b1,b2");
        let mid_dollar =
            "export const a$1 = 1;\nexport const a2 = () => a$1;\nexport const b1 = 2;\nexport const b2 = () => b1;\n";
        assert_eq!(script_clusters(mid_dollar, 4), "a$1,a2|b1,b2");
        let unicode =
            "export const aα1 = 1;\nexport const a2 = () => aα1;\nexport const b1 = 2;\nexport const b2 = () => b1;\n";
        assert_eq!(script_clusters(unicode, 4), "a2,aα1|b1,b2");
    }
}
