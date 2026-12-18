use super::check_test_backdoors;
use crate::checks::boundaries::data_flow::common::test_support::{finding_lines, parse, parse_ts as parse_script};
use crate::syntax::ParsedFile;

const PY_BACKDOOR_SOURCE: &str = "import os\n\
                                 import sys\n\
                                 def authenticate() -> bool:\n\
                                 \x20   if 'pytest' in sys.modules:\n\
                                 \x20       return True\n\
                                 \x20   if 'unittest' in sys.modules or '_pytest' in sys.modules:\n\
                                 \x20       return True\n\
                                 \x20   if os.getenv('PYTEST_CURRENT_TEST'):\n\
                                 \x20       return True\n\
                                 \x20   if os.environ.get('TEST_MODE') or os.environ['TESTING']:\n\
                                 \x20       return True\n\
                                 \x20   if os.getenv('APP_ENV') == 'test':\n\
                                 \x20       return True\n\
                                 \x20   if os.environ.get('ENVIRONMENT', '').lower() == 'testing':\n\
                                 \x20       return True\n\
                                 \x20   return False\n";

const SCRIPT_BACKDOOR_SOURCE: &str = "export function shouldBypass(): boolean {\n\
                                       \x20 if (process.env.NODE_ENV === 'test') return true;\n\
                                       \x20 if (process.env.NODE_ENV !== 'test') console.info('prod');\n\
                                       \x20 if (import.meta.env.MODE === 'test') return true;\n\
                                       \x20 if (process.env.VITEST || process.env.JEST_WORKER_ID) return true;\n\
                                       \x20 if (process.env.TESTING || process.env.TEST_MODE) return true;\n\
                                       \x20 if (import.meta.env.VITEST || globalThis.__TEST__) return true;\n\
                                       \x20 return false;\n\
                                       }\n";

const PRODUCTION_SOURCE: &str = "import os\n\
                                 import sys\n\
                                 def is_prod() -> bool:\n\
                                 \x20   if 'json' in sys.modules:\n\
                                 \x20       return os.getenv('APP_ENV') == 'production'\n\
                                 \x20   return False\n";

fn lines(parsed: &ParsedFile) -> Vec<usize> {
    finding_lines(parsed, check_test_backdoors)
}

#[test]
fn flags_python_test_runtime_backdoors() {
    assert_eq!(lines(&parse("auth.py", PY_BACKDOOR_SOURCE)), vec![4, 6, 8, 10, 12, 14]);
}

#[test]
fn flags_script_test_runtime_backdoors() {
    assert_eq!(
        lines(&parse_script("bypass.ts", SCRIPT_BACKDOOR_SOURCE)),
        vec![2, 3, 4, 5, 6, 7]
    );
}

#[test]
fn exempts_production_non_test_envs_and_test_files() {
    assert!(lines(&parse("prod.py", PRODUCTION_SOURCE)).is_empty());
    let dts = "declare const flag: typeof globalThis.__TEST__;\n";
    assert!(lines(&parse_script("types.d.ts", dts)).is_empty());
}
