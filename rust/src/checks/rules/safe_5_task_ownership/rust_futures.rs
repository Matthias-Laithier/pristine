const TOKIO_ASYNC_SPAWNS: &[&str] = &["tokio::spawn", "tokio::task::spawn", "tokio::task::spawn_local"];
const ASYNC_STD_SPAWNS: &[&str] = &[
    "async_std::task::spawn",
    "async_std::task::spawn_blocking",
    "async_std::task::spawn_local",
];

const KNOWN_FUTURE_CALLS: &[&str] = &[
    "tokio::time::sleep",
    "tokio::time::sleep_until",
    "tokio::time::timeout",
    "tokio::time::timeout_at",
    "tokio::task::yield_now",
    "tokio::signal::ctrl_c",
    "tokio::fs::read",
    "tokio::fs::read_to_string",
    "tokio::fs::write",
    "tokio::fs::remove_file",
    "tokio::fs::remove_dir",
    "tokio::fs::remove_dir_all",
    "tokio::fs::create_dir",
    "tokio::fs::create_dir_all",
    "tokio::fs::copy",
    "tokio::fs::rename",
    "tokio::fs::metadata",
    "tokio::fs::symlink_metadata",
    "tokio::fs::read_dir",
    "tokio::fs::canonicalize",
    "tokio::fs::File::open",
    "tokio::fs::File::create",
    "tokio::fs::File::create_new",
    "tokio::net::TcpStream::connect",
    "tokio::net::TcpListener::bind",
    "tokio::net::UdpSocket::bind",
    "reqwest::get",
    "futures::future::join",
    "futures::future::join_all",
    "futures::future::try_join",
    "futures::future::try_join_all",
    "futures::future::select",
    "futures::future::select_all",
    "async_std::task::sleep",
    "async_std::task::yield_now",
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SpawnKind {
    TokioAsync,
    TokioBlocking,
    AsyncStd,
    StdThread,
    Smol,
}

pub(super) fn classify_spawn_name(resolved: &str) -> Option<SpawnKind> {
    match resolved {
        "tokio::task::spawn_blocking" => Some(SpawnKind::TokioBlocking),
        "std::thread::spawn" | "thread::spawn" => Some(SpawnKind::StdThread),
        "smol::spawn" => Some(SpawnKind::Smol),
        name if TOKIO_ASYNC_SPAWNS.contains(&name) => Some(SpawnKind::TokioAsync),
        name if ASYNC_STD_SPAWNS.contains(&name) => Some(SpawnKind::AsyncStd),
        _ => None,
    }
}

pub(super) enum CallMatch {
    Drop,
    Timeout,
    Spawn,
    KnownFuture,
}

pub(super) fn classify_free_call(resolved: &str, has_spawn: bool, has_drop: bool) -> Option<CallMatch> {
    match resolved {
        "drop" | "std::mem::drop" | "core::mem::drop" if has_drop => Some(CallMatch::Drop),
        "tokio::time::timeout" | "tokio::time::timeout_at" => Some(CallMatch::Timeout),
        _ if has_spawn && classify_spawn_name(resolved).is_some() => Some(CallMatch::Spawn),
        _ if KNOWN_FUTURE_CALLS.contains(&resolved) => Some(CallMatch::KnownFuture),
        _ => None,
    }
}
