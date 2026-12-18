use std::env;
use std::fs;
use std::path::Path;

pub fn is_file(path: impl AsRef<Path>) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

pub fn is_dir(path: impl AsRef<Path>) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

pub fn exists(path: impl AsRef<Path>) -> bool {
    fs::metadata(path).is_ok()
}

pub fn is_symlink(path: impl AsRef<Path>) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_symlink())
}

pub fn rpartition(path: &str, separator: char) -> (&str, &str, &str) {
    path.rfind(separator).map_or(("", "", path), |index| {
        let end = index + separator.len_utf8();
        (&path[..index], &path[index..end], &path[end..])
    })
}

pub fn rsplit_once(path: &str, separator: char) -> Option<(&str, &str)> {
    path.rfind(separator)
        .map(|index| (&path[..index], &path[index + separator.len_utf8()..]))
}

pub fn dirname(path: &str) -> &str {
    let Some(index) = path.rfind('/') else {
        return "";
    };
    let head = &path[..index + 1];
    if head.is_empty() || head.bytes().all(|byte| byte == b'/') {
        return head;
    }
    head.trim_end_matches('/')
}

pub fn basename(path: &str) -> &str {
    rsplit_once(path, '/').map_or(path, |(_, name)| name)
}

pub fn join_path(directory: &str, name: &str) -> String {
    if name.starts_with('/') || directory.is_empty() {
        return name.to_string();
    }
    let separator = if directory.ends_with('/') { "" } else { "/" };
    format!("{directory}{separator}{name}")
}

fn push_component<'a>(components: &mut Vec<&'a str>, component: &'a str, absolute: bool) {
    if component.is_empty() || component == "." {
        return;
    }
    if component != ".." || (!absolute && components.is_empty()) || components.last().is_some_and(|last| *last == "..")
    {
        components.push(component);
    } else if !components.is_empty() {
        components.pop();
    }
}

pub fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let slashes = pure_root(path).0.len();
    let mut components = Vec::new();
    for component in path.split('/') {
        push_component(&mut components, component, slashes > 0);
    }
    let normalized = "/".repeat(slashes) + &components.join("/");
    match normalized.is_empty() {
        true => ".".to_string(),
        false => normalized,
    }
}

pub fn abspath(path: &str) -> String {
    if path.starts_with('/') {
        return normpath(path);
    }
    normpath(&join_path(&current_dir(), path))
}

pub fn current_dir() -> String {
    env::current_dir().map_or_else(|_| ".".to_string(), |path| path.to_string_lossy().into_owned())
}

fn pure_root(path: &str) -> (&str, &str) {
    if path.starts_with("//") && !path.starts_with("///") {
        ("//", &path[2..])
    } else if path.starts_with('/') {
        ("/", path.trim_start_matches('/'))
    } else {
        ("", path)
    }
}

pub fn pure_posix_parts(path: &str) -> Vec<&str> {
    let (root, rest) = pure_root(path);
    let mut parts = Vec::new();
    if !root.is_empty() {
        parts.push(root);
    }
    parts.extend(rest.split('/').filter(|part| !part.is_empty() && *part != "."));
    parts
}

pub fn pure_path_string(path: &str) -> String {
    let parts = pure_posix_parts(path);
    match parts.first() {
        None => ".".to_string(),
        Some(root) if *root == "/" || *root == "//" => format!("{}{}", root, parts[1..].join("/")),
        _ => parts.join("/"),
    }
}

pub fn python_name(path: &str) -> &str {
    match pure_posix_parts(path).last() {
        Some(part) if *part != "/" && *part != "//" => part,
        _ => "",
    }
}

pub fn python_suffix(name: &str) -> &str {
    let stripped = name.trim_start_matches('.');
    stripped.rfind('.').map_or("", |index| &stripped[index..])
}

fn parts_ancestor(first: &str, second: &str) -> bool {
    let first_parts = pure_posix_parts(first);
    let second_parts = pure_posix_parts(second);
    first_parts.len() < second_parts.len() && second_parts.starts_with(&first_parts)
}

fn trimmed_ancestor(first: &str, second: &str) -> bool {
    let a = if first == "/" { "/" } else { first.trim_end_matches('/') };
    let b = if second == "/" {
        "/"
    } else {
        second.trim_end_matches('/')
    };
    if a.is_empty() || a == "." {
        return !b.is_empty() && b != ".";
    }
    if a == "/" {
        return b.chars().count() > 1 && b.starts_with('/');
    }
    let prefix_length = a.chars().count();
    b.chars().count() > prefix_length && b.chars().nth(prefix_length) == Some('/') && b.starts_with(a)
}

pub fn is_ancestor(first: &str, second: &str) -> bool {
    if first.contains("//") || second.contains("//") || first.starts_with("./") || second.starts_with("./") {
        return parts_ancestor(first, second);
    }
    trimmed_ancestor(first, second)
}
