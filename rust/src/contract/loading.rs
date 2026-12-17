use std::collections::VecDeque;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use globset::GlobBuilder;
use rustc_hash::FxHashMap;
use toml::Value;

use super::schema::{Contract, ContractError, parse_contract};

pub const CONTRACT_FILE: &str = "pristine.toml";
pub const PYPROJECT_FILE: &str = "pyproject.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FileStamp {
    device: u64,
    inode: u64,
    size: u64,
    modified_ns: i128,
    changed_ns: i128,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ContractCacheKey {
    file_path: String,
    current: String,
    root_dir: String,
    is_pyproject: bool,
    stamp: FileStamp,
}

#[derive(Default)]
struct ContractCache {
    entries: FxHashMap<ContractCacheKey, Option<Contract>>,
    lru: VecDeque<ContractCacheKey>,
}

fn lock_cache<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn absolute_lexical(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        env::current_dir().unwrap_or_else(|_| PathBuf::from(".")).join(path)
    };
    let mut cleaned = PathBuf::new();
    for component in absolute.components() {
        use std::path::Component;
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                cleaned.pop();
            }
            other => cleaned.push(other.as_os_str()),
        }
    }
    cleaned
}

fn realpath(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| absolute_lexical(path))
}

fn relative_to(resolved: &str, current: &str) -> String {
    if resolved == current {
        return ".".to_string();
    }
    let prefix = format!("{}/", current.trim_end_matches('/'));
    resolved.strip_prefix(&prefix).unwrap_or(resolved).to_string()
}

fn repository_root(directory: &Path) -> Option<PathBuf> {
    let resolved = realpath(directory);
    let anchor = if resolved.is_dir() {
        resolved
    } else {
        resolved.parent()?.to_path_buf()
    };
    anchor
        .ancestors()
        .find(|folder| folder.join(".git").exists())
        .map(Path::to_path_buf)
}

fn search_directories(start: &Path) -> Vec<PathBuf> {
    let resolved = realpath(start);
    let directory = if resolved.is_dir() {
        resolved
    } else {
        resolved.parent().unwrap_or(&resolved).to_path_buf()
    };
    let git_root = repository_root(&directory);
    let mut directories = Vec::new();
    for candidate in directory.ancestors() {
        directories.push(candidate.to_path_buf());
        if git_root.as_deref() == Some(candidate) {
            break;
        }
    }
    directories
}

#[cfg(unix)]
fn file_stamp(file: &Path) -> Option<FileStamp> {
    use std::os::unix::fs::MetadataExt as _;

    let metadata = fs::metadata(file).ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some(FileStamp {
        device: metadata.dev(),
        inode: metadata.ino(),
        size: metadata.size(),
        modified_ns: i128::from(metadata.mtime()) * 1_000_000_000 + i128::from(metadata.mtime_nsec()),
        changed_ns: i128::from(metadata.ctime()) * 1_000_000_000 + i128::from(metadata.ctime_nsec()),
    })
}

#[cfg(not(unix))]
fn file_stamp(file: &Path) -> Option<FileStamp> {
    let metadata = fs::metadata(file).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let modified_ns = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    let modified_ns = i128::try_from(modified_ns).unwrap_or(i128::MAX);
    Some(FileStamp {
        device: 0,
        inode: 0,
        size: metadata.len(),
        modified_ns,
        changed_ns: modified_ns,
    })
}

fn io_error_text(error: &std::io::Error) -> String {
    let rendered = error.to_string();
    rendered
        .rfind(" (os error ")
        .map_or(rendered.as_str(), |index| &rendered[..index])
        .to_string()
}

fn utf8_error_text(bytes: &[u8], error: std::str::Utf8Error) -> String {
    let position = error.valid_up_to();
    let byte = bytes.get(position).copied().unwrap_or(0);
    let reason = if error.error_len().is_none() {
        "unexpected end of data"
    } else if matches!(byte, 0x80..=0xc1 | 0xf5..=0xff) {
        "invalid start byte"
    } else {
        "invalid continuation byte"
    };
    format!("'utf-8' codec can't decode byte 0x{byte:02x} in position {position}: {reason}")
}

