const ONE_LAST_SEGMENT: &str = "[^/]+";
const ONE_SEGMENT: &str = "[^/]+/";
const ANY_SEGMENTS: &str = "(?:.+/)?";
const ANY_LAST_SEGMENTS: &str = ".*";
const SPECIAL_CHARACTERS: &str = "()[]{}?*+-|^$\\.&~# ";

fn escape_special(character: char) -> String {
    match character {
        '\t' => "\\t".to_string(),
        '\n' => "\\n".to_string(),
        '\r' => "\\r".to_string(),
        '\u{b}' => "\\x0b".to_string(),
        '\u{c}' => "\\x0c".to_string(),
        character if SPECIAL_CHARACTERS.contains(character) => format!("\\{character}"),
        character => character.to_string(),
    }
}

fn merge_chunks(chunks: &mut Vec<String>) {
    let mut position = chunks.len();
    while position > 1 {
        position -= 1;
        let (previous, current) = (&chunks[position - 1], &chunks[position]);
        let descending = matches!(
            (previous.chars().next_back(), current.chars().next()),
            (Some(last), Some(first)) if last > first
        );
        if descending {
            let merged: String = previous
                .chars()
                .take(previous.chars().count() - 1)
                .chain(current.chars().skip(1))
                .collect();
            chunks[position - 1] = merged;
            chunks.remove(position);
        }
    }
}

fn class_chunks(characters: &[char], start: usize, end: usize) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    let mut chunk_start = start;
    let mut cursor = if characters[start] == '!' { start + 2 } else { start + 1 };
    while let Some(hyphen) = (cursor..end).find(|scan| characters[*scan] == '-') {
        chunks.push(characters[chunk_start..hyphen].iter().collect());
        chunk_start = hyphen + 1;
        cursor = hyphen + 3;
    }
    let chunk: String = characters[chunk_start..end].iter().collect();
    match chunk.is_empty() {
        true => {
            if let Some(last) = chunks.last_mut() {
                last.push('-');
            }
        }
        false => chunks.push(chunk),
    }
    merge_chunks(&mut chunks);
    chunks
}

fn class_contents(characters: &[char], start: usize, end: usize) -> String {
    let stuff: String = characters[start..end].iter().collect();
    if !stuff.contains('-') {
        return stuff.replace('\\', "\\\\");
    }
    class_chunks(characters, start, end)
        .iter()
        .map(|chunk| chunk.replace('\\', "\\\\").replace('-', "\\-"))
        .collect::<Vec<_>>()
        .join("-")
}

fn render_class(stuff: &str) -> String {
    match stuff {
        "" => return "[^\\s\\S]".to_string(),
        "!" => return ".".to_string(),
        _ => {}
    }
    let escaped = stuff.replace('&', "\\&").replace('~', "\\~").replace('|', "\\|");
    let rendered = match escaped.strip_prefix('!') {
        Some(rest) => format!("^{rest}"),
        None if escaped.starts_with('^') || escaped.starts_with('[') => format!("\\{escaped}"),
        None => escaped,
    };
    format!("[{rendered}]")
}

fn translate_class(characters: &[char], start: usize) -> (String, usize) {
    let length = characters.len();
    let mut end = start;
    if end < length && characters[end] == '!' {
        end += 1;
    }
    if end < length && characters[end] == ']' {
        end += 1;
    }
    while end < length && characters[end] != ']' {
        end += 1;
    }
    if end >= length {
        return ("\\[".to_string(), start);
    }
    (render_class(&class_contents(characters, start, end)), end + 1)
}

fn skip_stars(characters: &[char], index: usize) -> usize {
    characters[index..]
        .iter()
        .position(|character| *character != '*')
        .map_or(characters.len(), |offset| index + offset)
}

fn translate_segment(pattern: &str) -> String {
    let characters: Vec<char> = pattern.chars().collect();
    let mut translated = String::new();
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        index += 1;
        match character {
            '*' => {
                translated.push_str("[^/]*");
                index = skip_stars(&characters, index);
            }
            '?' => translated.push_str("[^/]"),
            '[' => {
                let (class, next) = translate_class(&characters, index);
                translated.push_str(&class);
                index = next;
            }
            _ => translated.push_str(&escape_special(character)),
        }
    }
    translated
}

fn translate_part(parts: &[&str], index: usize, translated: &mut String) {
    let last = parts.len() - 1;
    match parts[index] {
        "*" => translated.push_str(if index < last { ONE_SEGMENT } else { ONE_LAST_SEGMENT }),
        "**" if index == last => translated.push_str(ANY_LAST_SEGMENTS),
        "**" if parts.get(index + 1) == Some(&"**") => {}
        "**" => translated.push_str(ANY_SEGMENTS),
        part => {
            translated.push_str(&translate_segment(part));
            if index < last {
                translated.push('/');
            }
        }
    }
}

pub(crate) fn glob_translate_into(pattern: &str, translated: &mut String) {
    let parts: Vec<&str> = pattern.split('/').collect();
    for index in 0..parts.len() {
        translate_part(&parts, index, translated);
    }
}
