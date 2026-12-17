use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::contract_inference::{InferredContract, infer_contract};
use super::graph::ArchitectureBackend;
use super::paths::display_path;
use super::{CliOutput, EXIT_CLEAN, EXIT_USAGE, json_string};

pub const CONTRACT_FILENAME: &str = "pristine.toml";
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

fn format_toml_list(items: &[String]) -> String {
    let values = items
        .iter()
        .map(|item| json_string(item))
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{values}]")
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
        .map(|(key, values)| format!("{key} = {}", format_toml_list(values)))
        .collect();
    if lines.is_empty() {
        lines = entries.iter().map(|(key, _)| format!("{key} = []")).collect();
    }
    let mut output = lines.join("\n");
    output.push('\n');
    output
}

fn io_error_text(error: &std::io::Error) -> String {
    let rendered = error.to_string();
    rendered
        .rfind(" (os error ")
        .map_or(rendered.as_str(), |index| &rendered[..index])
        .to_string()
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
        Err(error) => Err(format!(
            "could not write {}: {}",
            display_path(destination),
            io_error_text(&error)
        )),
    }
}

fn temporary_file(destination: &Path) -> std::io::Result<(PathBuf, fs::File)> {
    let parent = destination.parent().unwrap_or(Path::new("."));
    for _ in 0..1024 {
        let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".pristine-init-{}-{sequence}", std::process::id()));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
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

fn replace_contract(destination: &Path, rendered: &str) -> std::io::Result<()> {
    let (temp_path, mut file) = temporary_file(destination)?;
    if let Err(error) = file.write_all(rendered.as_bytes()) {
        drop(file);
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    drop(file);
    if let Err(error) = fs::rename(&temp_path, destination) {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    Ok(())
}

pub fn write_contract(destination: &Path, rendered: &str, force: bool) -> Result<(), String> {
    if !force {
        return create_exclusive(destination, rendered);
    }
    if fs::symlink_metadata(destination).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(format!("refusing to overwrite symlink: {}", display_path(destination)));
    }
    replace_contract(destination, rendered).map_err(|error| {
        format!(
            "could not write {}: {}",
            display_path(destination),
            io_error_text(&error)
        )
    })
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
    if let Err(error) = write_contract(&destination, &rendered, options.force) {
        return CliOutput::stderr(EXIT_USAGE, format!("pristine: {error}\n"));
    }
    CliOutput::stdout(EXIT_CLEAN, format!("wrote {}\n", display_path(&destination)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::architecture::test_support::{FakeBackend, TestDir, edge, strings};
    use crate::contract::load_contract;

    fn backend_for(temp: &TestDir) -> FakeBackend {
        let files = [
            "src/api/routes.py",
            "src/domain/user.py",
            "src/features/auth/login.py",
            "src/features/billing/invoice.py",
            "generated/schema.py",
        ];
        for file in files {
            temp.write(file, "VALUE = 1\n");
        }
        FakeBackend::new(
            files.iter().map(|file| temp.absolute(file)).collect(),
            vec![edge(
                &temp.absolute("src/api/routes.py"),
                &temp.absolute("src/domain/user.py"),
            )],
        )
    }

    #[test]
    fn renders_nonempty_and_empty_contracts_verbatim() {
        let inferred = InferredContract {
            exclude: strings(&["generated/**"]),
            service_dirs: strings(&["adapters", "services"]),
            layers: strings(&["api", "domain"]),
            isolated: strings(&["features/*"]),
        };
        assert_eq!(
            render_contract_toml(&inferred),
            "exclude = [\"generated/**\"]\nservice_dirs = [\"adapters\", \"services\"]\nlayers = [\"api\", \"domain\"]\nisolated = [\"features/*\"]\n"
        );
        assert_eq!(
            render_contract_toml(&InferredContract::default()),
            "exclude = []\nservice_dirs = []\nlayers = []\nisolated = []\n"
        );
        let unicode = InferredContract {
            layers: strings(&["é", "😀"]),
            ..InferredContract::default()
        };
        assert_eq!(
            render_contract_toml(&unicode),
            "layers = [\"\\u00e9\", \"\\ud83d\\ude00\"]\n"
        );
    }

    #[test]
    fn init_previews_writes_and_overwrites_parseable_contracts() {
        let temp = TestDir::new();
        let backend = backend_for(&temp);
        let options = InitOptions {
            path: temp.path().to_path_buf(),
            write: false,
            force: false,
        };
        let preview = run_init(&options, &backend);
        assert_eq!(preview.exit_code, EXIT_CLEAN);
        assert_eq!(
            preview.stdout,
            "exclude = [\"generated/**\"]\nlayers = [\"api\", \"domain\"]\nisolated = [\"src/features/*\"]\n"
        );
        assert!(!temp.path().join(CONTRACT_FILENAME).exists());

        let write = InitOptions {
            write: true,
            ..options.clone()
        };
        let output = run_init(&write, &backend);
        assert_eq!(output.exit_code, EXIT_CLEAN, "{}", output.stderr);
        assert_eq!(
            output.stdout,
            format!("wrote {}\n", temp.path().join(CONTRACT_FILENAME).to_string_lossy())
        );
        let contract = load_contract(Some(temp.path())).expect("written contract");
        assert_eq!(contract.layers, strings(&["api", "domain"]));
        assert_eq!(contract.exclude, strings(&["generated/**"]));

        temp.write(CONTRACT_FILENAME, "layers = [\"custom\"]\n");
        let output = run_init(&write, &backend);
        assert_eq!(output.exit_code, EXIT_USAGE);
        assert!(output.stderr.contains("already exists; pass --force to overwrite"));
        assert_eq!(
            load_contract(Some(temp.path())).expect("preserved contract").layers,
            strings(&["custom"])
        );
        let force = InitOptions { force: true, ..write };
        let output = run_init(&force, &backend);
        assert_eq!(output.exit_code, EXIT_CLEAN, "{}", output.stderr);
        assert_eq!(
            load_contract(Some(temp.path())).expect("replacement contract").layers,
            strings(&["api", "domain"])
        );
    }

    #[cfg(unix)]
    #[test]
    fn init_refuses_to_overwrite_symlinks() {
        use std::os::unix::fs::symlink;

        let temp = TestDir::new();
        temp.write("app.py", "VALUE = 1\n");
        let backend = FakeBackend::new(vec![temp.absolute("app.py")], Vec::new());
        let destination = temp.path().join(CONTRACT_FILENAME);
        symlink(temp.path().join("nonexistent"), &destination).expect("create symlink");
        let options = InitOptions {
            path: temp.path().to_path_buf(),
            write: true,
            force: false,
        };
        let output = run_init(&options, &backend);
        assert_eq!(output.exit_code, EXIT_USAGE);
        assert!(output.stderr.contains("already exists"));
        let output = run_init(&InitOptions { force: true, ..options }, &backend);
        assert_eq!(output.exit_code, EXIT_USAGE);
        assert!(output.stderr.contains("refusing to overwrite symlink"));
        fs::remove_file(&destination).expect("remove symlink");
    }

    #[test]
    fn init_rejects_a_non_directory_target() {
        let backend = FakeBackend::new(Vec::new(), Vec::new());
        let output = run_init(
            &InitOptions {
                path: PathBuf::from("not-a-real-pristine-directory"),
                ..InitOptions::default()
            },
            &backend,
        );
        assert_eq!(output.exit_code, EXIT_USAGE);
        assert_eq!(
            output.stderr,
            "pristine: not a directory: not-a-real-pristine-directory\n"
        );
    }
}
