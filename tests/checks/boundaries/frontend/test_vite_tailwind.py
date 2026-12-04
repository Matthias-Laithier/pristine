from tests.conftest import RunPristine, rule_findings


def test_flags_vite_client_secrets_and_tailwind_dynamic_interpolation(run_pristine: RunPristine) -> None:
    source = (
        "export function Badge({ color, active, depth }: { color: string; active: boolean; depth: number }) {\n"
        "  const secret = import.meta.env.VITE_OPENAI_API_KEY;\n"
        "  const pub = import.meta.env.VITE_PUBLIC_API_URL;\n"
        "  const pubKey = import.meta.env.VITE_STRIPE_PUBLISHABLE_KEY;\n"
        "  const staticClass = active ? 'bg-green-500' : 'bg-red-500';\n"
        "  return <span className={`hero-slip-${depth} hover:bg-${color}-500 ${staticClass}`}>{secret}{pub}{pubKey}</span>;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"Badge.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-26") == [(2, "error"), (6, "error")]


def test_allows_non_tailwind_custom_css_class_interpolation(run_pristine: RunPristine) -> None:
    source = (
        "export function Slip({ depth }: { depth: number }) {\n"
        "  return <div className={`hero-slip hero-slip-${depth}`} />;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"Slip.tsx": source})
    assert exit_code == 0
    assert rule_findings(report, "SAFE-26") == []


def test_flags_destructured_subscript_aliased_vite_secrets_and_arbitrary_tailwind(run_pristine: RunPristine) -> None:
    source = (
        "export function SecretCard({ hex }: { hex: string }) {\n"
        "  const { VITE_API_SECRET } = import.meta.env;\n"
        "  const tok = import.meta.env['VITE_AUTH_TOKEN'];\n"
        "  const env = import.meta.env;\n"
        "  const key = env.VITE_ACCESS_KEY;\n"
        "  return <div className={`bg-[${hex}]`}>{VITE_API_SECRET}{tok}{key}</div>;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"SecretCard.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-26") == [(2, "error"), (3, "error"), (5, "error"), (6, "error")]


def test_catches_defaulted_vite_secret_and_exempts_classname_comparison_templates(run_pristine: RunPristine) -> None:
    source = (
        "export function Card({ keyName, id }: { keyName: string; id: string }) {\n"
        "  const { VITE_API_KEY = 'PUBLIC' } = import.meta.env;\n"
        "  return <div className={keyName === `bg-${id}` ? 'p-4' : 'p-2'}>{VITE_API_KEY}</div>;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"Card.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-26") == [(2, "error")]
