use super::calls::{
    ASYNC_SESSIONMAKERS, ENGINES, RELATIONSHIPS, SA_TEXT, is_implicit_lazy, is_non_pooled, is_sa_call, is_sa_import,
    is_sqlite_url, is_write_only_relationship, resolved_tail,
};
use super::queries::{repository_commit_findings, unbounded_route_all_findings};
use crate::checks::boundaries::backend::common::{
    Bindings, CALL, Finding, Heads, Keywords, Language, Node, ParsedFile, SQLALCHEMY_CHECK_ID, callee, children, error,
    head, import_bindings, keyword_values, line_of, mentions, qualified_callee, sorted, warning,
};

const SESSIONMAKER_MESSAGE: &str = "'{call}()' without 'expire_on_commit=False' causes MissingGreenlet on post-commit attribute access; pass expire_on_commit=False";
const ENGINE_MESSAGE: &str =
    "'{call}()' missing 'pool_pre_ping=True' can fail on stale pooled connections; pass pool_pre_ping=True";
const RELATIONSHIP_MESSAGE: &str =
    "'{call}()' uses implicit lazy loading; specify explicit lazy='raise', 'selectin', 'joined', or 'noload'";

struct SaCtx<'a> {
    parsed: &'a ParsedFile,
    bindings: &'a Bindings,
    heads: &'a Heads,
    has_asyncio: bool,
}

pub fn check_sqlalchemy_async(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || parsed.is_test {
        return Vec::new();
    }
    let mut findings = core_findings(parsed);
    findings.extend(unbounded_route_all_findings(parsed, SQLALCHEMY_CHECK_ID));
    findings.extend(repository_commit_findings(parsed, SQLALCHEMY_CHECK_ID));
    sorted(findings)
}

fn core_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.text.contains("sqlalchemy") || !parsed.has_kind(CALL) || !mentions(&parsed.text, SA_TEXT) {
        return Vec::new();
    }
    let bindings = import_bindings(parsed);
    let heads: Heads = bindings
        .iter()
        .filter(|(_, target)| is_sa_import(target))
        .map(|(name, _)| name.clone())
        .collect();
    if heads.is_empty() {
        return Vec::new();
    }
    let ctx = SaCtx {
        parsed,
        bindings: &bindings,
        heads: &heads,
        has_asyncio: uses_asyncio_relationship(parsed),
    };
    parsed
        .nodes_of(&[CALL])
        .into_iter()
        .filter_map(|call| ctx.call_finding(call))
        .collect()
}

fn uses_asyncio_relationship(parsed: &ParsedFile) -> bool {
    if !parsed.text.contains("relationship") || !parsed.text.contains("sqlalchemy.ext.asyncio") {
        return false;
    }
    let imports = parsed.nodes_of(&["import_statement", "import_from_statement"]);
    imports
        .into_iter()
        .any(|node| parsed.node_text(node).contains("sqlalchemy.ext.asyncio"))
}

impl SaCtx<'_> {
    fn call_finding(&self, call: Node<'_>) -> Option<Finding> {
        let (parsed, bindings) = (self.parsed, self.bindings);
        let raw = callee(parsed, call);
        if !self.heads.contains(head(&raw)) {
            return None;
        }
        let qualified = qualified_callee(&raw, bindings).filter(|qualified| is_sa_call(qualified))?;
        let args = children(call.child_by_field_name("arguments")?);
        if args.iter().any(|arg| arg.kind() == "dictionary_splat") {
            return None;
        }
        let keywords = keyword_values(parsed, &args);
        if RELATIONSHIPS.contains(qualified.as_str()) {
            return self.relationship_finding(call, &raw, &keywords);
        }
        if ENGINES.contains(qualified.as_str()) {
            return self.engine_finding(call, &raw, &args, &keywords);
        }
        self.sessionmaker_finding(call, &raw, &qualified, &keywords)
    }

    fn relationship_finding(&self, call: Node<'_>, raw: &str, keywords: &Keywords<'_, '_>) -> Option<Finding> {
        let lazy = keywords.get("lazy").copied();
        if !is_implicit_lazy(self.parsed, lazy) || is_write_only_relationship(self.parsed, call, self.bindings) {
            return None;
        }
        let message = RELATIONSHIP_MESSAGE.replace("{call}", raw);
        let line = line_of(call);
        Some(if self.has_asyncio {
            error(self.parsed, line, SQLALCHEMY_CHECK_ID, message)
        } else {
            warning(self.parsed, line, SQLALCHEMY_CHECK_ID, message)
        })
    }

    fn engine_finding(
        &self,
        call: Node<'_>,
        raw: &str,
        args: &[Node<'_>],
        keywords: &Keywords<'_, '_>,
    ) -> Option<Finding> {
        let poolclass = keywords.get("poolclass").copied();
        if is_sqlite_url(self.parsed, args, keywords)
            || poolclass.is_some_and(|pool| is_non_pooled(self.parsed, pool, self.bindings))
        {
            return None;
        }
        let pre_ping = keywords
            .get("pool_pre_ping")
            .is_some_and(|pre_ping| pre_ping.kind() == "true");
        (!pre_ping).then(|| {
            let message = ENGINE_MESSAGE.replace("{call}", raw);
            warning(self.parsed, line_of(call), SQLALCHEMY_CHECK_ID, message)
        })
    }

    fn sessionmaker_finding(
        &self,
        call: Node<'_>,
        raw: &str,
        qualified: &str,
        keywords: &Keywords<'_, '_>,
    ) -> Option<Finding> {
        if !ASYNC_SESSIONMAKERS.contains(qualified) {
            let class = keywords.get("class_").copied()?;
            if resolved_tail(self.parsed, class, self.bindings) != "AsyncSession" {
                return None;
            }
        }
        let expire = keywords
            .get("expire_on_commit")
            .is_some_and(|expire| expire.kind() == "false");
        (!expire).then(|| {
            let message = SESSIONMAKER_MESSAGE.replace("{call}", raw);
            error(self.parsed, line_of(call), SQLALCHEMY_CHECK_ID, message)
        })
    }
}
