//! SAFE-17: consuming HTTP response bodies without checking status.

mod python;
mod scripts;

#[cfg(test)]
use super::common;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

const CHECK_ID: &str = python::CHECK_ID;
const PYTHON_LIBS: &[&str] = &["requests", "httpx", "aiohttp"];
const PYTHON_BODY_TOKENS: &[&str] = &["json", "text", "content"];
const SCRIPT_BODY_TOKENS: &[&str] = &["json", "text", "arrayBuffer", "blob"];

fn may_read_http_response(parsed: &ParsedFile) -> bool {
    if parsed.is_test {
        return false;
    }
    match parsed.language {
        Language::Python => {
            PYTHON_LIBS.iter().any(|library| parsed.text.contains(library))
                && PYTHON_BODY_TOKENS.iter().any(|token| parsed.text.contains(token))
        }
        language if language.is_script() => {
            parsed.text.contains("fetch") && SCRIPT_BODY_TOKENS.iter().any(|token| parsed.text.contains(token))
        }
        _ => false,
    }
}

pub fn check_http_responses(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_read_http_response(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python::python_http_responses(parsed),
        language if language.is_script() => scripts::script_http_responses(parsed),
        _ => Vec::new(),
    }
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Unchecked HTTP Responses",
    summary: "Consuming HTTP response bodies without checking status: JS/TS/JSX/TSX fetch responses read via .json()/.text()/.arrayBuffer()/.blob() without checking .ok or .status; Python requests/httpx responses read via .json()/.text/.content without raise_for_status() or status checks. Tests are exempt.",
    languages: CheckLanguages::All,
    run: check_http_responses,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn findings(path: &str, language: Language, source: &str) -> Vec<Finding> {
        check_http_responses(&common::parse(path, language, source))
    }

    #[test]
    fn flags_unchecked_fetch_responses_in_typescript() {
        let source = "export async function loadBad(url: string): Promise<unknown> {\n  const res = await fetch(url);\n  return res.json();\n}\nexport async function loadInline(url: string): Promise<unknown> {\n  return (await fetch(url)).text();\n}\nexport async function loadGood(url: string): Promise<unknown> {\n  const res = await fetch(url);\n  if (!res.ok) {\n    throw new Error('request failed');\n  }\n  return res.json();\n}\n";
        let found = findings("services/client.ts", Language::TypeScript, source);
        assert_eq!(
            found
                .iter()
                .map(|finding| (finding.line, finding.severity))
                .collect::<Vec<_>>(),
            [
                (3, crate::reports::findings::Severity::Error),
                (6, crate::reports::findings::Severity::Error)
            ]
        );
        assert_eq!(
            found[0].message,
            "reads 'res.json()' without checking 'res.ok' or 'res.status'; check 'response.ok' or 'response.status' before reading the response body"
        );
    }

    #[test]
    fn flags_unchecked_python_http_responses() {
        let source = "import httpx\ndef bad_call(url: str) -> object:\n    response = httpx.get(url, timeout=5)\n    return response.json()\ndef bad_inline(url: str) -> str:\n    return httpx.get(url, timeout=5).text\ndef good_call(url: str) -> object:\n    response = httpx.get(url, timeout=5)\n    response.raise_for_status()\n    return response.json()\n";
        let found = findings("services/client.py", Language::Python, source);
        assert_eq!(found.iter().map(|finding| finding.line).collect::<Vec<_>>(), [4, 6]);
    }

    #[test]
    fn flags_async_clients_and_nested_then_without_duplicates() {
        let py_source = "import httpx\nasync def load_user(url: str) -> object:\n    async with httpx.AsyncClient() as client:\n        resp = await client.get(url, timeout=5)\n        return resp.json()\ndef outer(url: str) -> object:\n    def inner() -> object:\n        res = httpx.get(url, timeout=5)\n        return res.json()\n    return inner()\n";
        let ts_source = "export function queryUser(url: string): Promise<unknown> {\n  return fetch(url).then((r) => r.json());\n}\nexport function outer(url: string): () => Promise<unknown> {\n  return async () => {\n    const res = await fetch(url);\n    return res.json();\n  };\n}\n";
        let mut found = findings("services/async_http.py", Language::Python, py_source);
        found.extend(findings("services/query.ts", Language::TypeScript, ts_source));
        let mut lines: Vec<usize> = found.iter().map(|finding| finding.line).collect();
        lines.sort_unstable();
        assert_eq!(lines, [2, 5, 7, 9]);
        assert_eq!(found.len(), 4);
    }

    #[test]
    fn flags_module_clients_as_patterns_and_annotated_params() {
        let source = "import aiohttp\nimport httpx\nshared = httpx.AsyncClient()\nasync def fetch_aio(url: str) -> object:\n    async with aiohttp.ClientSession(timeout=aiohttp.ClientTimeout(total=5)) as session:\n        async with session.get(url) as resp:\n            return await resp.json()\nasync def fetch_module(url: str) -> object:\n    r = await shared.get(url, timeout=5)\n    return r.json()\nasync def fetch_param(client: httpx.AsyncClient, url: str) -> object:\n    r = await client.get(url, timeout=5)\n    return r.json()\n";
        assert_eq!(
            findings("services/aio.py", Language::Python, source)
                .iter()
                .map(|finding| finding.line)
                .collect::<Vec<_>>(),
            [7, 10, 13]
        );
    }

    #[test]
    fn tests_are_exempt() {
        let source =
            "import httpx\ndef test_client() -> object:\n    resp = httpx.get('http://x')\n    return resp.json()\n";
        assert!(findings("tests/test_client.py", Language::Python, source).is_empty());
    }
}
