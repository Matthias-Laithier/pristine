use super::check_task_ownership;
use crate::checks::boundaries::execution_a::common;
use crate::reports::findings::Finding;
use crate::reports::findings::Severity::Error;

const TASKS: &str = include_str!("../fixtures/tasks.txt");
const CANCELLATION: &str = include_str!("../fixtures/cancellation.txt");
const FORMATTED: &str = include_str!("../fixtures/formatted_cancellation.txt");
const OPERATIONS: &str = include_str!("../fixtures/script_operations.txt");

fn python(path: &str, source: &str) -> Vec<Finding> {
    common::run_python(check_task_ownership, path, source)
}

fn script(stem: &str, extension: &str, source: &str) -> Vec<Finding> {
    common::run_script(check_task_ownership, stem, extension, source)
}

#[test]
fn dropped_tasks_and_cancellations_are_errors() {
    common::assert_lines(&python("rates.py", TASKS), 7..=12, Error);
    let found = python("rates.py", CANCELLATION);
    common::assert_lines(&found, [8, 13, 17, 21], Error);
    assert_eq!(
        found[0].message,
        "'except asyncio.CancelledError' swallows the task's cancellation; re-raise it with a bare 'raise' after the cleanup"
    );
    let unimported = "async def refresh(asyncio):\n    asyncio.create_task(job())\n    try:\n        await job()\n    except asyncio.CancelledError:\n        pass\n";
    assert!(python("rates.py", unimported).is_empty());
    common::assert_lines(&python("rates.py", FORMATTED), [7, 11], Error);
    let unicode_alias = "from asyncio import create_task as task_é\nasync def run(coro):\n    task_é(coro())\n";
    common::assert_lines(&python("rates.py", unicode_alias), [3], Error);
}

#[test]
fn task_script_imports_reassignments_and_namespaces_are_resolved() {
    for extension in ["js", "ts", "tsx"] {
        let found = script("services/files", extension, OPERATIONS);
        assert_eq!(
            common::lines(&found),
            [(5, Error), (6, Error), (7, Error)],
            "{extension}"
        );
        assert_eq!(
            found[0].message,
            "'axios.get(...)' drops a known asynchronous operation; await, return, or retain and handle its promise"
        );
    }
    let types = "import type { readFile } from 'node:fs/promises';\nimport type fs from 'node:fs';\nasync function load(fs) {\n  fs.readFileSync('data');\n  readFile('data');\n  requests.get('url');\n}\n";
    assert!(script("services/files", "ts", types).is_empty());
    let reassigned = "import { type readFile, writeFile } from 'node:fs/promises';\nimport axios from 'axios';\naxios = replacement;\nfunction load() {\n  readFile('data');\n  writeFile('data', 'value');\n  axios.get('url');\n}\n";
    assert_eq!(common::line_numbers(&script("services/files", "ts", reassigned)), [6]);
    let namespace = "import * as files from 'node:fs';\nimport * as promises from 'node:fs/promises';\nconst load = async () => files.readFileSync('data');\nclass Store {\n  async load() { files.readFileSync('data'); promises.readFile('data'); }\n}\n";
    common::assert_lines(&script("services/files", "ts", namespace), [5], Error);
}
