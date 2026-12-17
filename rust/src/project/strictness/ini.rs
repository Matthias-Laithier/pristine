//! Minimal `configparser`-compatible INI reader for mypy configuration.

use std::collections::BTreeMap;

/// INI document with `[DEFAULT]` inheritance and insertion-ordered sections.
#[derive(Debug, Clone, Default)]
pub struct Ini {
    defaults: BTreeMap<String, String>,
    sections: BTreeMap<String, BTreeMap<String, String>>,
    order: Vec<String>,
}

impl Ini {
    /// Parse INI text. Mirrors `ConfigParser(interpolation=None)` defaults.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut ini = Ini::default();
        let mut current: Option<String> = None;
        let mut current_option: Option<String> = None;
        for (index, raw) in text.lines().enumerate() {
            let number = index + 1;
            let stripped = raw.trim();
            if stripped.is_empty() || stripped.starts_with('#') || stripped.starts_with(';') {
                continue;
            }
            let indented = raw.starts_with(' ') || raw.starts_with('\t');
            if indented {
                let Some(option) = current_option.clone() else {
                    return Err(format!("source contains parsing errors near line {number}"));
                };
                let target = ini.target_mut(current.as_deref())?;
                let Some(value) = target.get_mut(&option) else {
                    return Err(format!("source contains parsing errors near line {number}"));
                };
                value.push('\n');
                value.push_str(stripped);
                continue;
            }
            if stripped.starts_with('[') {
                let Some(closing) = stripped.rfind(']') else {
                    return Err(format!("source contains parsing errors near line {number}"));
                };
                let name = &stripped[1..closing];
                if name.is_empty() {
                    return Err(format!("source contains parsing errors near line {number}"));
                }
                if name == "DEFAULT" {
                    current = Some("DEFAULT".to_string());
                } else {
                    if ini.sections.contains_key(name) {
                        return Err(format!("duplicate section '{name}'"));
                    }
                    ini.sections.insert(name.to_string(), BTreeMap::new());
                    ini.order.push(name.to_string());
                    current = Some(name.to_string());
                }
                current_option = None;
                continue;
            }
            let separator = match (stripped.find('='), stripped.find(':')) {
                (Some(equals), Some(colon)) => equals.min(colon),
                (Some(equals), None) => equals,
                (None, Some(colon)) => colon,
                (None, None) => {
                    return Err(format!("source contains parsing errors near line {number}"));
                }
            };
            let option = stripped[..separator].trim().to_lowercase();
            if option.is_empty() {
                return Err(format!("source contains parsing errors near line {number}"));
            }
            let value = stripped[separator + 1..].trim().to_string();
            if current.is_none() {
                return Err(format!("missing section header near line {number}"));
            }
            let target = ini.target_mut(current.as_deref())?;
            if target.contains_key(&option) {
                return Err(format!("duplicate option '{option}'"));
            }
            target.insert(option.clone(), value);
            current_option = Some(option);
        }
        Ok(ini)
    }

    fn target_mut(&mut self, section: Option<&str>) -> Result<&mut BTreeMap<String, String>, String> {
        match section {
            Some("DEFAULT") => Ok(&mut self.defaults),
            Some(name) => self
                .sections
                .get_mut(name)
                .ok_or_else(|| format!("missing section '{name}'")),
            None => Err("missing section header".to_string()),
        }
    }

    pub fn has_section(&self, name: &str) -> bool {
        self.sections.contains_key(name)
    }

    /// Section values merged with `[DEFAULT]`.
    pub fn section(&self, name: &str) -> BTreeMap<String, String> {
        let mut values = self.defaults.clone();
        if let Some(section) = self.sections.get(name) {
            values.extend(section.iter().map(|(key, value)| (key.clone(), value.clone())));
        }
        values
    }

    /// Sections in file order, excluding `[DEFAULT]`.
    pub fn sections(&self) -> Vec<(String, BTreeMap<String, String>)> {
        self.order
            .iter()
            .filter_map(|name| self.sections.get(name).map(|_| (name.clone(), self.section(name))))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_merge_defaults_and_continuations() {
        let ini = Ini::parse(
            "[DEFAULT]\nstrict = True\n[mypy]\nwarn_return_any = True\ninclude = a\n b\n[mypy-legacy.*]\ndisallow_untyped_defs = False\n",
        )
        .expect("valid ini");
        assert!(ini.has_section("mypy"));
        let mypy = ini.section("mypy");
        assert_eq!(mypy.get("strict").map(String::as_str), Some("True"));
        assert_eq!(mypy.get("include").map(String::as_str), Some("a\nb"));
        let sections = ini.sections();
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[1].0, "mypy-legacy.*");
        assert_eq!(
            sections[1].1.get("disallow_untyped_defs").map(String::as_str),
            Some("False")
        );
    }

    #[test]
    fn percent_values_are_literal() {
        let ini = Ini::parse("[mypy]\nexclude = %(missing)s\n").expect("valid ini");
        assert_eq!(
            ini.section("mypy").get("exclude").map(String::as_str),
            Some("%(missing)s")
        );
    }

    #[test]
    fn invalid_documents_are_errors() {
        assert!(Ini::parse("strict = true\n").is_err());
        assert!(Ini::parse("[mypy]\nnot an option\n").is_err());
        assert!(Ini::parse("[mypy]\nstrict = true\n[mypy]\nx = 1\n").is_err());
    }
}
