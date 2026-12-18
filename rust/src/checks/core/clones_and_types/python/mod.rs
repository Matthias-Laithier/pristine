pub(super) mod clone;
pub(super) mod structural;

use tree_sitter::Node;

use super::python_dump::{decorator_expressions, expression_name};

pub(super) const EXEMPT_DECORATORS: &[&str] = &["overload", "abstractmethod"];

pub(super) fn exempt_decorator(text: &str, wrapper: Option<Node<'_>>) -> bool {
    let Some(wrapper) = wrapper else {
        return false;
    };
    decorator_expressions(wrapper).into_iter().any(|decorator| {
        expression_name(text, decorator).is_some_and(|name| EXEMPT_DECORATORS.contains(&name.as_str()))
    })
}
