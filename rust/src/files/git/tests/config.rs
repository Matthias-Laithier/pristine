use std::path::PathBuf;

use crate::files::discovery::{discover_files, expand};
use crate::files::git::{UNIGNORED_FILES, ls_files};
use crate::files::test_support::{TempDir, git};

fn write_external_excludes_config(external: &TempDir, config_name: &str, ignore_name: &str, pattern: &str) -> PathBuf {
    let ignore_path = external.path().join(ignore_name);
    external.write(ignore_name, pattern);
    external.write(
        config_name,
        &format!("[core]\n\texcludesFile = {}\n", ignore_path.display()),
    );
    external.path().join(config_name)
}

#[test]
fn listing_and_discovery_respect_core_ignorecase_true() {
    let Some(temp) = TempDir::repository("git-ignorecase") else {
        return;
    };
    assert!(git(temp.path(), &["config", "core.ignorecase", "true"]));
    temp.write(".gitignore", "*.LOG\nBuild/\nSub/Secret.PY\n");
    for name in ["app.py", "debug.log", "build/out.py", "sub/secret.py", "sub/keep.py"] {
        temp.write(name, "value = 1\n");
    }
    assert!(git(temp.path(), &["add", "app.py"]));

    let listed = ls_files(temp.path(), UNIGNORED_FILES.as_slice()).expect("ls_files");
    assert_eq!(
        listed,
        vec![
            ".gitignore".to_string(),
            "sub/keep.py".to_string(),
            "app.py".to_string(),
        ]
    );

    let discovered = discover_files(&[temp.path().to_path_buf()], &[]);
    assert!(discovered.iter().any(|path| path.ends_with("app.py")));
    assert!(discovered.iter().any(|path| path.ends_with("sub/keep.py")));
    for ignored in ["debug.log", "build/out.py", "sub/secret.py"] {
        assert!(!discovered.iter().any(|path| path.ends_with(ignored)), "{ignored}");
    }
}

#[test]
fn listing_and_discovery_respect_relative_core_excludesfile_from_subdir() {
    let Some(temp) = TempDir::repository("git-relative-excludes") else {
        return;
    };
    temp.write("custom-ignore", "*.secret\n!keep.secret\n");
    assert!(git(temp.path(), &["config", "core.excludesFile", "custom-ignore"]));
    for name in ["sub/app.py", "sub/hidden.secret", "sub/keep.secret"] {
        temp.write(name, "value = 1\n");
    }

    let sub = temp.path().join("sub");
    let listed = ls_files(&sub, UNIGNORED_FILES.as_slice()).expect("subdir ls_files");
    assert_eq!(listed, vec!["app.py".to_string(), "keep.secret".to_string()]);

    let expanded = expand(&sub);
    assert_eq!(expanded, vec![sub.join("app.py"), sub.join("keep.secret")]);

    let discovered = discover_files(&[sub], &[]);
    assert!(discovered.iter().any(|path| path.ends_with("sub/app.py")));
    assert!(discovered.iter().any(|path| path.ends_with("sub/keep.secret")));
    assert!(!discovered.iter().any(|path| path.ends_with("sub/hidden.secret")));
}

#[test]
fn listing_and_discovery_respect_include_path() {
    let Some(temp) = TempDir::repository("git-include-path") else {
        return;
    };
    let external = TempDir::new("git-include-path-ext");
    let included = write_external_excludes_config(&external, "included.gitconfig", "inc-ignore", "*.included\n");
    assert!(git(
        temp.path(),
        &["config", "include.path", included.to_str().unwrap()]
    ));
    for name in ["app.py", "drop.included", "keep.py"] {
        temp.write(name, "value = 1\n");
    }

    let listed = ls_files(temp.path(), UNIGNORED_FILES.as_slice()).expect("include.path ls_files");
    assert_eq!(listed, vec!["app.py".to_string(), "keep.py".to_string()]);

    let discovered = discover_files(&[temp.path().to_path_buf()], &[]);
    assert!(discovered.iter().any(|path| path.ends_with("app.py")));
    assert!(discovered.iter().any(|path| path.ends_with("keep.py")));
    assert!(!discovered.iter().any(|path| path.ends_with("drop.included")));
}

#[test]
fn listing_and_discovery_respect_include_if_gitdir() {
    let Some(temp) = TempDir::repository("git-include-if") else {
        return;
    };
    let external = TempDir::new("git-include-if-ext");
    let conditional = write_external_excludes_config(&external, "cond.gitconfig", "cond-ignore", "*.conditional\n");
    let condition = format!("includeIf.gitdir:{}/.path", temp.path().display());
    assert!(git(temp.path(), &["config", &condition, conditional.to_str().unwrap()]));
    for name in ["app.py", "drop.conditional"] {
        temp.write(name, "value = 1\n");
    }

    let listed = ls_files(temp.path(), UNIGNORED_FILES.as_slice()).expect("includeIf ls_files");
    assert_eq!(listed, vec!["app.py".to_string()]);

    let discovered = discover_files(&[temp.path().to_path_buf()], &[]);
    assert!(discovered.iter().any(|path| path.ends_with("app.py")));
    assert!(!discovered.iter().any(|path| path.ends_with("drop.conditional")));
}
