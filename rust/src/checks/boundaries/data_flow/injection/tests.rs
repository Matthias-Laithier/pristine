use super::*;
use crate::checks::boundaries::data_flow::common::test_support::{finding_lines, parse, parse_rust, parse_script};

fn lines(parsed: &ParsedFile) -> Vec<usize> {
    finding_lines(parsed, check_injection)
}

#[test]
fn python_sql_built_from_values() {
    let source = "from psycopg2.extensions import quote_ident\n\
                  from sqlalchemy import text\n\
                  cursor.execute(f\"SELECT * FROM invoices WHERE id = {invoice_id}\")\n\
                  cursor.execute(\"SELECT * FROM invoices WHERE id = %s\" % invoice_id)\n\
                  cursor.execute(\"DELETE FROM invoices WHERE id = {}\".format(invoice_id))\n\
                  session.execute(text(\"UPDATE invoices SET paid = 1 WHERE id = \" + invoice_id))\n\
                  cursor.execute(\"SELECT * FROM invoices WHERE id = %s\", (invoice_id,))\n\
                  cursor.execute(f\"SELECT * FROM {INVOICES_TABLE} ORDER BY {SORT_COLUMNS[sort_key]}\")\n\
                  cursor.execute(f\"DROP DATABASE {quote_ident(database_name)}\")\n\
                  runner.execute(f\"deploy {release}\")\n\
                  cursor.execute(f\"SELECT * FROM invoices WHERE number = '{request.GET['number']}'\")\n\
                  cursor.execute(f\"SELECT * FROM invoices WHERE number = '{unquote(number)}'\")\n\
                  for table in (\"invoices\", \"refunds\"):\n\
                  \x20   cursor.execute(f\"DELETE FROM {table}\")\n\
                  placeholders = \", \".join([\"%s\"] * len(invoice_ids))\n\
                  cursor.execute(f\"SELECT * FROM invoices WHERE id IN ({placeholders})\", invoice_ids)\n\
                  cursor.execute(f\"SELECT * FROM invoices WHERE id IN ({', '.join(['%s'] * len(invoice_ids))})\", invoice_ids)\n";
    assert_eq!(lines(&parse("invoices.py", source)), vec![3, 4, 5, 6, 11, 12]);
}

#[test]
fn python_trust_comes_from_escaping_apis() {
    let source = "def quote_schema(bind, schema):\n\
                  \x20   preparer = bind.dialect.identifier_preparer\n\
                  \x20   return preparer.quote_schema(schema)\n\
                  \n\
                  def escape_identifier(name):\n\
                  \x20   return '\"' + name + '\"'\n\
                  \n\
                  def drop_schema(bind, cursor, schema, placeholder_label):\n\
                  \x20   cursor.execute(f\"DROP SCHEMA {quote_schema(bind, schema)}\")\n\
                  \x20   cursor.execute(f\"DROP SCHEMA {escape_identifier(schema)}\")\n\
                  \x20   cursor.execute(f\"SELECT * FROM labels WHERE name = '{placeholder_label}'\")\n\
                  \x20   escaped = schema\n\
                  \x20   cursor.execute(f\"DROP SCHEMA {escaped}\")\n\
                  \x20   clauses = [\"deleted_at IS NULL\"]\n\
                  \x20   clauses.append(f\"name = '{placeholder_label}'\")\n\
                  \x20   cursor.execute(f\"SELECT * FROM labels WHERE {' AND '.join(clauses)}\")\n\
                  \x20   literal_clauses = [\"deleted_at IS NULL\"]\n\
                  \x20   literal_clauses.append(\"archived = false\")\n\
                  \x20   cursor.execute(f\"SELECT * FROM labels WHERE {' AND '.join(literal_clauses)}\")\n";
    assert_eq!(lines(&parse("schemas.py", source)), vec![10, 11, 13, 16]);
}

#[test]
fn python_shell_eval_and_deserialization() {
    let source = "import os\n\
                  import pickle\n\
                  import subprocess\n\
                  import yaml\n\
                  subprocess.run(f\"git log {branch}\", shell=True)\n\
                  subprocess.run([\"git\", \"log\", branch])\n\
                  subprocess.run(\"git status\", shell=True)\n\
                  os.system(\"rm -rf \" + directory)\n\
                  eval(expression)\n\
                  eval(\"1 + 1\")\n\
                  pickle.loads(payload)\n\
                  yaml.load(stream)\n\
                  yaml.load(stream, Loader=yaml.SafeLoader)\n\
                  yaml.load(stream, Loader=yaml.FullLoader)\n\
                  model.eval()\n";
    assert_eq!(lines(&parse("jobs.py", source)), vec![5, 8, 9, 11, 12, 14]);
}

