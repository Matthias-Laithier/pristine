use std::sync::LazyLock;

use regex::{Captures, Regex, RegexBuilder};

use super::{Graph, Set, compact_clusters, link_all};

static SCRIPT_NOISE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    RegexBuilder::new(r#"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|"(?:\\.|[^"\\\n])*"|`(?:\\.|[^`\\])*`"#)
        .dot_matches_new_line(true)
        .build()
        .ok()
});
static SCRIPT_DECL: LazyLock<Option<Regex>> = LazyLock::new(|| {
    RegexBuilder::new(
        r"^(?P<export>export\s+(?:default\s+)?)?(?:declare\s+)?(?:async\s+)?(?:function\*?|const|let|var|class|interface|type|enum)\s+(?P<name>[A-Za-z_$][\w$]*)",
    )
    .multi_line(true)
    .build()
    .ok()
});
static IDENTIFIERS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\b[A-Za-z_$][\w$]*\b").ok());

fn blank_noise(raw: &str) -> String {
    "\n".repeat(raw.bytes().filter(|byte| *byte == b'\n').count())
}

fn template_step(bytes: &[u8], index: usize, depth: &mut usize) -> (usize, Option<u8>) {
    let character = bytes[index];
    if *depth == 0 && bytes.get(index..index + 2) == Some(b"${") {
        *depth = 1;
        return (index + 2, Some(b' '));
    }
    if *depth == 0 && character == b'\\' {
        return (index + 2, None);
    }
    if *depth > 0 {
        match character {
            b'{' => *depth += 1,
            b'}' => *depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    let output = if *depth > 0 || character == b'\n' {
        character
    } else {
        b' '
    };
    (index + 1, Some(output))
}

fn strip_template(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut depth = 0usize;
    let mut index = 1;
    while index < bytes.len().saturating_sub(1) {
        let (next, byte) = template_step(bytes, index, &mut depth);
        if let Some(byte) = byte {
            output.push(byte);
        }
        index = next;
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn strip_noise(captures: &Captures<'_>) -> String {
    let Some(found) = captures.get(0) else {
        return String::new();
    };
    let raw = found.as_str();
    if raw.starts_with('`') {
        strip_template(raw)
    } else {
        blank_noise(raw)
    }
}

fn clean_script(text: &str) -> String {
    let Some(pattern) = SCRIPT_NOISE.as_ref() else {
        return text.to_string();
    };
    let mut cleaned = String::with_capacity(text.len());
    let mut previous = 0;
    for captures in pattern.captures_iter(text) {
        let Some(found) = captures.get(0) else {
            continue;
        };
        cleaned.push_str(&text[previous..found.start()]);
        cleaned.push_str(&strip_noise(&captures));
        previous = found.end();
    }
    cleaned.push_str(&text[previous..]);
    cleaned
}

fn declarations(pattern: &Regex, cleaned: &str) -> Vec<(usize, bool, String)> {
    pattern
        .captures_iter(cleaned)
        .filter_map(|captures| {
            let whole = captures.get(0)?;
            let name = captures.name("name")?.as_str().to_string();
            Some((whole.start(), captures.name("export").is_some(), name))
        })
        .collect()
}

fn references(cleaned: &str, declarations: &[(usize, bool, String)], index: usize, declared: &Set) -> Set {
    let (start, _, name) = &declarations[index];
    let end = declarations
        .get(index + 1)
        .map(|(next, _, _)| *next)
        .unwrap_or(cleaned.len());
    let Some(pattern) = IDENTIFIERS.as_ref() else {
        return Set::default();
    };
    pattern
        .find_iter(&cleaned[*start..end])
        .map(|found| found.as_str())
        .filter(|candidate| declared.contains(*candidate) && *candidate != name)
        .map(str::to_string)
        .collect()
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
    let public: Set = declarations
        .iter()
        .filter(|(_, exported, _)| *exported)
        .map(|(_, _, name)| name.clone())
        .collect();
    if public.len() < min_public {
        return String::new();
    }
    let declared: Set = declarations.iter().map(|(_, _, name)| name.clone()).collect();
    let mut neighbors = Graph::default();
    for (index, (_, _, name)) in declarations.iter().enumerate() {
        let found = references(&cleaned, &declarations, index, &declared);
        link_all(&mut neighbors, name, &found);
    }
    compact_clusters(&public, &neighbors)
}

#[cfg(test)]
mod tests {
    use super::script_clusters;

    #[test]
    fn clusters_exported_script_symbols_and_template_references() {
        let source = concat!(
            "export const a1 = 1;\n",
            "export const a2 = () => a1;\n",
            "export const b1 = 2;\n",
            "export const b2 = () => b1;\n",
        );
        assert_eq!(script_clusters(source, 4), "a1,a2|b1,b2");
        let templated = concat!(
            "const PREFIX = 'p';\n",
            "export const a1 = () => `${PREFIX}:1`;\n",
            "export const a2 = () => a1();\n",
            "export const b1 = () => `${PREFIX}:2`;\n",
            "export const b2 = () => b1();\n",
        );
        assert_eq!(script_clusters(templated, 4), "");
    }
}
