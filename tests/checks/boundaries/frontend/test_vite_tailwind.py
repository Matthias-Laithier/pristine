from tests.conftest import RunPristine, rule_findings


def test_flags_vite_client_secrets_and_tailwind_dynamic_interpolation(run_pristine: RunPristine) -> None:
    source = (
        "export function Badge({ color, active }: { color: string; active: boolean }) {\n"
        "  const secret = import.meta.env.VITE_OPENAI_API_KEY;\n"
        "  const pub = import.meta.env.VITE_PUBLIC_API_URL;\n"
        "  const pubKey = import.meta.env.VITE_STRIPE_PUBLISHABLE_KEY;\n"
        "  const staticClass = active ? 'bg-green-500' : 'bg-red-500';\n"
        "  return <span className={`bg-${color}-500 ${staticClass}`}>{secret}{pub}{pubKey}</span>;\n"
        "}\n"
    )
    exit_code, report = run_pristine({"Badge.tsx": source})
    assert exit_code == 1
    assert rule_findings(report, "SAFE-26") == [(2, "error"), (6, "error")]
