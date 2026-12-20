use crate::syntax::parsing::typed_subtree_nodes;
use crate::syntax::python_scopes::is_method;

use super::settings::{imported_settings_classes, route_usage_names, settings_instantiation};
use crate::checks::boundaries::backend::common::{
    Bindings, FUNCTION, Finding, Heads, LazyLock, Names, Node, ParsedFile, Targets, error, line_of, mentions, text,
    token_set,
};
use crate::checks::boundaries::backend::decorators::has_cache_decorator;

static PROVIDERS: LazyLock<Targets> = LazyLock::new(|| token_set("get_settings get_config load_settings"));
static PROVIDER_TEXT: &[&str] = &["get_settings", "get_config", "load_settings"];

type ProviderTargets<'a, 'b> = (&'b Names<'a>, &'b Names<'a>, &'b Heads);

pub fn provider_findings<F>(
    parsed: &ParsedFile,
    check_id: &str,
    bindings: &Bindings,
    local_settings: &Names<'_>,
    is_route: F,
) -> Vec<Finding>
where
    F: Fn(Node<'_>) -> bool,
{
    if !parsed.text.contains("def") {
        return Vec::new();
    }
    let imported = imported_settings_classes(parsed);
    if local_settings.is_empty() && (imported.is_empty() || !mentions(&parsed.text, PROVIDER_TEXT)) {
        return Vec::new();
    }
    let used = route_usage_names(parsed, &is_route);
    let targets = (local_settings, &imported, &used);
    typed_subtree_nodes(parsed.root(), &[FUNCTION])
        .into_iter()
        .filter(|function| !is_method(*function) && !is_route(*function))
        .filter(|function| !has_cache_decorator(parsed, *function, bindings))
        .filter_map(|function| uncached_provider_finding(parsed, check_id, function, targets))
        .collect()
}

fn uncached_provider_finding(
    parsed: &ParsedFile,
    check_id: &str,
    function: Node<'_>,
    targets: ProviderTargets<'_, '_>,
) -> Option<Finding> {
    let (local, imported, used) = targets;
    let body = function.child_by_field_name("body")?;
    let name = text(parsed, function.child_by_field_name("name"));
    let hit = local_provider_hit(parsed, body, name, local, used)
        .or_else(|| imported_provider_hit(parsed, body, name, imported, used))?;
    Some(provider_finding(parsed, check_id, function, name, &hit))
}

fn local_provider_hit(
    parsed: &ParsedFile,
    body: Node<'_>,
    function_name: &str,
    local_settings: &Names<'_>,
    used: &Heads,
) -> Option<String> {
    if local_settings.is_empty() {
        return None;
    }
    let (hit, returns_local) = settings_instantiation(parsed, body, local_settings);
    let provider = returns_local || PROVIDERS.contains(function_name) || used.contains(function_name);
    hit.filter(|_| provider)
}

fn imported_provider_hit(
    parsed: &ParsedFile,
    body: Node<'_>,
    function_name: &str,
    imported: &Names<'_>,
    used: &Heads,
) -> Option<String> {
    let named = PROVIDERS.contains(function_name) && used.contains(function_name) && !imported.is_empty();
    if !named {
        return None;
    }
    settings_instantiation(parsed, body, imported).0
}

fn provider_finding(
    parsed: &ParsedFile,
    check_id: &str,
    function: Node<'_>,
    function_name: &str,
    settings_name: &str,
) -> Finding {
    error(
        parsed,
        line_of(function),
        check_id,
        format!(
            "uncached settings provider '{function_name}' instantiates '{settings_name}()' on every call; decorate with @lru_cache so .env is parsed once"
        ),
    )
}
