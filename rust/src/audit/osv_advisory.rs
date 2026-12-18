use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::audit::models::{DependencyFinding, SourceEvidence};
use crate::audit::schema::{self, MalformedNativeRecord, PackageIdentity, unique};

use super::osv_parser::ResultParser;

impl ResultParser {
    pub(super) fn vulnerabilities(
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

    fn advisory_aliases(
        &mut self,
        advisory: &Map<String, Value>,
        identifier: &str,
        groups: &HashMap<String, Vec<String>>,
    ) -> Vec<String> {
        let raw = advisory
            .get("aliases")
            .map(|aliases| self.parse_aliases(aliases, "advisory aliases"))
            .unwrap_or_default();
        let grouped = groups.get(identifier).cloned().unwrap_or_default();
        unique(raw.into_iter().chain(grouped))
            .into_iter()
            .filter(|alias| alias != identifier)
            .collect()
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
        let aliases = self.advisory_aliases(advisory, &identifier, groups);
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

    pub(super) fn groups(&mut self, value: &Value) -> HashMap<String, Vec<String>> {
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
            return Err(MalformedNativeRecord("advisory group has no IDs".to_string()));
        }
        let raw = group
            .get("aliases")
            .map(|aliases| self.parse_aliases(aliases, "group aliases"))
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
            return Err(MalformedNativeRecord("group severity is not text".to_string()));
        }
        Ok(())
    }

    fn alias(&mut self, entry: &Value, context: &str) -> Option<String> {
        match schema::text(Some(entry), context) {
            Ok(alias) => Some(alias.to_string()),
            Err(error) => {
                self.problems.push(error.0);
                None
            }
        }
    }

    pub(super) fn parse_aliases(&mut self, value: &Value, context: &str) -> Vec<String> {
        let entries = match schema::array(Some(value), context) {
            Ok(entries) => entries,
            Err(error) => {
                self.problems.push(error.0);
                return Vec::new();
            }
        };
        entries.iter().filter_map(|entry| self.alias(entry, context)).collect()
    }
}
