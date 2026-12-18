pub(super) const READS: &str = "import os\n\
from os import environ, getenv\n\
\n\
\n\
def payment_term_days():\n\
    return int(os.environ.get(\"PAYMENT_TERM_DAYS\", \"30\"))\n\
\n\
\n\
def billing_region():\n\
    return os.environ[\"BILLING_REGION\"] or getenv(\"FALLBACK_REGION\")\n\
\n\
\n\
def invoice_bucket():\n\
    return environ.get(\"INVOICE_BUCKET\")\n";
pub(super) const READ_ONE: &str = "import os\n\
\n\
\n\
def payment_term_days():\n\
    return int(os.environ[\"PAYMENT_TERM_DAYS\"])\n";
pub(super) const WRITES_EXEMPT: &str = "import os\n\
                  \n\
                  \n\
                  def child_environment(names):\n\
                  \x20   return {name: os.environ[name] for name in names}\n\
                  \n\
                  \n\
                  def subprocess_path(tool_directory):\n\
                  \x20   return f\"{tool_directory}{os.pathsep}{os.environ.get('PATH', '')}\"\n\
                  \n\
                  \n\
                  def enable_billing_debug():\n\
                  \x20   os.environ[\"BILLING_DEBUG\"] = \"1\"\n\
                  \x20   del os.environ[\"BILLING_TRACE\"]\n\
                  \n\
                  \n\
                  def pytest_configure(config):\n\
                  \x20   config.billing_region = os.environ[\"BILLING_REGION\"]\n";
pub(super) const SETTINGS_CLASSES: &str = "import os\n\
                  \n\
                  from pydantic_settings import BaseSettings\n\
                  \n\
                  \n\
                  class ServiceSettings(BaseSettings):\n\
                  \x20   region: str\n\
                  \n\
                  \n\
                  class BillingSettings(ServiceSettings):\n\
                  \x20   payment_term_days: int\n\
                  \n\
                  \n\
                  def legacy_region():\n\
                  \x20   return os.environ[\"BILLING_REGION\"]\n";
pub(super) const CONSTANT_KEYS: &str = "import os\n\
                  \n\
                  REGION_VARIABLE = \"BILLING_REGION\"\n\
                  \n\
                  \n\
                  def billing_region():\n\
                  \x20   return os.environ[REGION_VARIABLE]\n\
                  \n\
                  \n\
                  def invoice_bucket(bucket_variable):\n\
                  \x20   return os.environ[bucket_variable]\n";
pub(super) const RUST_READS: &str = "fn production(name: &str) {\n\
                  \x20   let app = std::env::var(\"APP_KEY\");\n\
                  \x20   let app_os = std::env::var_os(\"APP_OS\");\n\
                  \x20   let short = env::var(\"SHORT_KEY\");\n\
                  \x20   let short_os = env::var_os(\"SHORT_OS\");\n\
                  \x20   let all = std::env::vars();\n\
                  \x20   let all_os = std::env::vars_os();\n\
                  \x20   let raw = std::env::var(r#\"RAW_KEY\"#);\n\
                  \x20   let absolute = ::std::env::var(\"ABSOLUTE_KEY\");\n\
                  \x20   let pristine = std::env::var(\"PRISTINE_API_KEY\");\n\
                  \x20   let home = std::env::var(\"HOME\");\n\
                  \x20   let path = env::var(\"PATH\");\n\
                  \x20   let color = std::env::var(\"COLORTERM\");\n\
                  \x20   let log = std::env::var(\"RUST_LOG\");\n\
                  \x20   let backtrace = std::env::var(\"RUST_BACKTRACE\");\n\
                  \x20   let cargo = std::env::var(\"CARGO_PKG_VERSION\");\n\
                  \x20   let dynamic = std::env::var(name);\n\
                  \x20   let other = other::env::var(\"OTHER_KEY\");\n\
                  }\n";
pub(super) const RUST_EXEMPT: &str = "fn load() { std::env::var(\"APP_KEY\"); }\n";
pub(super) const RUST_INLINE: &str = "mod services {\n\
                  \x20   fn hidden() { env::var(\"APP_KEY\"); }\n\
                  }\n\
                  #[cfg(test)]\n\
                  mod tests {\n\
                  \x20   fn hidden() { std::env::var(\"TEST_KEY\"); }\n\
                  }\n\
                  #[cfg(test)]\n\
                  fn test_helper() { env::var(\"TEST_FN_KEY\"); }\n\
                  #[test]\n\
                  fn test_function() { env::var(\"TEST_ATTR_KEY\"); }\n\
                  fn visible() {\n\
                  \x20   env::var(\"VISIBLE_KEY\");\n\
                  }\n\
                  mod config { fn hidden() { env::var(\"CONFIG_KEY\"); } }\n\
                  mod settings { fn hidden() { env::var(\"SETTINGS_KEY\"); } }\n";
