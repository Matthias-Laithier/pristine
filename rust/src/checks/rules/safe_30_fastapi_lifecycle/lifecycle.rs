use super::background::route_findings;
use super::lifespan::lifespan_findings;
use super::orm::{ORM_TEXT, orm_return_findings};
use super::params::{LEGACY_TEXT, ParamInfo, depends_helper_findings, legacy_param_findings, parameter_info};
use super::routes::cors_and_events;
use super::routes::{http_exception_findings, no_content_return_findings};
use crate::checks::boundaries::backend::common::{
    Bindings, CALL, DECORATED, FUNCTION, Finding, FxHashSet, Heads, Language, LazyLock, Node, ParsedFile, Targets,
    children, decorator_expr, expr_callee, head, import_bindings, mentions, qualified_callee, sorted, tail, token_set,
};

static ROUTE_METHODS: LazyLock<Targets> =
    LazyLock::new(|| token_set("get post put patch delete options head api_route"));

struct Triggers {
    background: bool,
    upload: bool,
    events: bool,
    cors: bool,
    lifespan: bool,
    legacy: bool,
    route_extra: bool,
}

impl Triggers {
    fn detect(parsed: &ParsedFile) -> Option<Self> {
        let text = &parsed.text;
        let triggers = Self {
            background: text.contains("BackgroundTasks") && text.contains("add_task"),
            upload: text.contains("UploadFile") && text.contains("read"),
            events: text.contains("on_event") && text.contains("fastapi"),
            cors: text.contains("add_middleware") && text.contains("CORSMiddleware") && text.contains('*'),
            lifespan: text.contains("asynccontextmanager")
                && text.contains("yield")
                && (text.contains("lifespan") || text.contains("FastAPI")),
            legacy: text.contains("fastapi") && mentions(text, LEGACY_TEXT),
            route_extra: (text.contains("HTTPException") && text.contains("except"))
                || (text.contains("204") && text.contains("return"))
                || (text.contains("sqlalchemy") && text.contains("return") && mentions(text, ORM_TEXT)),
        };
        let triggered = triggers.events || triggers.cors || triggers.bodies();
        triggered.then_some(triggers)
    }

    fn bodies(&self) -> bool {
        self.background || self.upload || self.lifespan || self.legacy || self.route_extra
    }
}

pub fn check_fastapi_lifecycle(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || parsed.is_test {
        return Vec::new();
    }
    let Some(triggers) = Triggers::detect(parsed) else {
        return Vec::new();
    };
    let bindings = import_bindings(parsed);
    let mut route_ids = FxHashSet::default();
    let mut findings = cors_and_events(parsed, &bindings, triggers.events, triggers.cors);
    if triggers.bodies() && parsed.has_kind(DECORATED) {
        let roots = import_roots(&bindings, triggers.background);
        let context = Decorated {
            parsed,
            bindings: &bindings,
            roots: &roots,
        };
        for decorated in parsed.nodes_of(&[DECORATED]) {
            findings.extend(function_findings(&context, decorated, &mut route_ids));
        }
    }
    if triggers.legacy {
        findings.extend(depends_helper_findings(parsed, &bindings, &route_ids));
    }
    sorted(findings)
}

fn import_roots(bindings: &Bindings, has_background: bool) -> Heads {
    if !has_background {
        return Heads::default();
    }
    bindings.values().map(|target| head(target).to_string()).collect()
}

struct Decorated<'a> {
    parsed: &'a ParsedFile,
    bindings: &'a Bindings,
    roots: &'a Heads,
}

fn function_findings<'tree>(
    context: &Decorated<'_>,
    decorated: Node<'tree>,
    route_ids: &mut FxHashSet<usize>,
) -> Vec<Finding> {
    let Some((function, body)) = decorated_function(decorated) else {
        return Vec::new();
    };
    let (routes, is_context) = decorator_context(context.parsed, decorated, context.bindings);
    if routes.is_empty() && !is_context {
        return Vec::new();
    }
    let params = parameter_info(context.parsed, function);
    let mut findings = Vec::new();
    if !routes.is_empty() {
        route_ids.insert(function.start_byte());
        findings.extend(context.route_findings(function, body, &params, &routes));
    }
    if is_context && is_lifespan_app(context.parsed, function, &params) {
        findings.extend(lifespan_findings(context.parsed, body, context.bindings));
    }
    findings
}

impl Decorated<'_> {
    fn route_findings(
        &self,
        function: Node<'_>,
        body: Node<'_>,
        params: &[ParamInfo<'_, '_>],
        routes: &[Node<'_>],
    ) -> Vec<Finding> {
        let (parsed, bindings) = (self.parsed, self.bindings);
        let mut findings = route_findings(parsed, body, params, bindings, self.roots);
        findings.extend(http_exception_findings(parsed, body));
        findings.extend(legacy_param_findings(parsed, params, bindings));
        findings.extend(orm_return_findings(parsed, function, body, routes, params));
        findings.extend(no_content_return_findings(parsed, body, routes));
        findings
    }
}

fn decorated_function<'tree>(decorated: Node<'tree>) -> Option<(Node<'tree>, Node<'tree>)> {
    let function = decorated
        .child_by_field_name("definition")
        .filter(|function| function.kind() == FUNCTION)?;
    Some((function, function.child_by_field_name("body")?))
}

fn decorator_context<'tree>(
    parsed: &ParsedFile,
    decorated: Node<'tree>,
    bindings: &Bindings,
) -> (Vec<Node<'tree>>, bool) {
    let mut routes = Vec::new();
    let mut names: Heads = Heads::default();
    let decorators = children(decorated)
        .into_iter()
        .filter(|child| child.kind() == "decorator");
    for expr in decorators.filter_map(decorator_expr) {
        let raw = expr_callee(parsed, expr);
        if expr.kind() == CALL && raw.contains('.') && ROUTE_METHODS.contains(tail(&raw)) {
            routes.push(expr);
        }
        names.insert(tail(&raw).to_string());
        if let Some(qualified) = qualified_callee(&raw, bindings) {
            names.insert(qualified);
        }
    }
    let context = names.contains("asynccontextmanager") || names.contains("contextlib.asynccontextmanager");
    (routes, context)
}

fn is_lifespan_app(parsed: &ParsedFile, function: Node<'_>, params: &[ParamInfo<'_, '_>]) -> bool {
    parsed.function_name(function) == "lifespan" || params.iter().any(|param| param.types.contains("FastAPI"))
}
