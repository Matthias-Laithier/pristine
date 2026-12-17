use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use crate::audit::models::{AuditReport, DependencyFinding, SourceEvidence};
use crate::audit::schema::{self, MalformedNativeRecord, PackageIdentity};

const ROOT_FIELDS: [&str; 2] = ["results", "experimental_config"];
const CONFIG_FIELDS: [&str; 1] = ["licenses"];
const LICENSE_FIELDS: [&str; 2] = ["summary", "allowlist"];
const SOURCE_RESULT_FIELDS: [&str; 2] = ["source", "packages"];
const SOURCE_FIELDS: [&str; 2] = ["path", "type"];
const PACKAGE_RESULT_FIELDS: [&str; 4] = ["package", "vulnerabilities", "groups", "dependency_groups"];
const PACKAGE_FIELDS: [&str; 4] = ["name", "version", "ecosystem", "purl"];
const GROUP_FIELDS: [&str; 3] = ["ids", "aliases", "max_severity"];
const ADVISORY_FIELDS: [&str; 15] = [
    "schema_version",
    "id",
    "modified",
    "published",
    "withdrawn",
    "aliases",
    "related",
    "upstream",
    "summary",
    "details",
    "affected",
    "references",
    "severity",
    "database_specific",
    "credits",
];

fn allowed_fields(key: &str) -> &'static [&'static str] {
    match key {
        "root" => &ROOT_FIELDS,
        "config" => &CONFIG_FIELDS,
        "licenses" => &LICENSE_FIELDS,
        "source_result" => &SOURCE_RESULT_FIELDS,
        "source" => &SOURCE_FIELDS,
        "package_result" => &PACKAGE_RESULT_FIELDS,
        "package" => &PACKAGE_FIELDS,
        "group" => &GROUP_FIELDS,
        "advisory" => &ADVISORY_FIELDS,
        _ => &[],
    }
}

fn unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for value in values {
        if seen.insert(value.clone()) {
            result.push(value);
        }
    }
    result
}

struct ResultParser {
    findings: Vec<DependencyFinding>,
    sources: Vec<SourceEvidence>,
    problems: Vec<String>,
}

impl ResultParser {
    fn new(problems: &[String]) -> Self {
        Self {
            findings: Vec::new(),
            sources: Vec::new(),
            problems: problems.to_vec(),
        }
    }

    fn inspect(&mut self, document: &Map<String, Value>, key: &str, context: &str) {
        if !document
            .keys()
            .all(|field| allowed_fields(key).contains(&field.as_str()))
        {
            self.problems.push(format!("{context} has unsupported fields"));
        }
    }

