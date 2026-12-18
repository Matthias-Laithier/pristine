use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use crate::audit::models::{AuditReport, DependencyFinding, SourceEvidence};
use crate::audit::schema::{self, MalformedNativeRecord, PackageIdentity, decode_output};

#[derive(Default)]
pub(super) struct ResultParser {
    pub(super) findings: Vec<DependencyFinding>,
    pub(super) sources: Vec<SourceEvidence>,
    pub(super) problems: Vec<String>,
}

impl ResultParser {
    pub(super) fn new(problems: &[String]) -> Self {
        Self {
            problems: problems.to_vec(),
            ..Self::default()
        }
    }

    pub(super) fn inspect(&mut self, document: &Map<String, Value>, key: &str, context: &str) {
        if let Err(error) = schema::fields(document, schema::allowed_fields(key), context) {
            self.problems.push(error.0);
        }
    }

    pub(super) fn record<'a>(
        &mut self,
        value: Option<&'a Value>,
        key: &str,
        context: &str,
    ) -> Result<&'a Map<String, Value>, MalformedNativeRecord> {
        let document = schema::object_record(value, context)?;
        self.inspect(document, key, context);
        Ok(document)
    }

    pub(super) fn parse(&mut self, document: &Map<String, Value>) {
        self.inspect(document, "root", "native output");
        if let Some(config) = document.get("experimental_config") {
            if let Err(error) = self.analysis_config_record(config) {
                self.problems.push(error.0);
            }
        }
        let results = match schema::array(document.get("results"), "native results") {
            Ok(results) => results,
            Err(error) => {
                self.problems.push(error.0);
                return;
            }
        };
        for (index, value) in results.iter().enumerate() {
            if let Err(error) = self.source(value) {
                self.problems.push(format!("source {index}: {error}"));
            }
        }
    }

    fn analysis_config_record(&mut self, value: &Value) -> Result<(), MalformedNativeRecord> {
        let config = self.record(Some(value), "config", "native analysis configuration")?;
        let licenses = self.record(config.get("licenses"), "licenses", "native license configuration")?;
        let valid =
            licenses.get("summary") == Some(&Value::Bool(false)) && licenses.get("allowlist") == Some(&Value::Null);
        if !valid {
            return Err(MalformedNativeRecord(
                "native output has unsupported analysis configuration".to_string(),
            ));
        }
        Ok(())
    }

    fn source(&mut self, value: &Value) -> Result<(), MalformedNativeRecord> {
        let entry = self.record(Some(value), "source_result", "source result")?;
        let origin = self.record(entry.get("source"), "source", "source")?;
        let path = schema::text(origin.get("path"), "source path")?.to_string();
        let source_type = schema::text(origin.get("type"), "source type")?.to_string();
        let packages = schema::array(entry.get("packages"), "source packages")?;
        let source = SourceEvidence {
            path,
            source_type,
            package_count: packages.len(),
        };
        if source.source_type != "lockfile" {
            self.problems.push("unsupported native source type".to_string());
        }
        self.sources.push(source.clone());
        for (index, package) in packages.iter().enumerate() {
            if let Err(error) = self.package(&source, package) {
                self.problems.push(format!("{}: package {index}: {error}", source.path));
            }
        }
        Ok(())
    }

    fn check_group_references(&mut self, groups: &HashMap<String, Vec<String>>, first: usize) {
        let reported: HashSet<&str> = self.findings[first..]
            .iter()
            .map(|finding| finding.advisory_id.as_str())
            .collect();
        if !groups.is_empty() && groups.keys().any(|identifier| !reported.contains(identifier.as_str())) {
            self.problems
                .push("native groups refer to unreported advisories".to_string());
        }
    }

    fn package(&mut self, source: &SourceEvidence, value: &Value) -> Result<(), MalformedNativeRecord> {
        let entry = self.record(Some(value), "package_result", "package result")?;
        let meta = self.record(entry.get("package"), "package", "package")?;
        let identity = PackageIdentity {
            package: schema::text(meta.get("name"), "package name")?.to_string(),
            version: schema::text(meta.get("version"), "package version")?.to_string(),
            ecosystem: schema::text(meta.get("ecosystem"), "package ecosystem")?.to_string(),
        };
        if identity.ecosystem != "PyPI" {
            self.problems.push("unsupported native package ecosystem".to_string());
        }
        let groups = entry
            .get("groups")
            .map(|groups| self.groups(groups))
            .unwrap_or_default();
        let first_finding = self.findings.len();
        if let Some(vulnerabilities) = entry.get("vulnerabilities") {
            self.vulnerabilities(source, &identity, vulnerabilities, &groups)?;
        }
        self.check_group_references(&groups, first_finding);
        if let Some(purl) = meta.get("purl") {
            schema::text(Some(purl), "package purl")?;
        }
        if let Some(dependency_groups) = entry.get("dependency_groups") {
            schema::texts(Some(dependency_groups), "dependency groups")?;
        }
        Ok(())
    }
}

pub fn parse_osv_json(output: &str, problems: &[String]) -> AuditReport {
    if output.is_empty() && !problems.is_empty() {
        return AuditReport::new(Vec::new(), Vec::new(), problems.to_vec());
    }
    let mut parser = ResultParser::new(problems);
    match decode_output(output) {
        Ok(document) => parser.parse(&document),
        Err(error) => parser.problems.push(error.message()),
    }
    if !parser.sources.iter().any(|source| source.package_count > 0) {
        parser
            .problems
            .push("native output has no package evidence".to_string());
    }
    AuditReport::new(parser.findings, parser.sources, parser.problems)
}

pub fn parse(output: &str) -> AuditReport {
    parse_osv_json(output, &[])
}
