use super::check_security_hygiene;
use crate::checks::boundaries::data_flow::common::test_support::{
    finding_lines, parse, parse_rust, parse_ts as parse_script,
};
use crate::syntax::{Language, ParsedFile};

fn lines(parsed: &ParsedFile) -> Vec<usize> {
    finding_lines(parsed, check_security_hygiene)
}

#[test]
fn flags_python_hardcoded_secret_fallbacks() {
    let source = "import os\n\
                  from pydantic import SecretStr\n\
                  from pydantic_settings import BaseSettings\n\
                  KEY = os.getenv('JWT_SECRET', 'dev-secret')\n\
                  PWD = os.environ.get('DB_PASSWORD', 'changeme')\n\
                  ALT = os.getenv('API_KEY') or 'fallback'\n\
                  OK_EMPTY = os.getenv('API_KEY', '')\n\
                  OK_NONE = os.getenv('API_KEY', None)\n\
                  OK_PORT = os.getenv('PORT', '8000')\n\
                  class Settings(BaseSettings):\n\
                  \x20   secret_key: SecretStr = SecretStr('dev')\n\
                  \x20   jwt_secret: str = 'changeme'\n\
                  \x20   log_level: str = 'INFO'\n";
    assert_eq!(lines(&parse("config.py", source)), vec![4, 5, 6, 11, 12]);
}

#[test]
fn flags_script_hardcoded_secret_fallbacks() {
    let source = "export const jwtSecret = process.env.JWT_SECRET || 'dev-secret';\n\
                  export const apiKey = process.env.API_KEY ?? 'fallback-key';\n\
                  export const okEmpty = process.env.API_KEY ?? '';\n\
                  export const okPort = process.env.PORT || '3000';\n";
    assert_eq!(lines(&parse_script("config.ts", source)), vec![1, 2]);
}

#[test]
fn flags_python_raw_exception_and_traceback_exposure() {
    let source = "import traceback\n\
                  from fastapi import HTTPException, status\n\
                  from fastapi.responses import JSONResponse\n\
                  def run_job() -> None:\n\
                  \x20   try: raise ValueError('boom')\n\
                  \x20   except ValueError as err: raise HTTPException(status_code=500, detail=str(err)) from err\n\
                  def bad_gw() -> None:\n\
                  \x20   try: raise ValueError('up')\n\
                  \x20   except ValueError as err: raise HTTPException(status_code=status.HTTP_502_BAD_GATEWAY, detail=str(err))\n\
                  def broad_4xx() -> None:\n\
                  \x20   try: raise RuntimeError('db')\n\
                  \x20   except Exception as err: raise HTTPException(status_code=400, detail=str(err)) from err\n\
                  def repr_4xx() -> None:\n\
                  \x20   try: raise ValueError('bad')\n\
                  \x20   except ValueError as err: raise HTTPException(status_code=400, detail=repr(err)) from err\n\
                  def domain_4xx() -> None:\n\
                  \x20   try: raise ValueError('invalid email')\n\
                  \x20   except ValueError as err: raise HTTPException(status_code=400, detail=str(err)) from err\n\
                  def debug_view() -> JSONResponse:\n\
                  \x20   return JSONResponse({'trace': traceback.format_exc()}, status_code=500)\n\
                  def safe_view() -> None:\n\
                  \x20   try: raise ValueError('boom')\n\
                  \x20   except ValueError as err: raise HTTPException(status_code=500, detail='Internal error') from err\n";
    assert_eq!(lines(&parse("errors.py", source)), vec![6, 9, 12, 15, 20]);
}

#[test]
fn flags_script_raw_exception_and_stack_exposure() {
    let source = "export function handler(res: any, c: any): void {\n\
                  \x20 try { doWork(); } catch (err) {\n\
                  \x20   res.status(500).json({ error: err.message });\n\
                  \x20   res.status(400).json({ error: err.message });\n\
                  \x20   res.status(400).json({ stack: err.stack });\n\
                  \x20   c.json({ detail: String(err) }, 500);\n\
                  \x20   NextResponse.json({ detail: err.message }, { status: 502 });\n\
                  \x20 }\n\
                  }\n";
    assert_eq!(lines(&parse_script("errors.ts", source)), vec![3, 5, 6, 7]);
}

#[test]
fn flags_python_timing_comparison_and_randomness() {
    let source = "import hmac, random, secrets\n\
                  def verify(api_key: str, expected_signature: str, token: object, previous_access_token: str) -> bool:\n\
                  \x20   if api_key == 'hardcoded': return True\n\
                  \x20   if expected_signature != 'other': return False\n\
                  \x20   if token == None or len(api_key) == 32 or token.type == 'bearer': return False\n\
                  \x20   if token.access_token != previous_access_token: return False\n\
                  \x20   return hmac.compare_digest(api_key, expected_signature)\n\
                  def generate_csrf_token() -> str: return ''.join(random.choices('abcdef', k=16))\n\
                  def pick_color() -> str: return random.choice(['red', 'blue'])\n\
                  def safe_token() -> str: return secrets.token_urlsafe(32)\n";
    assert_eq!(lines(&parse("crypto.py", source)), vec![3, 4, 8]);
}

