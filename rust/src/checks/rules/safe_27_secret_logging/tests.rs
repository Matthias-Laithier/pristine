use super::check_secret_logging;
use crate::checks::boundaries::data_flow::common::test_support::{finding_lines, parse_language as parse};
use crate::syntax::{Language, ParsedFile};

fn lines(parsed: &ParsedFile) -> Vec<usize> {
    finding_lines(parsed, check_secret_logging)
}

#[test]
fn flags_logging_secrets_and_env_maps() {
    let source = "import logging\n\
                  import os\n\
                  logger = logging.getLogger(__name__)\n\
                  def connect(user_password: str, token_count: int) -> None:\n\
                  \x20   logger.info('pwd=%s', user_password)\n\
                  \x20   logger.debug('env=%s', os.environ)\n\
                  \x20   logger.info('tokens=%d', token_count)\n";
    assert_eq!(lines(&parse("auth.py", source, Language::Python)), vec![5, 6]);
    let script = "export function connect(clientSecret: string, tokenCount: number): void {\n\
                  \x20 console.log('secret', clientSecret);\n\
                  \x20 console.error(process.env);\n\
                  \x20 console.info('count', tokenCount);\n\
                  }\n";
    assert_eq!(lines(&parse("auth.ts", script, Language::TypeScript)), vec![2, 3]);
}

#[test]
fn catches_objects_and_methods_while_exempting_redaction() {
    let source = "import logging\n\
                  import os\n\
                  logger = logging.getLogger(__name__)\n\
                  def log_cases(api_key: str, has_api_key: bool) -> None:\n\
                  \x20   logger.info('%s', api_key.strip())\n\
                  \x20   logger.info('%s', os.environ.copy())\n\
                  \x20   logger.info('redacted=%s', redact_password(api_key))\n\
                  \x20   logger.info('has=%s len=%d', has_api_key, len(api_key))\n\
                  \x20   logger.info('masked', extra={'password': '[REDACTED]'})\n";
    assert_eq!(lines(&parse("cases.py", source, Language::Python)), vec![5, 6]);
    let script = "export function logCases(apiKey: string, accessToken: string): void {\n\
                  \x20 console.log({ apiKey });\n\
                  \x20 console.log({ token: accessToken });\n\
                  \x20 console.log(apiKey.trim());\n\
                  \x20 console.log({ password: '[REDACTED]' });\n\
                  }\n";
    assert_eq!(lines(&parse("cases.ts", script, Language::TypeScript)), vec![2, 3, 4]);
}

#[test]
fn env_keys_spacing_and_metadata_exemptions() {
    let source = "import os\n\
                  def demo(password: str, api_key: object) -> None:\n\
                  \x20   print (password)\n\
                  \x20   print(os.environ['API_KEY'])\n\
                  \x20   print(os.environ.get('API_KEY'))\n\
                  \x20   print(os.environ['PORT'])\n\
                  \x20   print('PORT' in os.environ)\n\
                  \x20   print(api_key is not None)\n\
                  \x20   print(api_key.name, api_key.id, api_key.arn, api_key.key_id)\n\
                  \x20   print(lambda: password)\n";
    assert_eq!(lines(&parse("spacing.py", source, Language::Python)), vec![3, 4, 5]);
    let script = "export function demo(clientSecret: string, apiKey: { name: string; length: number }): void {\n\
                  \x20 console . log(clientSecret);\n\
                  \x20 console.log(process.env['API_KEY']);\n\
                  \x20 console.log(process.env['PORT']);\n\
                  \x20 console.log(Boolean(apiKey), typeof apiKey, apiKey.length, apiKey.name);\n\
                  \x20 console.log(() => clientSecret);\n\
                  }\n";
    assert_eq!(lines(&parse("spacing.ts", script, Language::TypeScript)), vec![2, 3]);
}

#[test]
fn rust_logging_macros_report_secrets_and_env_dumps() {
    let source = "fn production(password: &str, api_key: &str, credential: &str, bearer: &str, token_count: usize) {\n\
                  \x20   log::info!(\"password={}\", password);\n\
                  \x20   tracing::error!(%api_key);\n\
                  \x20   log::debug!(\"{:?}\", std::env::vars());\n\
                  \x20   tracing::warn!(\"credential={}\", credential);\n\
                  \x20   log::trace!(\"{}\", user.access_token);\n\
                  \x20   log::info!(\"{}\", bearer);\n\
                  \x20   log::info!(\"count={}\", token_count);\n\
                  \x20   log::info!(\"password\");\n\
                  \x20   log::info!(\"{}\", redact_password(password));\n\
                  \x20   log::info!(\"{}\", password.len());\n\
                  \x20   other::info!(\"{}\", password);\n\
                  }\n";
    assert_eq!(
        lines(&parse("src/auth.rs", source, Language::Rust)),
        vec![2, 3, 4, 5, 6, 7]
    );
}

#[test]
fn rust_sensitive_logging_test_scopes_are_exempt() {
    let source = "#[cfg(test)]\nmod tests {\n    fn helper() {\n        log::info!(\"{}\", password);\n        tracing::debug!(\"{:?}\", std::env::vars());\n    }\n}\n#[test]\nfn logging_test() { log::error!(\"{}\", api_key); }\n";
    assert!(lines(&parse("src/auth.rs", source, Language::Rust)).is_empty());
    let external = "fn helper() { tracing::info!(\"{}\", private_key); }\n";
    assert!(lines(&parse("tests/auth.rs", external, Language::Rust)).is_empty());
}
