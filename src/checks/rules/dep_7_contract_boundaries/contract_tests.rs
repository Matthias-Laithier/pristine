use super::shared::CHECK_ID;
use crate::checks::composition::architecture_a::test_support::{
    TempRepo, any_message, check_contract_tree, expect_errors, fixtures, message_contains, run_path_check, write_tree,
};
use crate::checks::rules::dep_7_contract_boundaries::CHECK;
const ISOLATED_TREE: &[(&str, &str)] = fixtures![
    "pristine.toml" => "isolated = [\"src/features/*\"]\nservice_dirs = [\"adapters\"]\nexclude = [\"generated/**\"]\n\n[[forbidden_imports]]\nmodule = \"requests\"\nreason = \"use httpx instead\"\nallow_in = [\"adapters/**\"]\n",
    "src/features/auth/index.ts" => "export const user = 1;\n",
    "src/features/billing/pay.ts" => "import { user } from '../auth/index';\nexport const bill = user;\n",
    "app/client.py" => "import requests\nCLIENT = requests\n",
    "adapters/http_adapter.py" => "import requests\nCLIENT = requests\n",
    "generated/noise.py" => "value = 1\n",
];
const SUBDIR_TREE: &[(&str, &str)] = fixtures![
    "pristine.toml" => "layers = [\"api\", \"domain\"]\nservice_dirs = [\"src/adapters\"]\n[[boundaries]]\nfrom = \"src/domain/**\"\nforbid = [\"src/api/**\"]\n",
    "src/api/dto.ts" => "export const dto = 1;\n",
    "src/domain/order.ts" => "import { dto } from '../api/dto';\nexport const order = dto;\n",
    "tests/domain/order.test.ts" => "import { dto } from '../../src/api/dto';\nexpect(dto).toBe(1);\n",
];
const RUST_TREE: &[(&str, &str)] = fixtures![
    "pristine.toml" => "layers = [\"api\", \"domain\"]\n[[forbidden_imports]]\nmodule = \"reqwest\"\nreason = \"use shared HTTP\"\n",
    "src/lib.rs" => "pub mod api;\npub mod domain;\n",
    "src/api/mod.rs" => "pub struct Dto;\n",
    "src/domain/mod.rs" => "mod order;\n",
    "src/domain/order.rs" => "use crate::api::Dto;\nuse reqwest::Client;\npub struct Order;\n",
];
#[test]
fn enforces_top_down_layers() {
    let findings = check_contract_tree(
        "dep7-layers",
        fixtures![
            "pristine.toml" => "layers = [\"api\", \"services\", \"domain\"]\n",
            "pkg/__init__.py" => "",
            "pkg/api/__init__.py" => "",
            "pkg/api/dto.py" => "DTO = 1\n",
            "pkg/services/__init__.py" => "",
            "pkg/domain/__init__.py" => "",
            "pkg/domain/order.py" => "from pkg.api.dto import DTO\nVALUE = DTO\n",
            "pkg/services/order.py" => "from pkg.domain.order import VALUE\nVALUE2 = VALUE\n",
        ],
        &["pkg/domain/order.py", "pkg/services/order.py"],
    );
    expect_errors(&findings, CHECK_ID, &[("pkg/domain/order.py", 1)]);
    assert!(message_contains(
        &findings,
        0,
        "layer 'domain' imports broader layer 'api'"
    ));
}
#[test]
fn enforces_layers_and_forbidden_imports_in_rust() {
    let findings = check_contract_tree("dep7-rust", RUST_TREE, &["src/domain/order.rs"]);
    expect_errors(
        &findings,
        CHECK_ID,
        &[("src/domain/order.rs", 1), ("src/domain/order.rs", 2)],
    );
    assert!(message_contains(
        &findings,
        0,
        "layer 'domain' imports broader layer 'api'"
    ));
    assert!(message_contains(&findings, 1, "use shared HTTP"));
}

