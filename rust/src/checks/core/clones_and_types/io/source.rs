use std::fs::File;
use std::io::Read;
use std::sync::{Arc, OnceLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use rustc_hash::FxHashMap;

use crate::files::classification::is_generated;
use crate::imports::edges::cwd_realpath;
use crate::imports::paths::{join, normpath};
use crate::imports::repository::graph::current_session;

pub const GENERATED_HEADER_BYTES: usize = 8192;
pub const RUST_SUFFIX: &str = ".rs";
const SESSION_CACHE_LIMIT: usize = 8192;

static TEXT_CACHE: OnceLock<RwLock<SessionTextCache>> = OnceLock::new();

struct SessionTextCache {
    session: usize,
    cwd: String,
    entries: FxHashMap<String, Option<Arc<str>>>,
}

fn cache_lock() -> &'static RwLock<SessionTextCache> {
    TEXT_CACHE.get_or_init(|| {
        RwLock::new(SessionTextCache {
            session: 0,
            cwd: String::new(),
            entries: FxHashMap::default(),
        })
    })
}

fn read_lock() -> RwLockReadGuard<'static, SessionTextCache> {
    cache_lock().read().unwrap_or_else(PoisonError::into_inner)
}

fn write_lock() -> RwLockWriteGuard<'static, SessionTextCache> {
    cache_lock().write().unwrap_or_else(PoisonError::into_inner)
}

fn read_text_uncached(path: &str) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    Some(match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    })
}

fn reset_if_stale(cache: &mut SessionTextCache, session: usize) {
    if cache.session != session {
        cache.session = session;
        cache.cwd = cwd_realpath();
        cache.entries.clear();
    }
}

fn session_abs_path(session: usize, path: &str) -> String {
    if path.starts_with('/') {
        return normpath(path);
    }
    let guard = read_lock();
    if guard.session == session {
        return normpath(&join(&guard.cwd, path));
    }
    drop(guard);
    let mut guard = write_lock();
    reset_if_stale(&mut guard, session);
    normpath(&join(&guard.cwd, path))
}

pub(crate) fn clear_text_cache() {
    let Some(lock) = TEXT_CACHE.get() else {
        return;
    };
    let mut guard = lock.write().unwrap_or_else(PoisonError::into_inner);
    guard.entries.clear();
    guard.cwd.clear();
}

fn read_text_cached(session: usize, abs_path: &str) -> Option<String> {
    let guard = read_lock();
    if guard.session == session
        && let Some(cached) = guard.entries.get(abs_path)
    {
        return cached.as_deref().map(str::to_owned);
    }
    drop(guard);
    let loaded = read_text_uncached(abs_path).map(Arc::<str>::from);
    let result = loaded.as_deref().map(str::to_owned);
    let mut guard = write_lock();
    if current_session() != Some(session) || session < guard.session {
        return result;
    }
    reset_if_stale(&mut guard, session);
    if guard.entries.len() < SESSION_CACHE_LIMIT {
        guard.entries.insert(abs_path.to_string(), loaded);
    }
    result
}

pub(crate) fn read_text_at(abs_path: &str) -> Option<String> {
    match current_session() {
        Some(session) => read_text_cached(session, abs_path),
        None => read_text_uncached(abs_path),
    }
}

pub fn read_text(path: &str) -> Option<String> {
    let Some(session) = current_session() else {
        return read_text_uncached(path);
    };
    let abs_path = session_abs_path(session, path);
    read_text_cached(session, &abs_path)
}

fn read_head(file: &mut File, buf: &mut [u8]) -> Option<usize> {
    let mut total = 0;
    while total < buf.len() {
        let count = file.read(&mut buf[total..]).ok()?;
        if count == 0 {
            break;
        }
        total += count;
    }
    Some(total)
}

pub fn has_generated_header(path: &str) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut buf = [0u8; GENERATED_HEADER_BYTES + 1];
    let Some(read) = read_head(&mut file, &mut buf) else {
        return false;
    };
    let slice = if read > GENERATED_HEADER_BYTES {
        let Some(trimmed) = trim_to_last_line(&buf[..GENERATED_HEADER_BYTES]) else {
            return false;
        };
        trimmed
    } else {
        &buf[..read]
    };
    is_generated(&String::from_utf8_lossy(slice))
}

fn trim_to_last_line(raw: &[u8]) -> Option<&[u8]> {
    let boundary = raw.iter().rposition(|byte| *byte == b'\n')?;
    Some(&raw[..=boundary])
}