    fn record<'a>(
        &mut self,
        value: Option<&'a Value>,
        key: &str,
        context: &str,
    ) -> Result<&'a Map<String, Value>, MalformedNativeRecord> {
        let document = schema::object_record(value, context)?;
        self.inspect(document, key, context);
        Ok(document)
    }

    fn parse(&mut self, document: &Map<String, Value>) {
        self.inspect(document, "root", "native output");
        if let Some(config) = document.get("experimental_config") {
            self.analysis_config(config);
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

    fn analysis_config(&mut self, value: &Value) {
        let result = (|| {
            let config = self.record(Some(value), "config", "native analysis configuration")?;
            let licenses = self.record(config.get("licenses"), "licenses", "native license configuration")?;
            let valid =
                licenses.get("summary") == Some(&Value::Bool(false)) && licenses.get("allowlist") == Some(&Value::Null);
            if valid {
                Ok(())
            } else {
                Err(schema::MalformedNativeRecord(
                    "native output has unsupported analysis configuration".to_string(),
                ))
            }
        })();
        if let Err(error) = result {
            self.problems.push(error.0);
        }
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
        let reported: HashSet<&str> = self.findings[first_finding..]
            .iter()
            .map(|finding| finding.advisory_id.as_str())
            .collect();
        if !groups.is_empty() && groups.keys().any(|identifier| !reported.contains(identifier.as_str())) {
            self.problems
                .push("native groups refer to unreported advisories".to_string());
        }
        if let Some(purl) = meta.get("purl") {
            schema::text(Some(purl), "package purl")?;
        }
        if let Some(dependency_groups) = entry.get("dependency_groups") {
            schema::texts(Some(dependency_groups), "dependency groups")?;
        }
        Ok(())
    }

    fn vulnerabilities(
        &mut self,
        source: &SourceEvidence,
        identity: &PackageIdentity,
        value: &Value,
        groups: &HashMap<String, Vec<String>>,
    ) -> Result<(), MalformedNativeRecord> {
        for (index, advisory) in schema::array(Some(value), "vulnerabilities")?.iter().enumerate() {
            match self.advisory(source, identity, advisory, groups) {
                Ok(finding) => self.findings.push(finding),
                Err(error) => self.problems.push(format!(
                    "{}: {}: advisory {index}: {error}",
                    source.path, identity.package
                )),
            }
        }
        Ok(())
    }

    fn advisory(
        &mut self,
        source: &SourceEvidence,
        package: &PackageIdentity,
        value: &Value,
        groups: &HashMap<String, Vec<String>>,
    ) -> Result<DependencyFinding, MalformedNativeRecord> {
        let advisory = schema::object_record(Some(value), "advisory")?;
        let identifier = schema::text(advisory.get("id"), "advisory ID")?.to_string();
        self.inspect(advisory, "advisory", "advisory");
        let raw = advisory
            .get("aliases")
            .map(|aliases| self.aliases(aliases, "advisory aliases"))
            .unwrap_or_default();
        let grouped = groups.get(&identifier).cloned().unwrap_or_default();
        let aliases = unique(raw.into_iter().chain(grouped))
            .into_iter()
            .filter(|alias| alias != &identifier)
            .collect();
        let fixed_versions = match schema::fixed_versions(advisory, package) {
            Ok(releases) => releases,
            Err(error) => {
                self.problems.push(format!("{identifier}: {error}"));
                Vec::new()
            }
        };
        Ok(DependencyFinding {
            source_path: source.path.clone(),
            source_type: source.source_type.clone(),
            package: package.package.clone(),
            version: package.version.clone(),
            ecosystem: package.ecosystem.clone(),
            advisory_id: identifier,
            aliases,
            fixed_versions,
        })
    }

    fn groups(&mut self, value: &Value) -> HashMap<String, Vec<String>> {
        let mut grouped = HashMap::new();
        let groups = match schema::array(Some(value), "advisory groups") {
            Ok(groups) => groups,
            Err(error) => {
                self.problems.push(error.0);
                return grouped;
            }
        };
        for value in groups {
            if let Err(error) = self.group(value, &mut grouped) {
                self.problems.push(error.0);
            }
        }
        grouped
    }

    fn group(
        &mut self,
        value: &Value,
        grouped: &mut HashMap<String, Vec<String>>,
    ) -> Result<(), MalformedNativeRecord> {
        let group = self.record(Some(value), "group", "advisory group")?;
        let identifiers = schema::texts(group.get("ids"), "group IDs")?;
        if identifiers.is_empty() {
            return Err(schema::MalformedNativeRecord("advisory group has no IDs".to_string()));
        }
        let raw = group
            .get("aliases")
            .map(|aliases| self.aliases(aliases, "group aliases"))
            .unwrap_or_default();
        let aliases = unique(identifiers.iter().cloned().chain(raw));
        if !grouped.is_empty() && identifiers.iter().any(|identifier| grouped.contains_key(identifier)) {
            self.problems
                .push("advisory occurs in multiple native groups".to_string());
        }
        for identifier in &identifiers {
            let entry = grouped.entry(identifier.clone()).or_default();
            *entry = unique(entry.iter().cloned().chain(aliases.iter().cloned()));
        }
        if group.get("max_severity").is_some_and(|severity| !severity.is_string()) {
            return Err(schema::MalformedNativeRecord("group severity is not text".to_string()));
        }
        Ok(())
    }

    fn aliases(&mut self, value: &Value, context: &str) -> Vec<String> {
        let entries = match schema::array(Some(value), context) {
            Ok(entries) => entries,
            Err(error) => {
                self.problems.push(error.0);
                return Vec::new();
            }
        };
        let mut aliases = Vec::new();
        for entry in entries {
            match schema::text(Some(entry), context) {
                Ok(alias) => aliases.push(alias.to_string()),
                Err(error) => self.problems.push(error.0),
            }
        }
        aliases
    }
}

pub fn parse_osv_json(output: &str, problems: &[String]) -> AuditReport {
    if output.is_empty() && !problems.is_empty() {
        return AuditReport::new(Vec::new(), Vec::new(), problems.to_vec());
    }
    let mut parser = ResultParser::new(problems);
    match schema::decode_output(output) {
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
