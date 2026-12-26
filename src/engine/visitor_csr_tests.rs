use std::collections::HashSet;

use crate::checks::definitions::{FileVisitor, NodeVisitor};
use crate::checks::registry::file_visitors_for;
use crate::syntax::{Language, ParsedFile};

type Case = (Language, &'static str, bool, &'static str);
type Offenders = Vec<(Language, &'static str)>;

const PY_SRC: &str = "\
import os, logging, httpx, asyncio
async def load(url): return await httpx.get(url, timeout=None)
async def run(x, api_key):
    logging.info(api_key)
    eval(x)
    items = await load('https://example.com')
    await asyncio.gather(*[load(i) for i in items])
    _ = os.environ
    return f'SELECT {x}'
";

const PY_TEST: &str = "\
import pytest, unittest
@pytest.mark.skip(reason='x')
def test_a():
    pass
@unittest.skip('x')
def test_b():
    pytest.skip('y')
";

const TS_SRC: &str = "\
import fs from 'node:fs';
import axios from 'axios';
import { loadItems } from './api';
export async function run(x: string, apiKey: string) {
    console.log(apiKey);
    const items = await loadItems();
    await Promise.all(items.map(async (i: string) => fetch(i)));
    await axios.get('https://example.com');
    fs.readFileSync(x);
    eval(x);
}
";

const TS_TEST: &str = "\
import { it, test } from 'vitest';
it.skip('a', () => {});
test.skip('b', () => {});
test.only('c', () => {});
";

const TSX_SRC: &str = "\
import React, { useState, useEffect, useCallback } from 'react';
import { readFileSync } from 'fs';
export function View({ ok, html, apiKey }: { ok: boolean; html: string; apiKey: string }) {
    if (ok) {
        const [v] = useState(0);
        useEffect(() => { console.log(apiKey, v); }, [v]);
    }
    const cb = useCallback(() => { fetch('https://example.com'); readFileSync('a'); }, []);
    return <div onClick={cb} dangerouslySetInnerHTML={{ __html: html }} />;
}
";

const JS_SRC: &str = "\
import { exec } from 'child_process';
import { loadItems } from './api';
export async function run(cmd, secret) {
    console.log(secret);
    exec(cmd);
    const items = await loadItems();
    await Promise.all(items.map(async (i) => fetch(i)));
}
";

const JS_TEST: &str = "\
it.skip('a', () => {});
test.skip('b', () => {});
";

const RS_SRC: &str = "\
use reqwest::Client;
async fn run(api_key: &str, url: &str, urls: Vec<String>) {
    tracing::info!(api_key = %api_key, \"hi\");
    let _ = Client::new().get(url).send().await;
    let _ = futures::future::join_all(urls.into_iter().map(|u| Client::new().get(u).send())).await;
    let _ = std::fs::read_to_string(\"a\");
    let _ = std::process::Command::new(\"sh\").arg(\"-c\").arg(url);
}
";

const RS_TEST: &str = "\
#[test]
#[ignore]
fn skipped() {
    assert_eq!(1, 1);
}
";

const CASES: &[Case] = &[
    (Language::Python, "a.py", false, PY_SRC),
    (Language::Python, "test_a.py", true, PY_TEST),
    (Language::TypeScript, "a.ts", false, TS_SRC),
    (Language::TypeScript, "a.test.ts", true, TS_TEST),
    (Language::Tsx, "a.tsx", false, TSX_SRC),
    (Language::JavaScript, "a.js", false, JS_SRC),
    (Language::JavaScript, "a.test.js", true, JS_TEST),
    (Language::Rust, "a.rs", false, RS_SRC),
    (Language::Rust, "tests/a_test.rs", true, RS_TEST),
];

fn walk_visit<'a>(parsed: &'a ParsedFile, kinds: &HashSet<&'static str>, visitor: &mut dyn FileVisitor<'a>) {
    let mut stack = vec![parsed.root()];
    while let Some(node) = stack.pop() {
        if kinds.contains(parsed.kind_of(node)) {
            visitor.visit(parsed, node);
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            stack.push(child);
        }
    }
}

struct StatelessWrap(fn(&ParsedFile, tree_sitter::Node<'_>, &mut Vec<crate::reports::findings::Finding>));

impl<'a> FileVisitor<'a> for StatelessWrap {
    fn visit(&mut self, parsed: &'a ParsedFile, node: tree_sitter::Node<'a>) {
        (self.0)(parsed, node, &mut Vec::new());
    }
    fn finish(self: Box<Self>, _: &'a ParsedFile, _: &mut Vec<crate::reports::findings::Finding>) {}
}

fn prepare_visitor<'a>(
    parsed: &'a ParsedFile,
    visitor: NodeVisitor,
) -> Option<(&'static [&'static str], Box<dyn FileVisitor<'a> + 'a>)> {
    let lang = parsed.language;
    match visitor {
        NodeVisitor::Stateless {
            kinds,
            prefilter,
            visit,
        } => prefilter(parsed).then(|| (kinds(lang), Box::new(StatelessWrap(visit)) as _)),
        NodeVisitor::Stateful { kinds, start } => start(parsed).map(|v| (kinds(lang), v)),
    }
}

fn check_case(case: Case) -> (Offenders, Offenders) {
    let (lang, path, is_test, src) = case;
    let (mut start_offenders, mut visit_offenders) = (Vec::new(), Vec::new());
    for check in file_visitors_for(lang) {
        let parsed = ParsedFile::parse(path.into(), lang, src.into(), is_test).unwrap();
        let active = prepare_visitor(&parsed, check.visitor);
        if parsed.has_csr() {
            start_offenders.push((lang, check.check.check_id));
            continue;
        }
        let Some((kinds, mut visitor)) = active else {
            continue;
        };
        let kind_set: HashSet<&'static str> = kinds.iter().copied().collect();
        walk_visit(&parsed, &kind_set, visitor.as_mut());
        if parsed.has_csr() {
            visit_offenders.push((lang, check.check.check_id));
        }
    }
    (start_offenders, visit_offenders)
}

#[test]
fn visitors_never_force_csr_before_walk_ends() {
    let (mut start_offenders, mut visit_offenders) = (Vec::new(), Vec::new());
    for &case in CASES {
        let (s, v) = check_case(case);
        start_offenders.extend(s);
        visit_offenders.extend(v);
    }
    assert!(
        start_offenders.is_empty() && visit_offenders.is_empty(),
        "CSR forced during start={start_offenders:?}, visit={visit_offenders:?}"
    );
}
