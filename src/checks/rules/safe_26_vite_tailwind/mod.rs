mod rules;
use crate::checks::boundaries::frontend_a::common::{
    CLASS_HELPER_NAMES, LazySet, Names, SCRIPT_LANGUAGES_SET, check_finding, in_class_context, is_eligible, lazy_set,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, named_children};
use rules::check_vite_tailwind;
use tree_sitter::Node;
const CHECK_ID: &str = "SAFE-26";
const MIN_PREFIX_LENGTH: usize = 2;
const PUBLIC_MARKERS: &[&str] = &["PUBLIC", "PUBLISHABLE"];
const CLASS_CONTEXT_STOPS: &[&str] = &["statement_block", "program"];
const VITE_FIX: &str = "remove secrets from VITE_* client env vars and keep them on the backend";
const TAILWIND_FIX: &str =
    "map dynamic variants to complete static Tailwind class strings instead of interpolating prefixes";

static SECRET_MARKERS: LazySet =
    lazy_set!("SECRET PRIVATE PASSWORD PASSWD API_KEY ACCESS_KEY TOKEN CREDENTIAL AUTH_KEY");
static TAILWIND_PREFIXES: LazySet = lazy_set!(concat!(
    "bg text border ring outline divide from via to fill stroke accent caret decoration shadow p px py pt pr pb pl ps pe m mx my mt mr mb ml ms me gap gap-x gap-y space-x space-y w h size min-w max-w min-h max-h top right bottom left inset inset-x inset-y",
    " z grid-cols grid-rows col-span row-span rounded rounded-t rounded-b rounded-l rounded-r opacity font leading tracking duration delay scale rotate translate-x translate-y basis order columns aspect blur",
));
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Vite Client Secrets and Tailwind Dynamic Classes",
    summary: concat!(
        "Vite import.meta.env.VITE_* reads (member, subscript, destructured, or aliased) naming secrets/tokens/keys in client code, and template-interpolated Tailwind utility prefixes or arbitrary values (such as `bg-${color}-500` or `bg-[${hex}]`) ",
        "inside className or cn/clsx/twMerge/cva calls. Tests and .d.ts are exempt.",
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_vite_tailwind,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;
#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::{E, lines, parse};
    use crate::checks::boundaries::frontend_a::common::{test_cases, test_empty_cases};
    use crate::syntax::Language;

    fn run(path: &str, source: &str) -> Vec<Finding> {
        check_vite_tailwind(&parse(path, Language::Tsx, source))
    }
    test_cases! {
    source, findings;
        flags_vite_client_secrets_and_tailwind_dynamic_interpolation => (|source: &str| run("Badge.tsx", source), concat!(
            "export function Badge({ color, active, depth }: { color: string; active: boolean; depth: number }) {\n  const secret = import.meta.env.VITE_OPENAI_API_KEY;\n  const pub = import.meta.env.VITE_PUBLIC_API_URL;\n  const pubKey = import.meta.env.VITE_STR",
            "IPE_PUBLISHABLE_KEY;\n  const staticClass = active ? 'bg-green-500' : 'bg-red-500';\n  return <span className={`hero-slip-${depth} hover:bg-${color}-500 ${staticClass}`}>{secret}{pub}{pubKey}</span>;\n}\n",
            ), [(2, E), (6, E)], {
            assert!(findings[0].message.contains("VITE_OPENAI_API_KEY"));
        }),
    }

    test_empty_cases! {
        allows_non_tailwind_custom_css_class_interpolation => (|source: &str| run("Slip.tsx", source), "export function Slip({ depth }: { depth: number }) {\n  return <div className={`hero-slip hero-slip-${depth}`} />;\n}\n"),
    }

    #[test]
    fn flags_destructured_subscript_aliased_vite_secrets_and_arbitrary_tailwind() {
        let source = concat!(
            "export function SecretCard({ hex }: { hex: string }) {\n  const { VITE_API_SECRET } = import.meta.env;\n  const tok = import.meta.env['VITE_AUTH_TOKEN'];\n  const env = import.meta.env;\n  const key = env.VITE_ACCESS_KEY;\n  return <div className={`b",
            "g-[${hex}]`}>{VITE_API_SECRET}{tok}{key}</div>;\n}\n",
        );
        let findings = run("SecretCard.tsx", source);
        let mut lines: Vec<(usize, Severity)> = lines(&findings);
        lines.sort();
        assert_eq!(lines, [(2, E), (3, E), (5, E), (6, E)]);
    }

    #[test]
    fn catches_defaulted_vite_secret_and_exempts_classname_comparison_templates() {
        let source = "export function Card({ keyName, id }: { keyName: string; id: string }) {\n  const { VITE_API_KEY = 'PUBLIC' } = import.meta.env;\n  return <div className={keyName === `bg-${id}` ? 'p-4' : 'p-2'}>{VITE_API_KEY}</div>;\n}\n";
        let findings = run("Card.tsx", source);
        assert_eq!(lines(&findings), [(2, E)]);
    }

    #[test]
    fn exempts_tests_declarations_and_non_tailwind_prefixes() {
        let source = "export function Box({ hex }: { hex: string }) {\n  const key = import.meta.env.VITE_API_TOKEN;\n  return <div className={`bg-${hex}`} />;\n}\n";
        assert!(run("Box.test.tsx", source).is_empty());
        assert!(check_vite_tailwind(&parse("Box.d.ts", Language::TypeScript, source)).is_empty());
        let plain = "export function Plain({ variant }: { variant: string }) {\n  return <div className={`custom-${variant}`} />;\n}\n";
        assert!(run("Plain.tsx", plain).is_empty());
    }
}