fn read_toml(file: &Path, shown: &str) -> Result<toml::Table, ContractError> {
    let bytes = fs::read(file)
        .map_err(|error| ContractError::new(shown, format!("could not read {shown}: {}", io_error_text(&error))))?;
    let text = std::str::from_utf8(&bytes).map_err(|error| {
        ContractError::new(
            shown,
            format!("invalid UTF-8 in {shown}: {}", utf8_error_text(&bytes, error)),
        )
    })?;
    let document = text
        .parse::<Value>()
        .map_err(|error| ContractError::new(shown, format!("invalid TOML in {shown}: {error}")))?;
    Ok(document.as_table().expect("TOML documents are tables").clone())
}

fn cached_contract(
    file: &Path,
    current: &str,
    root_dir: &str,
    is_pyproject: bool,
    stamp: FileStamp,
) -> Result<Option<Contract>, ContractError> {
    static CACHE: OnceLock<Mutex<ContractCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(ContractCache::default()));
    let key = ContractCacheKey {
        file_path: path_text(file),
        current: current.to_string(),
        root_dir: root_dir.to_string(),
        is_pyproject,
        stamp,
    };
    let mut cache_guard = lock_cache(cache);
    if let Some(contract) = cache_guard.entries.get(&key).cloned() {
        cache_guard.lru.retain(|candidate| candidate != &key);
        cache_guard.lru.push_back(key);
        return Ok(contract);
    }
    drop(cache_guard);

    let shown = relative_to(&path_text(&realpath(file)), current);
    let result = (|| {
        let document = read_toml(file, &shown)?;
        if !is_pyproject {
            return parse_contract(&document, &shown, Some(root_dir)).map(Some);
        }
        let Some(tool) = document.get("tool").and_then(Value::as_table) else {
            return Ok(None);
        };
        let Some(section) = tool.get("pristine") else {
            return Ok(None);
        };
        let Some(section) = section.as_table() else {
            return Err(ContractError::new(shown, "[tool.pristine] must be a TOML table"));
        };
        parse_contract(section, &shown, Some(root_dir)).map(Some)
    })();
    if let Ok(contract) = &result {
        let mut cache_guard = lock_cache(cache);
        cache_guard.lru.retain(|candidate| candidate != &key);
        if cache_guard.entries.len() >= 256
            && let Some(oldest) = cache_guard.lru.pop_front()
        {
            cache_guard.entries.remove(&oldest);
        }
        cache_guard.entries.insert(key.clone(), contract.clone());
        cache_guard.lru.push_back(key);
    }
    result
}

fn contract_in_directory(directory: &Path, current: &str) -> Result<Option<Contract>, ContractError> {
    let root_dir = path_text(directory);
    let dedicated = directory.join(CONTRACT_FILE);
    let pyproject = directory.join(PYPROJECT_FILE);
    let (file, is_pyproject, stamp) = if let Some(stamp) = file_stamp(&dedicated) {
        (dedicated, false, stamp)
    } else if let Some(stamp) = file_stamp(&pyproject) {
        (pyproject, true, stamp)
    } else {
        return Ok(None);
    };
    cached_contract(&file, current, &root_dir, is_pyproject, stamp)
}