#[test]
fn script_markup_processes_and_raw_queries() {
    let source = "import { exec as run, execFile } from \"node:child_process\";\n\
                  import DOMPurify from \"dompurify\";\n\
                  const themeScript = `document.documentElement.dataset.theme = \"dark\"`;\n\
                  const { execSync } = require(\"child_process\");\n\
                  run(`git log ${branch}`);\n\
                  execSync(\"git status\");\n\
                  execSync(`git log ${BRANCH}`);\n\
                  execFile(\"git\", [\"log\", branch]);\n\
                  pattern.exec(`${text}`);\n\
                  element.innerHTML = comment.body;\n\
                  element.innerHTML = \"\";\n\
                  element.innerHTML = DOMPurify.sanitize(comment.body);\n\
                  const view = <div dangerouslySetInnerHTML={{ __html: comment.body }} />;\n\
                  const safe = <div dangerouslySetInnerHTML={{ __html: themeScript }} />;\n\
                  await prisma.$queryRawUnsafe(`SELECT * FROM invoices WHERE id = ${invoiceId}`);\n\
                  await prisma.$queryRawUnsafe(\"SELECT * FROM invoices WHERE id = $1\", invoiceId);\n\
                  eval(expression);\n\
                  new Function(\"total\", body);\n\
                  const placeholders = invoiceIds.map(() => \"?\").join(\", \");\n\
                  await prisma.$queryRawUnsafe(`SELECT * FROM invoices WHERE id IN (${placeholders})`, ...invoiceIds);\n\
                  const sanitizedBody = comment.body;\n\
                  element.innerHTML = sanitizedBody;\n\
                  element.innerHTML = sanitize(comment.body);\n";
    assert_eq!(
        lines(&parse_script("invoices.tsx", source)),
        vec![5, 10, 13, 15, 17, 18, 22, 23]
    );
}

#[test]
fn a_comprehension_reusing_its_loop_name_is_resolved_without_recursion() {
    let source = "def total(calls):\n\
                  \x20   for call in (call for call in calls):\n\
                  \x20       cursor.execute(f\"SELECT * FROM invoices WHERE id = {call}\")\n";
    assert_eq!(lines(&parse("billing.py", source)), vec![3]);
}

#[test]
fn rust_sql_format_queries_are_errors() {
    let source = "fn queries(pool: &Pool, id: i64) {\n\
        \x20   sqlx::query(&format!(\"SELECT * FROM users WHERE id = {}\", id));\n\
        \x20   pool.execute(format!(\"UPDATE users SET active = true WHERE id = {}\", id));\n\
        \x20   pool.query_as(format!(\"DELETE FROM users WHERE id = {}\", id));\n\
        \x20   pool.query(format!(\"INSERT INTO logs VALUES ({})\", id));\n\
        \x20   sqlx::query(\"SELECT * FROM users WHERE id = ?\");\n\
        \x20   pool.execute(format!(\"hello {}\", id));\n\
        \x20   pool.execute(query);\n\
        }\n";
    assert_eq!(lines(&parse_rust("src/queries.rs", source)), vec![2, 3, 4, 5]);
}

#[test]
fn rust_dynamic_shell_chains_are_errors() {
    let source = "fn run(input: &str) {\n\
        \x20   Command::new(\"sh\").arg(\"-c\").arg(format!(\"echo {}\", input));\n\
        \x20   std::process::Command::new(\"/bin/bash\")\n\
        \x20       .arg(format!(\"echo {}\", input))\n\
        \x20       .arg(\"-c\")\n\
        \x20       .spawn();\n\
        \x20   Command::new(\"bash\").arg(\"-c\").arg(\"echo static\");\n\
        \x20   Command::new(\"sh\").arg(\"-c\").arg(input);\n\
        \x20   Command::new(\"program\").arg(\"-c\").arg(input);\n\
        \x20   Command::new(\"sh\").arg(\"-c\");\n\
        }\n";
    assert_eq!(lines(&parse_rust("src/commands.rs", source)), vec![2, 3, 8]);
}

#[test]
fn rust_injection_test_scopes_are_exempt() {
    let source = "#[cfg(test)]\nmod tests {\n    fn helper() {\n        sqlx::query(&format!(\"SELECT * FROM users WHERE id = {}\", id));\n        Command::new(\"sh\").arg(\"-c\").arg(input);\n    }\n}\n#[test]\nfn injection_test() { pool.execute(format!(\"DROP TABLE {}\", table)); }\n";
    assert!(lines(&parse_rust("src/injection.rs", source)).is_empty());
    assert!(
        lines(&parse_rust(
            "tests/injection.rs",
            "fn helper() { Command::new(\"bash\").arg(\"-c\").arg(input); }\n"
        ))
        .is_empty()
    );
}
