//! JSON-with-comments parsing for tool configuration files.

use serde_json::Value;

/// Parse JSONC: comments and trailing commas are tolerated after a strict parse fails.
pub fn parse_jsonc(text: &str) -> Result<Value, serde_json::Error> {
    let stripped = text.strip_prefix('\u{feff}').unwrap_or(text);
    match serde_json::from_str(stripped) {
        Ok(value) => Ok(value),
        Err(_) => {
            let without_comments = strip_comments(stripped);
            let without_trailing = strip_trailing_commas(&without_comments);
            serde_json::from_str(&without_trailing)
        }
    }
}

fn strip_comments(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut output = String::with_capacity(text.len());
    let mut index = 0;
    let mut in_string = false;
    while index < characters.len() {
        let character = characters[index];
        if in_string {
            output.push(character);
            if character == '\\' && index + 1 < characters.len() {
                output.push(characters[index + 1]);
                index += 2;
                continue;
            }
            if character == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if character == '"' {
            in_string = true;
            output.push(character);
            index += 1;
            continue;
        }
        if character == '/' && index + 1 < characters.len() && characters[index + 1] == '/' {
            index += 2;
            while index < characters.len() && characters[index] != '\n' {
                index += 1;
            }
            output.push(' ');
            continue;
        }
        if character == '/' && index + 1 < characters.len() && characters[index + 1] == '*' {
            index += 2;
            while index + 1 < characters.len() && !(characters[index] == '*' && characters[index + 1] == '/') {
                index += 1;
            }
            index = (index + 2).min(characters.len());
            output.push(' ');
            continue;
        }
        output.push(character);
        index += 1;
    }
    output
}

fn strip_trailing_commas(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut output = String::with_capacity(text.len());
    let mut index = 0;
    let mut in_string = false;
    while index < characters.len() {
        let character = characters[index];
        if in_string {
            output.push(character);
            if character == '\\' && index + 1 < characters.len() {
                output.push(characters[index + 1]);
                index += 2;
                continue;
            }
            if character == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        if character == '"' {
            in_string = true;
            output.push(character);
            index += 1;
            continue;
        }
        if character == ',' {
            let mut lookahead = index + 1;
            while lookahead < characters.len() && characters[lookahead].is_whitespace() {
                lookahead += 1;
            }
            if lookahead < characters.len() && matches!(characters[lookahead], '}' | ']') {
                index += 1;
                continue;
            }
        }
        output.push(character);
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
