use std::cell::RefCell;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustc_hash::{FxHashMap, FxHashSet};

use crate::files::paths::realpath;

use super::consts::{GIT_ENTRY, GIT_TIMEOUT_SECONDS, UNCHANGED_LINE_COUNTS};

fn read_all(mut source: impl Read) -> Vec<u8> {
    let mut buffer = Vec::new();
    let _ = source.read_to_end(&mut buffer);
    buffer
}

fn decode_utf8(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

fn abandon(mut child: Child, reader: std::thread::JoinHandle<()>) -> Option<String> {
    let _ = child.kill();
    let _ = child.wait();
    let _ = reader.join();
    None
}

fn wait_status(child: &mut Child, deadline: Instant) -> Option<ExitStatus> {
    let mut spins = 0u8;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {}
            Err(_) => return None,
        }
        if Instant::now() >= deadline {
            return None;
        }
        if spins < 32 {
            spins += 1;
            std::thread::yield_now();
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn await_git(mut child: Child, reader: std::thread::JoinHandle<()>, output_rx: Receiver<Vec<u8>>) -> Option<String> {
    let timeout = Duration::from_secs(GIT_TIMEOUT_SECONDS);
    let deadline = Instant::now() + timeout;
    let Ok(output) = output_rx.recv_timeout(timeout) else {
        return abandon(child, reader);
    };
    let Some(status) = wait_status(&mut child, deadline) else {
        return abandon(child, reader);
    };
    let _ = reader.join();
    status.success().then(|| decode_utf8(output))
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
    let (tx, rx) = mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        let _ = tx.send(read_all(stdout));
    });
    await_git(child, reader, rx)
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
pub(crate) type SharedLsFilesCache = Arc<Mutex<FxHashMap<LsFilesKey, Option<Arc<Vec<String>>>>>>;

thread_local! {
    static LS_FILES_CACHE: RefCell<Option<SharedLsFilesCache>> = const { RefCell::new(None) };
}

pub struct LsFilesCacheGuard {
    previous: Option<SharedLsFilesCache>,
}

impl Drop for LsFilesCacheGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        LS_FILES_CACHE.with(|cell| *cell.borrow_mut() = previous);
    }
}

pub fn cache_ls_files() -> LsFilesCacheGuard {
    let shared = Arc::new(Mutex::new(FxHashMap::default()));
    attach_ls_files_cache(Some(shared))
}

pub(crate) fn current_ls_files_cache() -> Option<SharedLsFilesCache> {
    LS_FILES_CACHE.with(|cell| cell.borrow().clone())
}

pub(crate) fn attach_ls_files_cache(cache: Option<SharedLsFilesCache>) -> LsFilesCacheGuard {
    let previous = LS_FILES_CACHE.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), cache));
    LsFilesCacheGuard { previous }
}

fn cache_key(directory: &Path, options: &[&str], paths: &[String]) -> Option<(SharedLsFilesCache, LsFilesKey)> {
    let cache = current_ls_files_cache()?;
    let key = (
        PathBuf::from(realpath(&directory.to_string_lossy())),
        options.iter().map(|option| (*option).to_string()).collect(),
        paths.to_vec(),
    );
    Some((cache, key))
}

pub(crate) fn ls_files_cached_arc(directory: &Path, options: &[&str], paths: &[String]) -> Option<Arc<Vec<String>>> {
    let active = cache_key(directory, options, paths);
    if let Some((cache, key)) = active.as_ref() {
        let guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cached) = guard.get(key) {
            return cached.clone();
        }
    }
    let result = spawned_ls_files(directory, options, paths).map(Arc::new);
    if let Some((cache, key)) = active {
        cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, result.clone());
    }
    result
}

pub(crate) fn ls_files_cached(directory: &Path, options: &[&str], paths: &[String]) -> Option<Vec<String>> {
    ls_files_cached_arc(directory, options, paths).map(|names| (*names).clone())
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
