use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material};

const EXEMPT_DIRS: &str = "scripts migrations alembic docs examples benchmarks tools";
const EXEMPT_FILES: &str = "tasks.py noxfile.py fabfile.py setup.py manage.py";

fn exempt_directory(directory: &str) -> bool {
    directory.split('/').any(|part| {
        !part.is_empty()
            && (EXEMPT_DIRS.split(' ').any(|exempt| part.eq_ignore_ascii_case(exempt)) || holds_test_material(part))
    })
}

fn exempt_path(directory: &str, name: &str) -> bool {
    name == PYTEST_CONFTEST
        || EXEMPT_FILES.split(' ').any(|exempt| exempt == name)
        || TEST_FILE_NAME.is_match(name)
        || exempt_directory(directory)
}

pub(super) fn eligible_py_paths(paths: &[String]) -> Vec<(&str, &str)> {
    let mut eligible: Vec<(&str, &str)> = paths
        .iter()
        .filter_map(|path| {
            if !path.ends_with(".py") {
                return None;
            }
            let (directory, name) = path.rsplit_once('/').unwrap_or(("", path));
            if exempt_path(directory, name) {
                return None;
            }
            Some((path.as_str(), directory))
        })
        .collect();
    eligible.sort_unstable_by(|left, right| left.0.cmp(right.0));
    eligible.dedup_by(|left, right| left.0 == right.0);
    eligible
}
