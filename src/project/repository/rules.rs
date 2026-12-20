use crate::project::repository::makefile_syntax::{
    ASSIGNMENT, DEFINE, INCLUDE, MakefileSyntax, RECIPE_FLAGS, Rule, captures, is_directive, is_plain_target, matches,
    parse_rule,
};

impl MakefileSyntax {
    pub(super) fn read(&mut self, line_number: usize, line: &str) {
        if self.inside_define {
            self.inside_define = line.trim() != "endef";
            return;
        }
        if line.starts_with('\t') {
            self.add_recipe_line(line);
            return;
        }
        let statement = line.split('#').next().unwrap_or_default().trim();
        if is_directive(statement) {
            return;
        }
        self.current_rules.clear();
        self.read_statement(line_number, statement);
    }
    fn read_statement(&mut self, line_number: usize, statement: &str) {
        if matches(&DEFINE, statement) {
            self.inside_define = true;
            return;
        }
        if let Some(found) = captures(&INCLUDE, statement) {
            self.includes.extend(found[1].split_whitespace().map(str::to_string));
            return;
        }
        if let Some(found) = captures(&ASSIGNMENT, statement) {
            self.assign(&found[1], &found[2], &found[3]);
            return;
        }
        if let Some((names, body)) = parse_rule(statement) {
            self.add_rule(line_number, &names, &body);
        }
    }
    fn assign(&mut self, name: &str, operator: &str, value: &str) {
        let stripped = value.trim();
        if operator == "+=" {
            let current = self.variables.get(name).cloned();
            let appended = match current {
                Some(current) if !current.is_empty() => format!("{current} {stripped}"),
                _ => stripped.to_string(),
            };
            self.variables.insert(name.to_string(), appended.trim().to_string());
            return;
        }
        if operator != "?=" || !self.variables.contains_key(name) {
            self.variables.insert(name.to_string(), stripped.to_string());
        }
    }
    fn add_rule(&mut self, line_number: usize, names: &[String], body: &str) {
        if matches(&ASSIGNMENT, body) {
            return;
        }
        let (prerequisites, inline_recipe) = match body.split_once(';') {
            Some((prerequisites, recipe)) => (prerequisites, Some(recipe)),
            None => (body, None),
        };
        let normal: Vec<String> = prerequisites
            .split('|')
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        self.add_special_targets(names);
        for name in names.iter().filter(|name| is_plain_target(name)) {
            self.register_rule(name, line_number);
            if let Some(rule) = self.rules.get_mut(name) {
                rule.prerequisites.extend(normal.iter().cloned());
            }
            self.current_rules.push(name.clone());
        }
        if let Some(recipe) = inline_recipe.filter(|recipe| !recipe.trim().is_empty()) {
            self.add_recipe_line(recipe);
        }
    }
    fn add_special_targets(&mut self, names: &[String]) {
        for name in names.iter().filter(|name| name.starts_with('.')) {
            if !self.special_targets.contains(name) {
                self.special_targets.push(name.clone());
            }
        }
    }
    fn register_rule(&mut self, name: &str, line_number: usize) {
        if self.rules.contains_key(name) {
            return;
        }
        self.rules.insert(
            name.to_string(),
            Rule {
                path: self.path.clone(),
                line: line_number,
                prerequisites: Vec::new(),
                recipe: Vec::new(),
                ignored_error_commands: Vec::new(),
            },
        );
        self.order.push(name.to_string());
    }
    fn add_recipe_line(&mut self, line: &str) {
        let command = line.trim_start_matches(RECIPE_FLAGS);
        let prefix_len = line.len() - command.len();
        let ignores_errors = line[..prefix_len].contains('-');
        for name in &self.current_rules {
            let Some(rule) = self.rules.get_mut(name) else {
                continue;
            };
            rule.recipe.push(command.to_string());
            if ignores_errors {
                rule.ignored_error_commands.push(command.to_string());
            }
        }
    }
}