pub fn load_contract(start: Option<&Path>) -> Result<Contract, ContractError> {
    let current = path_text(&env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let start = start.unwrap_or_else(|| Path::new("."));
    for directory in search_directories(start) {
        if let Some(contract) = contract_in_directory(&directory, &current)? {
            return Ok(contract);
        }
    }
    Ok(Contract::default())
}

pub fn contract_relative(path: &str, root_dir: Option<&str>) -> String {
    let Some(root_dir) = root_dir else {
        return path.to_string();
    };
    relative_to(&path_text(&realpath(Path::new(path))), root_dir)
}

fn translate_glob(pattern: &str) -> String {
    let characters: Vec<char> = pattern.chars().collect();
    let mut translated = String::with_capacity(pattern.len());
    let mut index = 0;
    while index < characters.len() {
        match characters[index] {
            '\\' => translated.push_str("\\\\"),
            '{' | '}' | ']' => {
                translated.push('\\');
                translated.push(characters[index]);
            }
            '[' => {
                let mut end = index + 1;
                if characters.get(end) == Some(&'!') {
                    end += 1;
                }
                if characters.get(end) == Some(&']') {
                    end += 1;
                }
                while end < characters.len() && characters[end] != ']' {
                    end += 1;
                }
                if end == characters.len() {
                    translated.push_str("\\[");
                    index += 1;
                    continue;
                }
                translated.push('[');
                for (offset, character) in characters[index + 1..end].iter().enumerate() {
                    if *character == '\\'
                        || *character == '&'
                        || *character == '~'
                        || *character == '|'
                        || (offset == 0 && matches!(*character, '^' | '['))
                    {
                        translated.push('\\');
                    }
                    translated.push(*character);
                }
                translated.push(']');
                index = end;
            }
            character => translated.push(character),
        }
        index += 1;
    }
    translated
}

fn compile_glob(pattern: &str) -> Option<globset::GlobMatcher> {
    GlobBuilder::new(&translate_glob(pattern))
        .literal_separator(true)
        .backslash_escape(true)
        .build()
        .ok()
        .map(|glob| glob.compile_matcher())
}

fn normalize_candidate(path: &str) -> String {
    let prefix = if path.starts_with("//") && !path.starts_with("///") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() {
        return prefix.to_string();
    }
    format!("{prefix}{}", parts.join("/"))
}

fn matches_glob_uncached(path: &str, pattern: &str) -> bool {
    let cleaned = pattern.trim_end_matches('/');
    if cleaned.is_empty() {
        return false;
    }
    let candidate = normalize_candidate(path);
    let normalized_pattern = normalize_candidate(cleaned);
    if normalized_pattern.is_empty() {
        return true;
    }
    if candidate.is_empty() || candidate == "/" || candidate == "//" {
        if candidate.is_empty() && normalized_pattern.starts_with('/') {
            return false;
        }
        if candidate == "/" && normalized_pattern.starts_with("//") {
            return false;
        }
        return normalized_pattern
            .split('/')
            .filter(|part| !part.is_empty())
            .all(|part| part == "**");
    }
    compile_glob(&normalized_pattern).is_some_and(|matcher| matcher.is_match(&candidate))
        || compile_glob(&format!("{normalized_pattern}/**")).is_some_and(|matcher| matcher.is_match(&candidate))
}

pub fn matches_glob(path: &str, pattern: &str) -> bool {
    static CACHE: OnceLock<Mutex<FxHashMap<(String, String), bool>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(FxHashMap::default()));
    let key = (path.to_string(), pattern.to_string());
    if let Some(result) = lock_cache(cache).get(&key).copied() {
        return result;
    }
    let result = matches_glob_uncached(path, pattern);
    let mut cache = lock_cache(cache);
    if cache.len() >= 4096 {
        cache.clear();
    }
    cache.insert(key, result);
    result
}

fn cwd_exclude_patterns_at(patterns: &[String], root_dir: Option<&str>, cwd: &str) -> Vec<String> {
    let Some(root_dir) = root_dir else {
        return patterns.to_vec();
    };
    if patterns.is_empty() {
        return Vec::new();
    }
    if cwd == root_dir {
        return patterns.to_vec();
    }
    let normalized_root = root_dir.trim_end_matches('/');
    let root_prefix = format!("{normalized_root}/");
    if cwd.starts_with(&root_prefix) {
        let prefix = format!("{}/", &cwd[root_prefix.len()..]);
        let adjusted = patterns
            .iter()
            .filter_map(|pattern| pattern.strip_prefix(&prefix).map(str::to_string))
            .collect::<Vec<_>>();
        return patterns.iter().cloned().chain(adjusted).collect();
    }
    let rel_root = relative_to(root_dir, cwd);
    let rel_root = rel_root.trim_end_matches('/');
    patterns
        .iter()
        .filter_map(|pattern| {
            let cleaned = pattern.trim_start_matches('/');
            (!cleaned.is_empty()).then(|| format!("{rel_root}/{cleaned}"))
        })
        .collect()
}