#[test]
fn flags_script_timing_comparison_and_randomness() {
    let source = "export function verify(webhookSecret: string, provided: string, token: any, options?: any): boolean {\n\
                  \x20 if (webhookSecret === provided) return true;\n\
                  \x20 if (webhookSecret === null || token === undefined || webhookSecret === '') return false;\n\
                  \x20 if (token.type === 'bearer' || typeof webhookSecret === 'string') return false;\n\
                  \x20 if (token.accessToken !== options?.staleAccessToken) return false;\n\
                  \x20 return false;\n\
                  }\n\
                  export function createSessionId(): string { return Math.random().toString(36); }\n\
                  export function rollDice(): number { return Math.floor(Math.random() * 6); }\n";
    assert_eq!(lines(&parse_script("crypto.ts", source)), vec![2, 8]);
}

#[test]
fn skips_timing_comparison_in_browser_client_files() {
    let comparison =
        "export function same(accessToken: string, expected: string): boolean { return accessToken !== expected; }\n";
    assert!(lines(&parse_script("apps/web/src/lib/auth/directSession.ts", comparison)).is_empty());
    assert!(lines(&parse_script("src/components/Login.tsx", comparison)).is_empty());
    assert_eq!(lines(&parse_script("server/auth.ts", comparison)), vec![1]);
}

#[test]
fn flags_python_unvalidated_path_traversal() {
    let source = "import os\n\
                  from pathlib import Path\n\
                  from fastapi import APIRouter\n\
                  router = APIRouter()\n\
                  BASE = Path('/srv/uploads')\n\
                  @router.get('/files/{name}')\n\
                  def read_unsafe(name: str) -> str: return (BASE / name).read_text()\n\
                  @router.get('/legacy/{name}')\n\
                  def read_legacy(name: str) -> str: return open(os.path.join('/srv/uploads', name)).read()\n\
                  @router.get('/safe/{name}')\n\
                  def read_safe(name: str) -> str:\n\
                  \x20   target = (BASE / name).resolve()\n\
                  \x20   if not target.is_relative_to(BASE.resolve()): raise ValueError('bad path')\n\
                  \x20   return target.read_text()\n";
    assert_eq!(lines(&parse("routes.py", source)), vec![7, 9]);
}

#[test]
fn flags_rust_hardcoded_secret_fallbacks_and_weak_hashes() {
    let source = concat!(
        "use std::env;\n",
        "fn config() {\n",
        "    let jwt_secret = env::var(\"JWT_SECRET\").unwrap_or(\"dev-secret\".to_string());\n",
        "    let api_key = std::env::var(\"API_KEY\").unwrap_or_else(|_| String::from(\"fallback-key\"));\n",
        "    let port = env::var(\"PORT\").unwrap_or(\"3000\".to_string());\n",
        "    let empty = env::var(\"API_KEY\").unwrap_or_default();\n",
        "}\n",
        "fn hash_password(password: &str) -> String {\n",
        "    let digest = md5::compute(password);\n",
        "    let other = sha1::Sha1::new();\n",
        "}\n",
        "fn cache_digest() -> String {\n",
        "    let cache = md5::compute(\"cache-key\");\n",
        "}\n",
    );
    assert_eq!(lines(&parse_rust("src/config.rs", source)), vec![3, 4, 9, 10]);
}

#[test]
fn exempts_rust_test_scopes_for_security_hygiene() {
    let tested = concat!(
        "fn load() { let _ = md5::compute(password); }\n",
        "#[cfg(test)]\nmod tests {\n",
        "    fn helper(password: &str) { let _ = md5::compute(password); }\n",
        "    fn config() { let _ = std::env::var(\"JWT_SECRET\").unwrap_or(\"dev-secret\"); }\n",
        "}\n",
        "#[test]\nfn unit_test(password: &str) { let _ = md5::compute(password); }\n",
        "#[tokio::test]\nasync fn async_test() { let _ = std::env::var(\"JWT_SECRET\").unwrap_or(\"dev-secret\"); }\n",
        "mod inner_tests {\n    #![cfg(test)]\n    fn inner_helper(password: &str) { let _ = md5::compute(password); }\n}\n",
        "#[cfg(any(test, feature = \"test-utils\"))]\nfn shared_prod(password: &str) { let _ = md5::compute(password); }\n",
    );
    assert_eq!(lines(&parse_rust("src/config.rs", tested)), vec![1, 16]);
}

#[test]
fn flags_script_unvalidated_path_traversal_and_exempts_tests() {
    let source = "import path from 'node:path';\n\
                  export function downloadUnsafe(req: any): string {\n\
                  \x20 const { file } = req.params;\n\
                  \x20 return path.join('/srv/uploads', file);\n\
                  }\n\
                  export function downloadSafe(req: any): string {\n\
                  \x20 const target = path.resolve('/srv/uploads', req.params.file);\n\
                  \x20 if (!target.startsWith('/srv/uploads/')) throw new Error('bad');\n\
                  \x20 return target;\n\
                  }\n";
    assert_eq!(lines(&parse_script("routes.ts", source)), vec![4]);
    let test = ParsedFile::parse(
        "conftest.py".to_string(),
        Language::Python,
        "import os\nKEY = os.getenv('JWT_SECRET', 'test-only')\n".to_string(),
        true,
    )
    .expect("parse");
    assert!(check_security_hygiene(&test).is_empty());
}
