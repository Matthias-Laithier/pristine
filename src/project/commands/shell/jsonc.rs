use serde_json::Value;

pub fn parse_jsonc(text: &str) -> Result<Value, serde_json::Error> {
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    serde_json::from_str(stripped).or_else(|_| {
        let without_trailing = strip_trailing_commas(&strip_comments(stripped));
        serde_json::from_str(&without_trailing)
    })
}
fn copy_string(characters: &[char], start: usize, output: &mut String) -> usize {
    let mut index = start;
    while index < characters.len() {
        let character = characters[index];
        output.push(character);
        index += 1;
        if character == '\\' && index < characters.len() {
            output.push(characters[index]);
            index += 1;
            continue;
        }
        if character == '"' && index > start + 1 {
            break;
        }
    }
    index
}
fn line_comment_end(characters: &[char], start: usize) -> usize {
    let mut index = start + 2;
    while index < characters.len() && characters[index] != '\n' {
        index += 1;
    }
    index
}
fn block_comment_end(characters: &[char], start: usize) -> usize {
    let mut index = start + 2;
    while index + 1 < characters.len() && !(characters[index] == '*' && characters[index + 1] == '/') {
        index += 1;
    }
    (index + 2).min(characters.len())
}
fn strip_comments(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut output = String::with_capacity(text.len());
    let mut index = 0;
    while index < characters.len() {
        if characters[index] == '"' {
            index = copy_string(&characters, index, &mut output);
            continue;
        }
        if characters[index] == '/' && characters.get(index + 1) == Some(&'/') {
            index = line_comment_end(&characters, index);
            output.push(' ');
            continue;
        }
        if characters[index] == '/' && characters.get(index + 1) == Some(&'*') {
            index = block_comment_end(&characters, index);
            output.push(' ');
            continue;
        }
        output.push(characters[index]);
        index += 1;
    }
    output
}
fn is_trailing_comma(characters: &[char], index: usize) -> bool {
    let mut lookahead = index + 1;
    while lookahead < characters.len() && characters[lookahead].is_whitespace() {
        lookahead += 1;
    }
    characters
        .get(lookahead)
        .is_some_and(|character| matches!(character, '}' | ']'))
}
fn strip_trailing_commas(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut output = String::with_capacity(text.len());
    let mut index = 0;
    while index < characters.len() {
        if characters[index] == '"' {
            index = copy_string(&characters, index, &mut output);
            continue;
        }
        if characters[index] == ',' && is_trailing_comma(&characters, index) {
            index += 1;
            continue;
        }
        output.push(characters[index]);
        index += 1;
    }
    output
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_and_trailing_commas_are_tolerated() {
        let text = "{\n  // shared settings\n  \"extends\": [\"./config/base.json\"], /* trailing */\n  \"compilerOptions\": {\"outDir\": \"dist\",},\n}";
        let value = parse_jsonc(text).expect("valid jsonc");
        assert!(value.get("extends").is_some());
        assert!(value["compilerOptions"].get("outDir").is_some());
    }
    #[test]
    fn comments_inside_strings_are_preserved() {
        let value = parse_jsonc(r#"{"url": "http://x/*y*/", "comma": "a,]"}"#).expect("valid json");
        assert_eq!(value["url"], "http://x/*y*/");
        assert_eq!(value["comma"], "a,]");
    }
    #[test]
    fn bom_and_invalid_documents() {
        assert!(parse_jsonc("\u{feff}{}").is_ok());
        assert!(parse_jsonc("{\"a\": }").is_err());
    }
}