pub fn cwd_exclude_patterns(patterns: &[String], root_dir: Option<&str>) -> Vec<String> {
    let cwd = realpath(&env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    cwd_exclude_patterns_at(patterns, root_dir, &path_text(&cwd))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let sequence = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let path = env::temp_dir().join(format!("pristine-contract-test-{}-{sequence}", std::process::id()));
            if path.exists() {
                fs::remove_dir_all(&path).expect("clear stale test directory");
            }
            fs::create_dir_all(path.join(".git")).expect("create test repository");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn write(&self, relative: &str, contents: &str) {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().expect("file parent")).expect("create parent");
            fs::write(path, contents).expect("write fixture");
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    #[test]
    fn loads_dedicated_contract_from_parent_directory() {
        let temp = TestDir::new();
        temp.write("pristine.toml", "layers = [\"api\", \"domain\"]\n");
        temp.write("src/nested/module.py", "VALUE = 1\n");
        let contract = load_contract(Some(&temp.path().join("src/nested/module.py"))).expect("load contract");
        assert_eq!(contract.layers, strings(&["api", "domain"]));
        assert_eq!(
            contract.root_dir.as_deref(),
            Some(path_text(&realpath(temp.path())).as_str())
        );
        assert!(contract.source_path.expect("source").ends_with("pristine.toml"));
    }

    #[test]
    fn dedicated_contract_wins_over_pyproject() {
        let temp = TestDir::new();
        temp.write("pristine.toml", "layers = [\"dedicated\"]\n");
        temp.write("pyproject.toml", "[tool.pristine]\nlayers = [\"pyproject\"]\n");
        let contract = load_contract(Some(temp.path())).expect("load contract");
        assert_eq!(contract.layers, strings(&["dedicated"]));
    }

    #[test]
    fn cached_contracts_are_invalidated_by_file_stamps() {
        let temp = TestDir::new();
        temp.write(CONTRACT_FILE, "layers = [\"old\"]\n");
        assert_eq!(
            load_contract(Some(temp.path())).expect("initial contract").layers,
            strings(&["old"])
        );
        temp.write(CONTRACT_FILE, "layers = [\"new\", \"extended\"]\n");
        assert_eq!(
            load_contract(Some(temp.path())).expect("updated contract").layers,
            strings(&["new", "extended"])
        );
    }

    #[test]
    fn loads_tool_pristine_from_pyproject() {
        let temp = TestDir::new();
        temp.write(
            "pyproject.toml",
            "[tool.pristine]\nlayers = [\"api\"]\n[[tool.pristine.boundaries]]\nfrom = \"domain/**\"\nforbid = [\"api/**\"]\n",
        );
        let contract = load_contract(Some(temp.path())).expect("load contract");
        assert_eq!(contract.layers, strings(&["api"]));
        assert_eq!(contract.boundaries.len(), 1);
        assert_eq!(contract.boundaries[0].source, "domain/**");
    }

    #[test]
    fn pyproject_without_tool_pristine_is_not_a_contract() {
        let temp = TestDir::new();
        temp.write("pyproject.toml", "[project]\nname = \"demo\"\n");
        let contract = load_contract(Some(temp.path())).expect("load contract");
        assert_eq!(contract, Contract::default());
    }

    #[test]
    fn rejects_non_table_tool_pristine() {
        let temp = TestDir::new();
        temp.write("pyproject.toml", "[tool]\npristine = 1\n");
        let error = load_contract(Some(temp.path())).expect_err("invalid tool.pristine");
        assert_eq!(error.message, "[tool.pristine] must be a TOML table");
    }

    #[test]
    fn reports_invalid_utf8_and_invalid_toml() {
        let temp = TestDir::new();
        fs::write(temp.path().join(CONTRACT_FILE), b"\xff\xfe\x00invalid").expect("write invalid UTF-8");
        let error = load_contract(Some(temp.path())).expect_err("invalid UTF-8");
        assert!(error.message.contains("invalid UTF-8 in"));
        assert!(error.message.contains("0xff in position 0: invalid start byte"));

        temp.write(CONTRACT_FILE, "layers = [\n");
        let error = load_contract(Some(temp.path())).expect_err("invalid TOML");
        assert!(error.message.starts_with("invalid TOML in"));
    }

    #[test]
    fn propagates_schema_errors() {
        let temp = TestDir::new();
        temp.write(CONTRACT_FILE, "exclude = 123\n");
        let error = load_contract(Some(temp.path())).expect_err("invalid contract");
        assert_eq!(
            error.message,
            "pristine contract.exclude must be a list of non-empty strings"
        );
    }

    #[test]
    fn search_stops_at_git_root() {
        let temp = TestDir::new();
        temp.write(CONTRACT_FILE, "layers = [\"outer\"]\n");
        fs::create_dir_all(temp.path().join("repo/.git")).expect("create git root");
        fs::create_dir_all(temp.path().join("repo/src")).expect("create source directory");
        let contract = load_contract(Some(&temp.path().join("repo/src"))).expect("load contract");
        assert_eq!(contract, Contract::default());
    }

    #[test]
    fn glob_matching_includes_descendants_and_respects_separators() {
        assert!(matches_glob("a/b.py", "a/*.py"));
        assert!(!matches_glob("a/b.py", "*.py"));
        assert!(matches_glob("a/b.py", "**/*.py"));
        assert!(matches_glob("generated/x.py", "generated"));
        assert!(matches_glob("generated/x.py", "generated/**"));
        assert!(!matches_glob("a/generated/x.py", "generated/**"));
        assert!(matches_glob("src/features/auth/x.py", "src/features/*"));
        assert!(matches_glob("foo/bar/baz", "foo/*"));
        assert!(matches_glob("a.py", "**/*.py"));
        assert!(matches_glob("a/c", "a/**/c"));
        assert!(matches_glob("foo/x/bar", "foo/**/bar"));
        assert!(matches_glob("a/b", "a/[!a]"));
        assert!(!matches_glob("a/b", "a\\/b"));
        assert!(matches_glob("a\\b", "a\\b"));
        assert!(!matches_glob("a/b", "a["));
        assert!(matches_glob("a/[", "a/["));
        assert!(matches_glob("a/[]", "a/[]"));
        assert!(matches_glob("a/{b}", "a/{b}"));
        assert!(matches_glob("a/x[", "a/*["));
        assert!(!matches_glob("a/b", "a/{b}"));
        assert!(matches_glob("a/b/", "a/b"));
        assert!(matches_glob("a//b", "a/b"));
        assert!(matches_glob("a/./b", "a/b"));
        assert!(matches_glob("./a", "a"));
        assert!(!matches_glob("", "*"));
        assert!(matches_glob("", "**"));
        assert!(!matches_glob("", "**/*"));
        assert!(!matches_glob(".", "*"));
        assert!(!matches_glob("/", "/*"));
        assert!(matches_glob("//a", "//a"));
        assert!(!matches_glob("//a", "/a"));
        assert!(matches_glob("///a", "/a"));
        assert!(matches_glob("a/b", "a//b"));
        assert!(matches_glob("a/b", "a/./b"));
        assert!(matches_glob("a", "./a"));
        assert!(matches_glob("a/b", "."));
        assert!(!matches_glob("anything", "/"));
        assert!(!matches_glob("anything", ""));
    }

    #[test]
    fn adjusts_excludes_for_cwd_inside_and_outside_root() {
        let patterns = strings(&["generated/**", "src/generated/**", "/absolute/**"]);
        assert_eq!(cwd_exclude_patterns_at(&patterns, Some("/repo"), "/repo"), patterns);
        assert_eq!(
            cwd_exclude_patterns_at(&strings(&["src/generated/**", "other/**"]), Some("/repo"), "/repo/src"),
            strings(&["src/generated/**", "other/**", "generated/**"])
        );
        assert_eq!(
            cwd_exclude_patterns_at(&strings(&["generated/**"]), Some("/repo/app"), "/repo"),
            strings(&["app/generated/**"])
        );
        assert_eq!(
            cwd_exclude_patterns_at(&strings(&["/generated/**", "///"]), Some("/repo/app"), "/other"),
            strings(&["/repo/app/generated/**"])
        );
        assert_eq!(cwd_exclude_patterns_at(&patterns, None, "/ anywhere "), patterns);
    }

    #[test]
    fn contract_relative_uses_the_contract_root() {
        let temp = TestDir::new();
        temp.write("src/app.py", "VALUE = 1\n");
        let file = temp.path().join("src/app.py");
        assert_eq!(
            contract_relative(&path_text(&file), Some(&path_text(&realpath(temp.path())))),
            "src/app.py"
        );
        assert_eq!(contract_relative("src/app.py", None), "src/app.py");
    }
}
