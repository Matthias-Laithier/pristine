use super::check_dep15_cases;
use crate::checks::composition::architecture_b::tests::support::{RepoCase, Severity, cases, fixtures};

static PYTHON_CASES: &[RepoCase<'static>] = cases![
    "dep15-python" => (fixtures![
            "pyproject.toml" => concat!(
                "[project]\nname = \"demo\"\ndependencies = [\"httpx>=0.27\"]\n",
                "[dependency-groups]\nworker = [\"pyyaml>=6\"]\ndev = [\"pytest>=8\"]\n"
            ),
            "demo/app.py" => "import httpx\nimport anyio\nimport yaml\nimport pytest\nimport mystery_pkg\n",
        ],
        &[
            ("demo/app.py", 4, Severity::Error),
            ("demo/app.py", 5, Severity::Warning),
        ],
    ),
    "dep15-python-skips" => (fixtures![
            "pyproject.toml" => "[project]\nname = \"demo\"\ndependencies = [\"httpx\"]\n[dependency-groups]\ndev = [\"pytest\"]\n",
            "demo/local.py" => "VALUE = 1\n",
            "demo/app.py" => concat!(
                "from typing import TYPE_CHECKING\nfrom . import local\nimport demo\n",
                "if TYPE_CHECKING:\n    import pytest\ntry:\n    import optional_missing\n",
                "except ImportError:\n    import fallback_missing\nimport httpx\n"
            ),
            "scripts/tool.py" => "import pytest\n",
            "demo/app_test.py" => "import pytest\n",
        ],
        &[],
    ),
    "dep15-branches" => (fixtures![
            "pyproject.toml" => "[project]\nname = \"demo\"\ndependencies = [\"httpx\"]\n[dependency-groups]\ndev = [\"pytest\"]\n",
            "demo/branches.py" => concat!(
                "from typing import TYPE_CHECKING\nif __debug__:\n    import httpx\n",
                "elif TYPE_CHECKING:\n    import pytest\nelse:\n    import mystery_pkg\n"
            ),
        ],
        &[],
    ),
    "dep15-try-order" => (fixtures![
            "pyproject.toml" => "[project]\nname = \"demo\"\ndependencies = [\"httpx\"]\n[dependency-groups]\ndev = [\"pytest\"]\n",
            "demo/app.py" => concat!(
                "try:\n    import httpx\nexcept ValueError:\n    import pytest\n",
                "finally:\n    import pytest\n"
            ),
        ],
        &[("demo/app.py", 6, Severity::Error)],
    ),
    "dep15-cached-roots" => (fixtures![
            "pyproject.toml" => "[project]\nname = \"demo\"\ndependencies = [\"httpx\"]\n",
            "demo/app.py" => "import missing_pkg.sub\nimport httpx\n",
            "demo/from.py" => "from missing_pkg.sub import value\n",
            "demo/dynamic.py" => "import importlib\nmod = importlib.import_module(\"dynamic_missing\")\n",
        ],
        &[
            ("demo/app.py", 1, Severity::Warning),
            ("demo/from.py", 1, Severity::Warning),
        ],
    ),
];

#[test]
fn python_dependencies_match_cached_and_exact_scans() {
    check_dep15_cases(PYTHON_CASES);
}