#[test]
fn reports_transitive_layer_bypass_chain() {
    let findings = check_contract_tree(
        "dep7-transitive",
        fixtures![
            "pristine.toml" => "layers = [\"api\", \"services\", \"domain\"]\n",
            "pkg/__init__.py" => "",
            "pkg/api/__init__.py" => "",
            "pkg/api/dto.py" => "DTO = 1\n",
            "pkg/utils/__init__.py" => "",
            "pkg/utils/bridge.py" => "from pkg.api.dto import DTO\nBRIDGED = DTO\n",
            "pkg/domain/__init__.py" => "",
            "pkg/domain/order.py" => "from pkg.utils.bridge import BRIDGED\nVALUE = BRIDGED\n",
        ],
        &["pkg/domain/order.py"],
    );
    expect_errors(&findings, CHECK_ID, &[("pkg/domain/order.py", 1)]);
    assert!(message_contains(
        &findings,
        0,
        "pkg/domain/order.py -> pkg/utils/bridge.py -> pkg/api/dto.py"
    ));
}
#[test]
fn reports_memoized_transitive_violation_for_each_source() {
    let findings = check_contract_tree(
        "dep7-memo",
        fixtures![
            "pristine.toml" => "layers = [\"api\", \"domain\"]\n",
            "pkg/__init__.py" => "",
            "pkg/api/__init__.py" => "",
            "pkg/api/dto.py" => "DTO = 1\n",
            "pkg/utils/__init__.py" => "",
            "pkg/utils/bridge.py" => "from pkg.api.dto import DTO\nVAL = DTO\n",
            "pkg/domain/__init__.py" => "",
            "pkg/domain/a.py" => "from pkg.utils.bridge import VAL\nA = VAL\n",
            "pkg/domain/b.py" => "from pkg.utils.bridge import VAL\nB = VAL\n",
        ],
        &["pkg/domain/a.py", "pkg/domain/b.py"],
    );
    expect_errors(&findings, CHECK_ID, &[("pkg/domain/a.py", 1), ("pkg/domain/b.py", 1)]);
}
#[test]
fn resolves_tsconfig_path_aliases_for_layers() {
    let findings = check_contract_tree(
        "dep7-tsconfig",
        fixtures![
            "tsconfig.json" => "{\"compilerOptions\": {\"baseUrl\": \".\", \"paths\": {\"@/*\": [\"src/*\"]}}}\n",
            "pristine.toml" => "layers = [\"api\", \"domain\"]\n",
            "src/api/dto.ts" => "export const dto = 1;\n",
            "src/domain/order.ts" => "import { dto } from '@/api/dto';\nexport const order = dto;\n",
        ],
        &["src/domain/order.ts"],
    );
    expect_errors(&findings, CHECK_ID, &[("src/domain/order.ts", 1)]);
}
#[test]
fn flags_isolated_features_and_forbidden_imports() {
    let findings = check_contract_tree(
        "dep7-isolated",
        ISOLATED_TREE,
        &[
            "src/features/billing/pay.ts",
            "app/client.py",
            "adapters/http_adapter.py",
        ],
    );
    expect_errors(
        &findings,
        CHECK_ID,
        &[("src/features/billing/pay.ts", 1), ("app/client.py", 1)],
    );
    assert!(message_contains(
        &findings,
        0,
        "isolated feature 'src/features/billing'"
    ));
    assert!(message_contains(&findings, 1, "use httpx instead"));
}
#[test]
fn exempts_tests_and_enforces_contract_from_subdirectory() {
    let repo = TempRepo::new("dep7-subdir");
    write_tree(repo.path(), SUBDIR_TREE);
    let nested = repo.path().join("src");
    let paths = vec![
        String::from("domain/order.ts"),
        String::from("../tests/domain/order.test.ts"),
    ];
    let findings = run_path_check(&nested, &paths, CHECK.run);
    expect_errors(&findings, CHECK_ID, &[("domain/order.ts", 1), ("domain/order.ts", 1)]);
    assert!(any_message(&findings, "layer 'domain'"));
    assert!(any_message(&findings, "forbidden cross-boundary import"));
    assert!(findings.iter().all(|finding| finding.path == "domain/order.ts"));
}
