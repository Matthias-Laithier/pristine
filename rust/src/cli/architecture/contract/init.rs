use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::cli::architecture::paths::display_path;
use crate::cli::architecture::types::{ArchitectureBackend, CliOutput, EXIT_CLEAN, EXIT_USAGE, json_string};

use super::inference::{InferredContract, infer_contract};

pub const CONTRACT_FILENAME: &str = "pristine.toml";
const TEMPORARY_ATTEMPTS: u64 = 1024;

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct InitOptions {
    pub path: PathBuf,
    pub write: bool,
    pub force: bool,
}

impl Default for InitOptions {
    fn default() -> Self {
        Self {
            path: PathBuf::from("."),
            write: false,
            force: false,
        }
    }
}

pub fn run_init(options: &InitOptions, backend: &dyn ArchitectureBackend) -> CliOutput {
    let target = &options.path;
    if !target.is_dir() {
        return CliOutput::stderr(
            EXIT_USAGE,
            format!("pristine: not a directory: {}\n", display_path(target)),
        );
    }
    let rendered = render_contract_toml(&infer_contract(target, backend));
    if !options.write {
        return CliOutput::stdout(EXIT_CLEAN, rendered);
    }
    let destination = target.join(CONTRACT_FILENAME);
    match write_contract(&destination, &rendered, options.force) {
        Ok(()) => CliOutput::stdout(EXIT_CLEAN, format!("wrote {}\n", display_path(&destination))),
        Err(error) => CliOutput::stderr(EXIT_USAGE, format!("pristine: {error}\n")),
    }
}

pub fn render_contract_toml(inferred: &InferredContract) -> String {
    let entries = [
        ("exclude", &inferred.exclude),
        ("service_dirs", &inferred.service_dirs),
        ("layers", &inferred.layers),
        ("isolated", &inferred.isolated),
    ];
    let mut lines: Vec<String> = entries
        .iter()
        .filter(|(_, values)| !values.is_empty())
        .map(|(key, values)| {
            let items = values
                .iter()
                .map(|item| json_string(item))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{key} = [{items}]")
        })
        .collect();
    if lines.is_empty() {
        lines = entries.iter().map(|(key, _)| format!("{key} = []")).collect();
    }
    let mut output = lines.join("\n");
    output.push('\n');
    output
}

pub fn write_contract(destination: &Path, rendered: &str, force: bool) -> Result<(), String> {
    if !force {
        return create_exclusive(destination, rendered);
    }
    if fs::symlink_metadata(destination).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(format!("refusing to overwrite symlink: {}", display_path(destination)));
    }
    replace_contract(destination, rendered).map_err(|error| write_failure(destination, &error))
}

fn create_exclusive(destination: &Path, rendered: &str) -> Result<(), String> {
    let result = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .and_then(|mut file| file.write_all(rendered.as_bytes()));
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(format!(
            "{} already exists; pass --force to overwrite",
            display_path(destination)
        )),
        Err(error) => Err(write_failure(destination, &error)),
    }
}

fn replace_contract(destination: &Path, rendered: &str) -> std::io::Result<()> {
    let (temporary, mut file) = temporary_file(destination)?;
    if let Err(error) = file.write_all(rendered.as_bytes()) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    drop(file);
    if let Err(error) = fs::rename(&temporary, destination) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

fn temporary_file(destination: &Path) -> std::io::Result<(PathBuf, fs::File)> {
    let parent = destination.parent().unwrap_or(Path::new("."));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    for _ in 0..TEMPORARY_ATTEMPTS {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".pristine-init-{}-{sequence}", std::process::id()));
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate a temporary contract file",
    ))
}

fn write_failure(destination: &Path, error: &std::io::Error) -> String {
    let rendered = error.to_string();
    let text = rendered
        .rfind(" (os error ")
        .map_or(rendered.as_str(), |index| &rendered[..index]);
    format!("could not write {}: {text}", display_path(destination))
}
