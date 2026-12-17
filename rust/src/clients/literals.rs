//! String literal extraction shared by script client detection.

use tree_sitter::Node;

use crate::syntax::ParsedFile;

pub const STRING_LITERAL_KINDS: &[&str] = &["string"];

pub fn string_content(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node?;
    if !STRING_LITERAL_KINDS.contains(&node.kind()) {
        return None;
    }
    Some(
        parsed
            .node_text(node)
            .trim_matches(|ch| matches!(ch, '"' | '\'' | '`'))
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::TypeScript, text.to_string(), false).expect("parse")
    }

    #[test]
    fn extracts_quoted_strings() {
        let parsed = parse("a.ts", "import a from 'pkg-a';\nimport b from \"pkg-b\";\n");
        let strings = parsed.nodes_of(STRING_LITERAL_KINDS);
        let values: Vec<String> = strings
            .into_iter()
            .filter_map(|node| string_content(&parsed, Some(node)))
            .collect();
        assert!(values.contains(&"pkg-a".to_string()));
        assert!(values.contains(&"pkg-b".to_string()));
    }

    #[test]
    fn non_string_nodes_return_none() {
        let parsed = parse("a.ts", "const x = 1;\n");
        let number = parsed.nodes_of(&["number"]).into_iter().next().expect("number");
        assert_eq!(string_content(&parsed, Some(number)), None);
        assert_eq!(string_content(&parsed, None), None);
    }
}
