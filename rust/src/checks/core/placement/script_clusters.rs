use std::sync::LazyLock;

use regex::{Captures, Regex, RegexBuilder};

use crate::checks::core::placement::clusters::{Graph, Set, compact_clusters, link_all};

static SCRIPT_NOISE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r#"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|"(?:\\.|[^"\\\n])*"|`(?:\\.|[^`\\])*`"#)
        .dot_matches_new_line(true)
        .build()
        .expect("script noise regex")
});
static SCRIPT_DECL: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(
        r"^(?P<export>export\s+(?:default\s+)?)?(?:declare\s+)?(?:async\s+)?(?:function\*?|const|let|var|class|interface|type|enum)\s+(?P<name>[A-Za-z_$][\w$]*)",
    )
    .multi_line(true)
    .build()
    .expect("script declaration regex")
});
static IDENTIFIERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b[A-Za-z_$][\w$]*\b").expect("identifier regex"));

fn strip_noise(captures: &Captures<'_>) -> String {
    let raw = captures.get(0).expect("whole noise match").as_str();
    if !raw.starts_with('`') {
        return "\n".repeat(raw.bytes().filter(|byte| *byte == b'\n').count());
    }
    let bytes = raw.as_bytes();
    let mut output = Vec::with_capacity(bytes.len());
    let mut index = 1;
    let mut depth = 0usize;
    while index < bytes.len().saturating_sub(1) {
        let character = bytes[index];
        if depth == 0 && bytes.get(index..index + 2) == Some(b"${") {
            depth = 1;
            index += 2;
            output.push(b' ');
        } else if depth == 0 && character == b'\\' {
            index += 2;
        } else {
            if depth > 0 {
                match character {
                    b'{' => depth += 1,
                    b'}' => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            output.push(if depth > 0 || character == b'\n' {
                character
            } else {
                b' '
            });
            index += 1;
        }
    }
    String::from_utf8_lossy(&output).into_owned()
}

fn clean_script(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len());
    let mut previous = 0;
    for captures in SCRIPT_NOISE.captures_iter(text) {
        let found = captures.get(0).expect("whole noise match");
        cleaned.push_str(&text[previous..found.start()]);
        cleaned.push_str(&strip_noise(&captures));
        previous = found.end();
    }
    cleaned.push_str(&text[previous..]);
    cleaned
}

pub(crate) fn script_clusters(text: &str, min_public: usize) -> String {
    if text.matches("export").count() < min_public {
        return String::new();
    }
    let cleaned = clean_script(text);
    let declarations: Vec<(usize, bool, String)> = SCRIPT_DECL
        .captures_iter(&cleaned)
        .filter_map(|captures| {
            let whole = captures.get(0)?;
            let name = captures.name("name")?.as_str().to_string();
            Some((whole.start(), captures.name("export").is_some(), name))
        })
        .collect();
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
    for (index, (start, _, name)) in declarations.iter().enumerate() {
        let end = declarations
            .get(index + 1)
            .map(|(next, _, _)| *next)
            .unwrap_or(cleaned.len());
        let references: Set = IDENTIFIERS
            .find_iter(&cleaned[*start..end])
            .map(|found| found.as_str())
            .filter(|candidate| declared.contains(*candidate) && *candidate != name)
            .map(str::to_string)
            .collect();
        link_all(&mut neighbors, name, &references);
    }
    compact_clusters(&public, &neighbors)
}

#[cfg(test)]
mod tests {
    use super::*;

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
