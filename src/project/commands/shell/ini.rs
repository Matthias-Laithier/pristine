use std::collections::BTreeMap;

#[derive(Debug, Clone, Default)]
pub struct Ini {
    defaults: BTreeMap<String, String>,
    sections: BTreeMap<String, BTreeMap<String, String>>,
    order: Vec<String>,
}
impl Ini {
    pub fn parse(text: &str) -> Result<Self, String> {
        Parser::default().parse(text)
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
    pub fn section(&self, name: &str) -> BTreeMap<String, String> {
        let mut values = self.defaults.clone();
        values.extend(self.sections.get(name).cloned().unwrap_or_default());
        values
    }
    pub fn sections(&self) -> Vec<(String, BTreeMap<String, String>)> {
        self.order
            .iter()
            .map(|name| (name.clone(), self.section(name)))
            .collect()
    }
}
#[derive(Default)]
struct Parser {
    ini: Ini,
    current: Option<String>,
    option: Option<String>,
}
impl Parser {
    fn error(number: usize) -> String {
        format!("source contains parsing errors near line {number}")
    }
    fn parse(mut self, text: &str) -> Result<Ini, String> {
        text.lines()
            .enumerate()
            .try_for_each(|(index, raw)| self.parse_line(raw, index + 1))?;
        Ok(self.ini)
    }
    fn parse_line(&mut self, raw: &str, number: usize) -> Result<(), String> {
        let stripped = raw.trim();
        if stripped.is_empty() || stripped.starts_with('#') || stripped.starts_with(';') {
            return Ok(());
        }
        if raw.starts_with(' ') || raw.starts_with('\t') {
            return self.continue_option(stripped, number);
        }
        if stripped.starts_with('[') {
            return self.start_section(stripped, number);
        }
        self.start_option(stripped, number)
    }
    fn continue_option(&mut self, stripped: &str, number: usize) -> Result<(), String> {
        let option = self.option.clone().ok_or_else(|| Self::error(number))?;
        let target = self.ini.target_mut(self.current.as_deref())?;
        let value = target.get_mut(&option).ok_or_else(|| Self::error(number))?;
        value.push('\n');
        value.push_str(stripped);
        Ok(())
    }
    fn start_section(&mut self, stripped: &str, number: usize) -> Result<(), String> {
        let closing = stripped.rfind(']').ok_or_else(|| Self::error(number))?;
        let name = &stripped[1..closing];
        if name.is_empty() {
            return Err(Self::error(number));
        }
        self.option = None;
        self.current = Some(name.to_string());
        if name == "DEFAULT" {
            return Ok(());
        }
        if self.ini.sections.contains_key(name) {
            return Err(format!("duplicate section '{name}'"));
        }
        self.ini.sections.insert(name.to_string(), Default::default());
        self.ini.order.push(name.to_string());
        Ok(())
    }
    fn start_option(&mut self, stripped: &str, number: usize) -> Result<(), String> {
        let separator = stripped.find(['=', ':']).ok_or_else(|| Self::error(number))?;
        let option = stripped[..separator].trim().to_lowercase();
        if option.is_empty() {
            return Err(Self::error(number));
        }
        let value = stripped[separator + 1..].trim().to_string();
        let current = self
            .current
            .as_deref()
            .ok_or_else(|| format!("missing section header near line {number}"))?;
        let target = self.ini.target_mut(Some(current))?;
        if target.contains_key(&option) {
            return Err(format!("duplicate option '{option}'"));
        }
        target.insert(option.clone(), value);
        self.option = Some(option);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::Ini;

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
        assert_eq!(sections[1].1["disallow_untyped_defs"], "False");
    }
    #[test]
    fn percent_values_are_literal() {
        let ini = Ini::parse("[mypy]\nexclude = %(missing)s\n").expect("valid ini");
        assert_eq!(ini.section("mypy")["exclude"], "%(missing)s");
    }
    #[test]
    fn invalid_documents_are_errors() {
        assert!(Ini::parse("strict = true\n").is_err());
        assert!(Ini::parse("[mypy]\nnot an option\n").is_err());
        assert!(Ini::parse("[mypy]\nstrict = true\n[mypy]\nx = 1\n").is_err());
    }
}
