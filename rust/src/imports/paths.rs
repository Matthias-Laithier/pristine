pub use crate::files::paths::{basename, dirname, join_path as join, normpath};

pub(crate) fn needs_normalization(path: &str) -> bool {
    path.contains("//")
        || path.contains("/./")
        || path.contains("/../")
        || path.ends_with('/')
        || path.ends_with("/.")
        || path.ends_with("/..")
}

pub fn normalize_dir(directory: &str) -> String {
    if directory.is_empty() || directory == "." {
        return String::from(".");
    }
    if needs_normalization(directory) {
        normpath(directory)
    } else {
        directory.to_string()
    }
}

pub fn parent_dir(directory: &str) -> String {
    if matches!(directory, "" | "." | "/") {
        return directory.to_string();
    }
    match dirname(directory) {
        "" => String::from("."),
        parent => parent.to_string(),
    }
}

pub(crate) fn join_entry(directory: &str, name: &str) -> String {
    match directory {
        "/" => format!("/{name}"),
        "" | "." => name.to_string(),
        _ => format!("{directory}/{name}"),
    }
}

pub fn split(path: &str) -> (&str, &str) {
    (dirname(path), basename(path))
}

pub fn splitext(path: &str) -> (&str, &str) {
    let separator = path.rfind('/').map_or(0, |index| index + 1);
    let Some(dot) = path.rfind('.').filter(|index| *index > separator) else {
        return (path, "");
    };
    if path[separator..dot].bytes().all(|byte| byte == b'.') {
        return (path, "");
    }
    (&path[..dot], &path[dot..])
}

pub fn path_suffix(path: &str) -> &str {
    splitext(path).1
}
