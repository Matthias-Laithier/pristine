from tests.conftest import RunPristine, rule_findings


def test_flags_bidirectional_directory_imports_without_file_cycle(run_pristine: RunPristine) -> None:
    files = {
        "pkg/__init__.py": "",
        "pkg/auth/__init__.py": "",
        "pkg/auth/service.py": "from pkg.billing.models import Invoice\ndef read_invoice() -> type[Invoice]:\n    return Invoice\n",
        "pkg/auth/models.py": "class User:\n    pass\n",
        "pkg/billing/__init__.py": "",
        "pkg/billing/service.py": "from pkg.auth.models import User\ndef read_user() -> type[User]:\n    return User\n",
        "pkg/billing/models.py": "class Invoice:\n    pass\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert rule_findings(report, "DEP-3") == []
    assert len(rule_findings(report, "DEP-6")) == 1


def test_flags_typescript_three_way_directory_cycle(run_pristine: RunPristine) -> None:
    files = {
        "src/api/route.ts": "import { handle } from '../services/order';\nexport const route = handle;\n",
        "src/services/order.ts": "import { Order } from '../domain/order';\nexport const handle = () => Order;\n",
        "src/domain/order.ts": "import { dto } from '../api/dto';\nexport const Order = dto;\n",
        "src/api/dto.ts": "export const dto = 1;\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 1
    assert len(rule_findings(report, "DEP-6")) == 1


def test_allows_one_way_directory_dependencies(run_pristine: RunPristine) -> None:
    files = {
        "pkg/__init__.py": "",
        "pkg/api/__init__.py": "",
        "pkg/api/routes.py": "from pkg.services.orders import create_order\ndef post() -> int:\n    return create_order()\n",
        "pkg/services/__init__.py": "",
        "pkg/services/orders.py": "from pkg.domain.order import ORDER_ID\ndef create_order() -> int:\n    return ORDER_ID\n",
        "pkg/domain/__init__.py": "",
        "pkg/domain/order.py": "ORDER_ID = 1\n",
    }
    exit_code, report = run_pristine(files)
    assert exit_code == 0
    assert rule_findings(report, "DEP-6") == []
