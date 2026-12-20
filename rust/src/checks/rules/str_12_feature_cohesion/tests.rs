use super::check_feature_cohesion_at;
use crate::checks::core::placement::common::test_support::fixture;
use crate::reports::findings::Severity;

const VERIFY: &str = "def verify() -> bool:\n    return True\n";
const AUTH_ROUTES: &str = "from app.auth_service import verify\ndef login() -> bool:\n    return verify()\n";
const DEBIT: &str = "def debit() -> int:\n    return 1\n";
const BILLING_ROUTES: &str = "from app.billing_service import debit\ndef charge() -> int:\n    return debit()\n";
const AUTH_API: &str = "export const auth = 1;\n";
const AUTH_VIEW: &str = "import { auth } from './authApi';\nexport const viewA = auth;\n";
const BILL_API: &str = "export const bill = 2;\n";
const BILL_VIEW: &str = "import { bill } from './billApi';\nexport const viewB = bill;\n";
const CART_API: &str = "export const cart = 3;\n";
const CART_VIEW: &str = "import { cart } from './cartApi';\nexport const viewC = cart;\n";
const MAIN: &str = "import { app } from './app';\nexport const start = app;\n";
const APP: &str = "import { home } from './pages/home';\nexport const app = home;\n";
const HOME: &str = "import { fetchData } from '../api';\nexport const home = fetchData;\n";
const API: &str = "import { parseItem } from './parser';\nexport const fetchData = parseItem;\n";
const PARSER: &str = "export const parseItem = 1;\n";
const UTIL: &str = "export const util = 1;\n";
const DOWN_AUTH_API: &str = "import { util } from './sub/util';\nexport const auth = util;\n";
const DOWN_AUTH_VIEW: &str = "import { auth } from './authApi';\nexport const viewA = auth;\n";
const DOWN_BILL_API: &str = "import { util } from './sub/util';\nexport const bill = util;\n";
const DOWN_BILL_VIEW: &str = "import { bill } from './billApi';\nexport const viewB = bill;\n";
const SUBSET_INIT: &str = "from app.auth_routes import login\n__all__ = ['login']\n";
const TEST_APP: &str = "def test_ok() -> None:\n    assert True\n";

#[test]
fn flags_two_disconnected_feature_clusters() {
    let files = [
        ("app/__init__.py", ""),
        ("app/auth_service.py", VERIFY),
        ("app/auth_routes.py", AUTH_ROUTES),
        ("app/billing_service.py", DEBIT),
        ("app/billing_routes.py", BILLING_ROUTES),
    ];
    let (repo, paths) = fixture("features", &files);
    let findings = check_feature_cohesion_at(&paths, repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].severity, Severity::Warning);
}

#[test]
fn flags_three_disconnected_feature_clusters() {
    let files = [
        ("src/authApi.ts", AUTH_API),
        ("src/authView.ts", AUTH_VIEW),
        ("src/billApi.ts", BILL_API),
        ("src/billView.ts", BILL_VIEW),
        ("src/cartApi.ts", CART_API),
        ("src/cartView.ts", CART_VIEW),
    ];
    let (repo, paths) = fixture("feature-three", &files);
    let findings = check_feature_cohesion_at(&paths, repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].severity, Severity::Error);
}

#[test]
fn allows_cohesive_features_and_transitive_subdirectory_connections() {
    let files = [
        ("src/main.ts", MAIN),
        ("src/app.ts", APP),
        ("src/pages/home.ts", HOME),
        ("src/api.ts", API),
        ("src/parser.ts", PARSER),
    ];
    let (repo, paths) = fixture("cohesive", &files);
    assert!(check_feature_cohesion_at(&paths, repo.root()).is_empty());
}

#[test]
fn shared_downstream_helper_does_not_merge_clusters() {
    let files = [
        ("src/sub/util.ts", UTIL),
        ("src/authApi.ts", DOWN_AUTH_API),
        ("src/authView.ts", DOWN_AUTH_VIEW),
        ("src/billApi.ts", DOWN_BILL_API),
        ("src/billView.ts", DOWN_BILL_VIEW),
    ];
    let (repo, paths) = fixture("downstream", &files);
    let findings = check_feature_cohesion_at(&paths, repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/authApi.ts");
}

#[test]
fn subset_scans_do_not_leak_findings_to_unchecked_files() {
    let files = [
        ("app/__init__.py", SUBSET_INIT),
        ("app/auth_service.py", VERIFY),
        ("app/auth_routes.py", AUTH_ROUTES),
        ("app/billing_service.py", DEBIT),
        ("app/billing_routes.py", BILLING_ROUTES),
        ("app/test_app.py", TEST_APP),
    ];
    let (repo, _) = fixture("feature-subset", &files);
    assert!(check_feature_cohesion_at(&repo.paths(&["app/__init__.py"]), repo.root()).is_empty());
    assert!(check_feature_cohesion_at(&repo.paths(&["app/test_app.py"]), repo.root()).is_empty());
    let subset = repo.paths(&["app/billing_routes.py"]);
    let findings = check_feature_cohesion_at(&subset, repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "app/billing_routes.py");
}

#[test]
fn non_barrel_init_connects_clusters_and_multiple_dirs_stay_sorted() {
    let non_barrel_init = "from pkg.auth_routes import login\nfrom pkg.billing_routes import charge\ndef run() -> int:\n    return int(login()) + charge()\n";
    let files = [
        ("pkg/__init__.py", non_barrel_init),
        ("pkg/auth_service.py", VERIFY),
        (
            "pkg/auth_routes.py",
            "from pkg.auth_service import verify\ndef login() -> bool:\n    return verify()\n",
        ),
        ("pkg/billing_service.py", DEBIT),
        (
            "pkg/billing_routes.py",
            "from pkg.billing_service import debit\ndef charge() -> int:\n    return debit()\n",
        ),
        ("zeta/authApi.ts", AUTH_API),
        ("zeta/authView.ts", AUTH_VIEW),
        ("zeta/billApi.ts", BILL_API),
        ("zeta/billView.ts", BILL_VIEW),
        ("alpha/authApi.ts", AUTH_API),
        ("alpha/authView.ts", AUTH_VIEW),
        ("alpha/billApi.ts", BILL_API),
        ("alpha/billView.ts", BILL_VIEW),
    ];
    let (repo, paths) = fixture("feature-multi-dir", &files);
    let findings = check_feature_cohesion_at(&paths, repo.root());
    let paths: Vec<&str> = findings.iter().map(|finding| finding.path.as_str()).collect();
    assert_eq!(paths, vec!["alpha/authApi.ts", "zeta/authApi.ts"]);
}
