use std::env;

#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub cache_dir: Option<String>,
    pub grammar_cache_dir: Option<String>,
}

impl Settings {
    pub fn from_env() -> Self {
        Self {
            cache_dir: env::var("PRISTINE_CACHE_DIR").ok(),
            grammar_cache_dir: env::var("TREE_SITTER_LANGUAGE_PACK_CACHE_DIR")
                .ok()
                .or_else(|| env::var("TSLP_CACHE_DIR").ok()),
        }
    }
}
