use std::cell::RefCell;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::paths::realpath;

use super::consts::{GIT_ENTRY, GIT_TIMEOUT_SECONDS, UNCHANGED_LINE_COUNTS};
use super::listing::native_ls_files;

fn read_all(mut source: impl Read) -> Vec<u8> {
    let mut buffer = Vec::new();
    let _ = source.read_to_end(&mut buffer);
    buffer
}

fn abandon(mut child: Child, reader: std::thread::JoinHandle<Vec<u8>>) -> Option<String> {
    let _ = child.kill();
    let _ = child.wait();
    let _ = reader.join();
    None
}

fn await_git(mut child: Child, reader: std::thread::JoinHandle<Vec<u8>>) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(GIT_TIMEOUT_SECONDS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => return abandon(child, reader),
        }
        if Instant::now() >= deadline {
            return abandon(child, reader);
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    let output = reader.join().ok()?;
    status.success().then(|| String::from_utf8_lossy(&output).into_owned())
}

pub fn git_output(directory: &Path, arguments: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().ok()?;
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || read_all(stdout));
    await_git(child, reader)
}

pub fn repository_root(directory: &Path) -> Option<PathBuf> {
    let resolved = PathBuf::from(realpath(&directory.to_string_lossy()));
    let anchor = if resolved.is_dir() {
        resolved
    } else {
        resolved.parent()?.to_path_buf()
    };
    anchor
        .ancestors()
        .find(|folder| folder.join(GIT_ENTRY).exists())
        .map(Path::to_path_buf)
}

pub fn content_edited(entry: &str) -> bool {
    let mut fields = entry.splitn(3, '\t');
    match (fields.next(), fields.next()) {
        (Some(added), Some(deleted)) => (added, deleted) != UNCHANGED_LINE_COUNTS,
        _ => false,
    }
}

pub(crate) fn spawned_ls_files(directory: &Path, options: &[&str], paths: &[String]) -> Option<Vec<String>> {
    let mut arguments: Vec<&str> = vec!["ls-files"];
    arguments.extend(options);
    arguments.push("-z");
    if !paths.is_empty() {
        arguments.push("--");
        arguments.extend(paths.iter().map(String::as_str));
    }
    git_output(directory, &arguments).map(|output| {
        output
            .split('\0')
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    })
}

type LsFilesKey = (PathBuf, Vec<String>, Vec<String>);

thread_local! {
    static LS_FILES_CACHE: RefCell<Option<FxHashMap<LsFilesKey, Option<Vec<String>>>>> =
        const { RefCell::new(None) };
}

pub struct LsFilesCacheGuard {
    previous: Option<FxHashMap<LsFilesKey, Option<Vec<String>>>>,
}

impl Drop for LsFilesCacheGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        LS_FILES_CACHE.with(|cell| *cell.borrow_mut() = previous);
    }
}

pub fn cache_ls_files() -> LsFilesCacheGuard {
    let previous = LS_FILES_CACHE.with(|cell| cell.borrow_mut().replace(FxHashMap::default()));
    LsFilesCacheGuard { previous }
}

fn cache_key(directory: &Path, options: &[&str], paths: &[String]) -> Option<LsFilesKey> {
    let active = LS_FILES_CACHE.with(|cell| cell.borrow().is_some());
    active.then(|| {
        (
            PathBuf::from(realpath(&directory.to_string_lossy())),
            options.iter().map(|option| (*option).to_string()).collect(),
            paths.to_vec(),
        )
    })
}

fn cached_listing(key: &LsFilesKey) -> Option<Option<Vec<String>>> {
    LS_FILES_CACHE.with(|cell| cell.borrow().as_ref().and_then(|cache| cache.get(key).cloned()))
}

fn store_listing(key: LsFilesKey, result: &Option<Vec<String>>) {
    LS_FILES_CACHE.with(|cell| {
        if let Some(cache) = cell.borrow_mut().as_mut() {
            cache.insert(key, result.clone());
        }
    });
}

pub(crate) fn ls_files_cached(directory: &Path, options: &[&str], paths: &[String]) -> Option<Vec<String>> {
    let key = cache_key(directory, options, paths);
    if let Some(cached) = key.as_ref().and_then(cached_listing) {
        return cached;
    }
    let result = native_ls_files(directory, options, paths).or_else(|| spawned_ls_files(directory, options, paths));
    if let Some(key) = key {
        store_listing(key, &result);
    }
    result
}

pub fn ls_files(directory: &Path, options: &[&str]) -> Option<Vec<String>> {
    ls_files_cached(directory, options, &[])
}

pub fn ls_files_with_paths(directory: &Path, options: &[&str], paths: &[String]) -> Option<Vec<String>> {
    ls_files_cached(directory, options, paths)
}

pub fn tracked_files(directory: &Path) -> Option<FxHashSet<String>> {
    ls_files(directory, &["--cached"]).map(|names| names.into_iter().collect())
}
