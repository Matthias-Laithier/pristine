//! POSIX path helpers mirroring `posixpath` semantics used by the Python
//! implementation. Working with `/`-separated repository-relative paths keeps
//! module resolution independent from the host platform.

/// `posixpath.normpath`.
pub fn normpath(path: &str) -> String {
    if path.is_empty() {
        return String::from(".");
    }
    let initial_slashes = if path.starts_with("//") && !path.starts_with("///") {
        2
    } else if path.starts_with('/') {
        1
    } else {
        0
    };
    let mut comps: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp != ".." || (initial_slashes == 0 && comps.is_empty()) || comps.last().is_some_and(|last| *last == "..")
        {
            comps.push(comp);
        } else if !comps.is_empty() {
            comps.pop();
        }
    }
    let mut out = String::with_capacity(path.len());
    if initial_slashes > 0 {
        for _ in 0..initial_slashes {
            out.push('/');
        }
    }
    out.push_str(&comps.join("/"));
    if out.is_empty() { String::from(".") } else { out }
}

/// `posixpath.join`.
pub fn join(base: &str, relative: &str) -> String {
    if relative.starts_with('/') {
        return relative.to_string();
    }
    if base.is_empty() {
        return relative.to_string();
    }
    let mut out = String::with_capacity(base.len() + 1 + relative.len());
    out.push_str(base);
    if !base.ends_with('/') {
        out.push('/');
    }
    out.push_str(relative);
    out
}

/// `posixpath.split`.
pub fn split(path: &str) -> (&str, &str) {
    let index = match path.rfind('/') {
        Some(index) => index + 1,
        None => 0,
    };
    let (mut head, tail) = path.split_at(index);
    if !head.is_empty() && head.chars().any(|c| c != '/') {
        head = head.trim_end_matches('/');
    }
    (head, tail)
}

/// `posixpath.dirname`.
pub fn dirname(path: &str) -> &str {
    split(path).0
}

/// `posixpath.basename`.
pub fn basename(path: &str) -> &str {
    split(path).1
}

/// `posixpath.splitext`: returns `(root, extension)` where the extension keeps
/// its leading dot. Leading dots do not start an extension.
pub fn splitext(path: &str) -> (&str, &str) {
    let bytes = path.as_bytes();
    let sep_index = path.rfind('/').map(|index| index + 1).unwrap_or(0);
    let dot_index = match path.rfind('.') {
        Some(index) if index >= sep_index => index,
        _ => return (path, ""),
    };
    if dot_index == sep_index {
        return (path, "");
    }
    // Skip all leading dots in the final component.
    let mut filename_index = sep_index;
    while filename_index < dot_index {
        if bytes[filename_index] != b'.' {
            return (&path[..dot_index], &path[dot_index..]);
        }
        filename_index += 1;
    }
    (path, "")
}

/// `hamcrest`-free helper: suffix of a path after the final dot, with the
/// dotted-directory guard used by the script import code.
pub fn path_suffix(path: &str) -> &str {
    let dot = path.rfind('.');
    let slash = path.rfind('/');
    let dot = match dot {
        Some(dot) => dot,
        None => return "",
    };
    let slash = slash.map(|s| s as isize).unwrap_or(-1);
    if (dot as isize) <= slash + 1 {
        return "";
    }
    if path[slash.max(0) as usize + 1..].starts_with('.') {
        splitext(path).1
    } else {
        &path[dot..]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normpath_matches_posixpath() {
        assert_eq!(normpath(""), ".");
        assert_eq!(normpath("."), ".");
        assert_eq!(normpath("./a//b/../c/"), "a/c");
        assert_eq!(normpath("/a/b/../../c"), "/c");
        assert_eq!(normpath("../a"), "../a");
        assert_eq!(normpath("/../a"), "/a");
        assert_eq!(normpath("//a"), "//a");
        assert_eq!(normpath("///a"), "/a");
    }

    #[test]
    fn join_and_split() {
        assert_eq!(join("a", "b"), "a/b");
        assert_eq!(join("/", "b"), "/b");
        assert_eq!(join("", "b"), "b");
        assert_eq!(join("a/", "b"), "a/b");
        assert_eq!(join("//", "b"), "//b");
        assert_eq!(join("a", "/b"), "/b");
        assert_eq!(join("a", ""), "a/");
        assert_eq!(split("a/b"), ("a", "b"));
        assert_eq!(split("/a"), ("/", "a"));
        assert_eq!(split("a"), ("", "a"));
        assert_eq!(split("a/b/"), ("a/b", ""));
        assert_eq!(dirname("a/b"), "a");
        assert_eq!(basename("a/b"), "b");
    }

    #[test]
    fn splitext_and_suffix() {
        assert_eq!(splitext("a.ts"), ("a", ".ts"));
        assert_eq!(splitext("a.tar.gz"), ("a.tar", ".gz"));
        assert_eq!(splitext(".bashrc"), (".bashrc", ""));
        assert_eq!(splitext("dir.d/a"), ("dir.d/a", ""));
        assert_eq!(splitext("a."), ("a", "."));
        assert_eq!(path_suffix("a/b.ts"), ".ts");
        assert_eq!(path_suffix("a.b/c"), "");
        assert_eq!(path_suffix("a/.b.ts"), ".ts");
        assert_eq!(path_suffix("noext"), "");
    }
}
