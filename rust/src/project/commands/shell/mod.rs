use self::wrappers::wrapper_child;

mod calls;
pub mod ini;
pub mod jsonc;
mod scripts;
pub mod wrappers;

pub use calls::{command_swallows_failure, guarded_program_calls, program_calls};
pub use scripts::{SCRIPT_RUNNERS, invoked_make_targets, invoked_script, positionals, with_package_scripts};

const PUNCTUATION_CHARACTERS: &[char] = &['(', ')', ';', '<', '>', '|', '&'];
const OPERATOR_CHARACTERS: &[char] = &['(', ')', ';', '&', '|'];
pub fn words_of(command: &str) -> Vec<String> {
    shlex_words(command).unwrap_or_else(|()| command.split_whitespace().map(str::to_string).collect())
}
fn shlex_words(command: &str) -> Result<Vec<String>, ()> {
    let characters: Vec<char> = command.chars().collect();
    let mut words = Vec::new();
    let mut index = 0;
    while index < characters.len() {
        index = skip_ignored(&characters, index);
        if characters.get(index).is_none() {
            break;
        }
        let (token, next) = read_token(&characters, index)?;
        words.push(token);
        index = next;
    }
    Ok(words)
}
fn skip_ignored(characters: &[char], mut index: usize) -> usize {
    while let Some(character) = characters.get(index) {
        if character.is_whitespace() {
            index += 1;
            continue;
        }
        if *character != '#' {
            break;
        }
        index = comment_end(characters, index);
    }
    index
}
fn read_token(characters: &[char], mut index: usize) -> Result<(String, usize), ()> {
    let mut token = String::new();
    while let Some(character) = characters.get(index).copied() {
        match character {
            '\\' => index = escape_into(&mut token, characters, index)?,
            '\'' => index = single_quoted_into(&mut token, characters, index)?,
            '"' => index = double_quoted_into(&mut token, characters, index)?,
            '#' => return Ok((token, comment_end(characters, index))),
            other if other.is_whitespace() => break,
            other if PUNCTUATION_CHARACTERS.contains(&other) => return Ok(terminated(token, characters, index)),
            other => {
                token.push(other);
                index += 1;
            }
        }
    }
    Ok((token, index))
}
fn terminated(token: String, characters: &[char], index: usize) -> (String, usize) {
    if token.is_empty() {
        return operator_run(characters, index);
    }
    (token, index)
}
fn operator_run(characters: &[char], index: usize) -> (String, usize) {
    let mut end = index;
    while characters
        .get(end)
        .is_some_and(|character| PUNCTUATION_CHARACTERS.contains(character))
    {
        end += 1;
    }
    (characters[index..end].iter().collect(), end)
}
fn comment_end(characters: &[char], mut index: usize) -> usize {
    while characters.get(index).is_some_and(|character| *character != '\n') {
        index += 1;
    }
    index
}
fn escape_into(token: &mut String, characters: &[char], index: usize) -> Result<usize, ()> {
    let Some(escaped) = characters.get(index + 1) else {
        return Err(());
    };
    token.push(*escaped);
    Ok(index + 2)
}
fn single_quoted_into(token: &mut String, characters: &[char], index: usize) -> Result<usize, ()> {
    let mut cursor = index + 1;
    while let Some(character) = characters.get(cursor) {
        if *character == '\'' {
            return Ok(cursor + 1);
        }
        token.push(*character);
        cursor += 1;
    }
    Err(())
}
fn double_quoted_into(token: &mut String, characters: &[char], index: usize) -> Result<usize, ()> {
    let mut cursor = index + 1;
    while let Some(character) = characters.get(cursor).copied() {
        match character {
            '"' => return Ok(cursor + 1),
            '\\' => cursor = quoted_escape(token, characters, cursor)?,
            other => {
                token.push(other);
                cursor += 1;
            }
        }
    }
    Err(())
}
fn quoted_escape(token: &mut String, characters: &[char], index: usize) -> Result<usize, ()> {
    let Some(escaped) = characters.get(index + 1).copied() else {
        return Err(());
    };
    if escaped == '"' || escaped == '\\' {
        token.push(escaped);
        return Ok(index + 2);
    }
    token.push('\\');
    Ok(index + 1)
}
pub fn is_operator(word: &str) -> bool {
    let mut characters = word.chars();
    match characters.next() {
        Some(first) if OPERATOR_CHARACTERS.contains(&first) => {
            characters.all(|character| OPERATOR_CHARACTERS.contains(&character))
        }
        _ => false,
    }
}
pub fn command_segments(command: &str) -> Vec<Vec<String>> {
    let mut segments: Vec<Vec<String>> = vec![Vec::new()];
    for word in words_of(command) {
        if is_operator(&word) {
            segments.push(Vec::new());
            continue;
        }
        if let Some(segment) = segments.last_mut() {
            segment.push(word);
        }
    }
    segments.into_iter().filter(|segment| !segment.is_empty()).collect()
}
pub fn program_name(word: &str) -> &str {
    word.rsplit_once('/').map_or(word, |(_, name)| name)
}
pub(super) fn call_words(words: &[String]) -> Vec<(String, Vec<String>)> {
    let Some(first) = words.first() else {
        return Vec::new();
    };
    let name = program_name(first);
    let arguments = words[1..].to_vec();
    let mut calls = vec![(name.to_string(), arguments.clone())];
    let Some(child) = wrapper_child(name, &arguments) else {
        return calls;
    };
    if let Some(child_first) = child.first() {
        calls.push((program_name(child_first).to_string(), child[1..].to_vec()));
    }
    calls
}
