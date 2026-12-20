use tree_sitter::Node;

use super::super::has_identifier;
use super::Bindings;
use super::trust::is_trusted;
use crate::syntax::python_calls::{import_bindings, keyword_values, positional_arguments};
use crate::syntax::{ParsedFile, line_of, named_children};

const EVAL_LENGTH: usize = 4;
const SHELL_FUNCTIONS: &[&str] = &[
    "os.system",
    "os.popen",
    "subprocess.getoutput",
    "subprocess.getstatusoutput",
    "asyncio.create_subprocess_shell",
];
pub(crate) const EVALUATING_BUILTINS: &[&str] = &["eval", "exec"];
const UNSAFE_DESERIALIZERS: &[&str] = &[
    "pickle.load",
    "pickle.loads",
    "yaml.unsafe_load",
    "yaml.unsafe_load_all",
];
const LOADER_DESERIALIZERS: &[&str] = &["yaml.load", "yaml.load_all"];
const UNSAFE_LOADERS: &[&str] = &[
    "Loader",
    "FullLoader",
    "UnsafeLoader",
    "CLoader",
    "CFullLoader",
    "CUnsafeLoader",
];
const SHELL_FIX: &str = "pass an argument list without a shell";
const EVAL_FIX: &str = "parse the value into data, such as with ast.literal_eval or json.loads";
const DESERIALIZER_FIX: &str = "load a data format such as JSON, or yaml.safe_load";

fn shell_or_eval_message(
    parsed: &ParsedFile,
    callee: &str,
    qualified: &str,
    arguments: &[Node<'_>],
    bindings: &Bindings,
) -> Option<String> {
    let sub_shell = if qualified.starts_with("subprocess.") {
        keyword_values(&parsed.text, arguments).get("shell").copied()
    } else {
        None
    };
    let shell = SHELL_FUNCTIONS.contains(&qualified)
        || sub_shell.is_some_and(|value| parsed.text_of(Some(value)) == Some("True"));
    let evaluates = EVALUATING_BUILTINS.contains(&callee) && qualified.is_empty();
    if !shell && !evaluates {
        return None;
    }
    let command = positional_arguments(arguments).first().copied()?;
    let context = if shell { "shell" } else { "eval" };
    if is_trusted(parsed, Some(command), bindings, context) {
        return None;
    }
    if shell {
        return Some(format!(
            "'{callee}' runs a shell command built from non-literal values; {SHELL_FIX}"
        ));
    }
    Some(format!("'{callee}' evaluates a non-literal value as code; {EVAL_FIX}"))
}

fn loader_message(parsed: &ParsedFile, callee: &str, qualified: &str, arguments: &[Node<'_>]) -> Option<String> {
    if !LOADER_DESERIALIZERS.contains(&qualified) {
        return None;
    }
    let positional = positional_arguments(arguments);
    let loader = keyword_values(&parsed.text, arguments)
        .get("Loader")
        .copied()
        .or_else(|| positional.get(1).copied());
    let unsafe_loader = loader.is_none_or(|loader| {
        parsed
            .text_of(Some(loader))
            .unwrap_or("")
            .rsplit('.')
            .next()
            .is_some_and(|tail| UNSAFE_LOADERS.contains(&tail))
    });
    unsafe_loader.then(|| format!("'{callee}' can construct arbitrary objects from its input; {DESERIALIZER_FIX}"))
}

pub(crate) fn call_injection(
    parsed: &ParsedFile,
    callee: &str,
    qualified: &str,
    arguments: &[Node<'_>],
    bindings: &Bindings,
) -> Option<String> {
    if let Some(message) = shell_or_eval_message(parsed, callee, qualified, arguments, bindings) {
        return Some(message);
    }
    if UNSAFE_DESERIALIZERS.contains(&qualified) {
        return Some(format!(
            "'{callee}' can construct arbitrary objects from its input; {DESERIALIZER_FIX}"
        ));
    }
    loader_message(parsed, callee, qualified, arguments)
}

fn eval_callee<'a>(parsed: &'a ParsedFile, node: Node<'_>, is_ascii: bool) -> Option<&'a str> {
    let function = node.named_child(0)?;
    if function.kind() != "identifier" {
        return None;
    }
    let callee = parsed.node_text(function);
    let sized = !is_ascii || function.end_byte() - function.start_byte() == EVAL_LENGTH;
    (sized && EVALUATING_BUILTINS.contains(&callee)).then_some(callee)
}

pub(crate) fn scan_eval_only(parsed: &ParsedFile, calls: &[Node<'_>], out: &mut Vec<(usize, String)>) {
    let text = &parsed.text;
    let is_ascii = parsed.is_ascii();
    if !has_identifier(text, "eval") && !has_identifier(text, "exec") {
        return;
    }
    let mut bindings: Option<Bindings> = None;
    for node in calls.iter().copied() {
        if is_ascii && text.as_bytes().get(node.start_byte()) != Some(&b'e') {
            continue;
        }
        let Some(callee) = eval_callee(parsed, node, is_ascii) else {
            continue;
        };
        let bindings = bindings.get_or_insert_with(|| import_bindings(parsed));
        if bindings.contains_key(callee) {
            continue;
        }
        let Some(arguments) = node.child_by_field_name("arguments") else {
            continue;
        };
        if let Some(message) = call_injection(parsed, callee, "", &named_children(arguments), bindings) {
            out.push((line_of(node), message));
        }
    }
}
