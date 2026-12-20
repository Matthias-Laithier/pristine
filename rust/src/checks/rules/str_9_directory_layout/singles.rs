use std::collections::BTreeMap;

use rustc_hash::FxHashSet;

use crate::checks::core::placement::common::{base_name, dir_of, finding};
use crate::files::path_roles::RESULT_CACHE_DIRECTORY;
use crate::imports::paths::splitext;
use crate::reports::findings::{Finding, Severity};

use super::cache::DirectoryCache;
use super::status::{CHECK_ID, PRESCRIBED_FOLDERS, ROUTING_FOLDERS, SCRIPT_SUFFIXES};
use super::{CheckedDirectories, DirectoryFiles};

const LONE_MSG: &str = "folder '{}/' holds only this file; move the file into the parent directory, or into the folder of the files it belongs with";

type Single<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str);

fn push_word(output: &mut Vec<String>, current: &mut String) {
    if !current.is_empty() {
        output.push(std::mem::take(current).to_lowercase());
    }
}

fn words(text: &str) -> Vec<String> {
    let mut output = Vec::new();
    let mut current = String::new();
    let mut previous = None;
    for character in text.chars() {
        let separator = matches!(character, '_' | '.' | '-' | '(' | ')' | '[' | ']') || character.is_whitespace();
        let camel = previous.is_some_and(|prior: char| prior.is_ascii_lowercase() || prior.is_ascii_digit())
            && character.is_ascii_uppercase();
        if separator || camel {
            push_word(&mut output, &mut current);
        } else {
            current.push(character);
        }
        previous = Some(character);
    }
    push_word(&mut output, &mut current);
    output
}

fn conventional_name(name: &str, stem: &str, folder_words: &[String], name_words: &[String]) -> bool {
    matches!(name, "__init__.py" | "__main__.py")
        || matches!(name, "mod.rs" | "lib.rs" | "main.rs")
        || stem == "index"
        || name_words.get(..folder_words.len()) == Some(folder_words)
        || folder_words.iter().any(|word| word == "test")
}

fn exempt_folder(folders: &FxHashSet<&str>, extension: &str) -> bool {
    folders.iter().any(|folder| PRESCRIBED_FOLDERS.contains(folder))
        || (SCRIPT_SUFFIXES.contains(&extension) && folders.iter().any(|folder| ROUTING_FOLDERS.contains(folder)))
}

fn is_candidate_lone(directory: &str, folder: &str, name: &str) -> bool {
    let folder_words = words(folder);
    let name_words = words(name);
    let folders_lowered = directory.to_lowercase();
    let folders: FxHashSet<&str> = folders_lowered.split('/').collect();
    let (stem, extension) = match name.rfind('.') {
        Some(index) if index > 0 && !name.starts_with('.') => (&name[..index], &name[index..]),
        _ => splitext(name),
    };
    !conventional_name(name, stem, &folder_words, &name_words) && !exempt_folder(&folders, extension)
}

fn is_lone_on_disk(base: &str, directory: &str, parent: &str, name: &str, cache: &mut DirectoryCache) -> bool {
    let Some(entries) = cache.read(base, directory) else {
        return false;
    };
    let names: Vec<&str> = entries
        .iter()
        .map(|entry| entry.name.as_str())
        .filter(|name| !matches!(*name, "__pycache__" | RESULT_CACHE_DIRECTORY))
        .collect();
    names.len() == 1 && names[0] == name && cache.can_merge(base, parent)
}

fn collect_singles<'a>(
    directories: &DirectoryFiles<'a>,
    checked_by_dir: &CheckedDirectories,
) -> (FxHashSet<String>, Vec<Single<'a>>) {
    let mut layouts = FxHashSet::default();
    let mut singles = Vec::new();
    for &(directory, files) in directories {
        let folder = base_name(directory);
        if files.len() > 1 {
            layouts.insert(folder.to_lowercase());
        } else if !folder.is_empty() && checked_by_dir.contains_key(directory) {
            singles.push((
                directory,
                dir_of(directory),
                folder,
                base_name(&files[0]),
                files[0].as_str(),
            ));
        }
    }
    (layouts, singles)
}

fn count_parent_files<'a>(parent: &'a str, files: &'a [String], slots: &mut BTreeMap<(&'a str, &'a str), usize>) {
    for file in files {
        if let Some(slot) = slots.get_mut(&(parent, base_name(file))) {
            *slot += 1;
        }
    }
}

fn name_slots<'a>(directories: &DirectoryFiles<'a>, singles: &[Single<'a>]) -> BTreeMap<(&'a str, &'a str), usize> {
    let needed: FxHashSet<&str> = singles.iter().map(|single| single.1).collect();
    let mut slots: BTreeMap<(&str, &str), usize> = singles.iter().map(|single| ((single.1, single.3), 0)).collect();
    for &(directory, files) in directories {
        let parent = dir_of(directory);
        if !needed.contains(parent) {
            continue;
        }
        count_parent_files(parent, files, &mut slots);
    }
    slots
}

pub(super) fn single_file_folders(
    base: &str,
    directories: &DirectoryFiles<'_>,
    checked_by_dir: &CheckedDirectories,
    cache: &mut DirectoryCache,
) -> Vec<Finding> {
    let (layouts, mut singles) = collect_singles(directories, checked_by_dir);
    singles.retain(|(directory, _, folder, name, _)| {
        !layouts.contains(&folder.to_lowercase()) && is_candidate_lone(directory, folder, name)
    });
    if singles.is_empty() {
        return Vec::new();
    }
    let slots = name_slots(directories, &singles);
    singles.retain(|(_, parent, _, name, _)| slots.get(&(parent, name)).copied().unwrap_or(0) <= 1);
    if singles.is_empty() {
        return Vec::new();
    }
    cache.preload(
        base,
        singles
            .iter()
            .flat_map(|(directory, parent, _, _, _)| [*directory, *parent]),
    );
    singles
        .into_iter()
        .filter(|(directory, parent, _, name, _)| is_lone_on_disk(base, directory, parent, name, cache))
        .map(|(_, _, folder, _, path)| finding(path, 1, CHECK_ID, Severity::Warning, LONE_MSG.replace("{}", folder)))
        .collect()
}
