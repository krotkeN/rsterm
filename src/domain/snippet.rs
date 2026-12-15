use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Snippet {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SnippetVariable {
    pub name: String,
    pub default: Option<String>,
}

pub fn command_text(command: &str) -> String {
    command
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim_end_matches('\n')
        .to_owned()
}

#[derive(Debug, Eq, PartialEq)]
enum TemplateToken<'a> {
    Literal(&'a str),
    EscapedOpen,
    EscapedClose,
    Variable {
        name: &'a str,
        default: Option<&'a str>,
    },
}

fn tokenize_template(template: &str) -> Vec<TemplateToken<'_>> {
    let bytes = template.as_bytes();
    let len = bytes.len();
    let mut tokens = Vec::new();
    let mut cursor = 0;
    let mut literal_start = 0;

    while cursor < len {
        if bytes[cursor..].starts_with(br"\{\{") {
            if literal_start < cursor {
                tokens.push(TemplateToken::Literal(&template[literal_start..cursor]));
            }
            tokens.push(TemplateToken::EscapedOpen);
            cursor += 4;
            literal_start = cursor;
            continue;
        }
        if bytes[cursor..].starts_with(br"\}\}") {
            if literal_start < cursor {
                tokens.push(TemplateToken::Literal(&template[literal_start..cursor]));
            }
            tokens.push(TemplateToken::EscapedClose);
            cursor += 4;
            literal_start = cursor;
            continue;
        }
        if bytes[cursor..].starts_with(b"{{")
            && let Some(rel_end) = template[cursor + 2..].find("}}")
        {
            let inner = &template[cursor + 2..cursor + 2 + rel_end];
            if let Some((name, default)) = parse_placeholder_inner(inner) {
                if literal_start < cursor {
                    tokens.push(TemplateToken::Literal(&template[literal_start..cursor]));
                }
                tokens.push(TemplateToken::Variable { name, default });
                cursor = cursor + 2 + rel_end + 2;
                literal_start = cursor;
                continue;
            }
        }
        let step = template[cursor..].chars().next().map_or(1, char::len_utf8);
        cursor += step;
    }

    if literal_start < len {
        tokens.push(TemplateToken::Literal(&template[literal_start..]));
    }
    tokens
}

fn parse_placeholder_inner(inner: &str) -> Option<(&str, Option<&str>)> {
    if inner.contains('\n') || inner.contains('\r') || inner.contains("{{") {
        return None;
    }
    let (raw_name, default) = match inner.split_once(':') {
        Some((name, default)) => (name, Some(default)),
        None => (inner, None),
    };
    let name = raw_name.trim();
    if name.is_empty() {
        return None;
    }
    Some((name, default))
}

/// Extracts deduplicated template variables (`{{var}}` and `{{var:default}}`) in first-appearance order.
///
/// Escaped literal braces (`\{\{`, `\}\}`) are ignored. If a variable appears multiple times,
/// it is returned once; if the first occurrence had no default and a later one provides one,
/// that default is preserved.
pub fn parse_snippet_variables(template: &str) -> Vec<SnippetVariable> {
    let mut vars: Vec<SnippetVariable> = Vec::new();
    let mut indices: HashMap<&str, usize> = HashMap::new();

    for token in tokenize_template(template) {
        if let TemplateToken::Variable { name, default } = token {
            if let Some(&idx) = indices.get(name) {
                if vars[idx].default.is_none()
                    && let Some(value) = default
                {
                    vars[idx].default = Some(value.to_owned());
                }
            } else {
                let idx = vars.len();
                indices.insert(name, idx);
                vars.push(SnippetVariable {
                    name: name.to_owned(),
                    default: default.map(str::to_owned),
                });
            }
        }
    }

    vars
}

pub fn has_snippet_variables(template: &str) -> bool {
    !parse_snippet_variables(template).is_empty()
}

pub fn default_variable_values(vars: &[SnippetVariable]) -> BTreeMap<String, String> {
    vars.iter()
        .map(|var| (var.name.clone(), var.default.clone().unwrap_or_default()))
        .collect()
}

/// Renders a snippet template by substituting `{{var}}` and `{{var:default}}` placeholders
/// and unescaping `\{\{` / `\}\}` into literal braces.
pub fn render_snippet_template(template: &str, values: &BTreeMap<String, String>) -> String {
    let mut out = String::with_capacity(template.len());
    for token in tokenize_template(template) {
        match token {
            TemplateToken::Literal(text) => out.push_str(text),
            TemplateToken::EscapedOpen => out.push_str("{{"),
            TemplateToken::EscapedClose => out.push_str("}}"),
            TemplateToken::Variable { name, default } => {
                if let Some(value) = values.get(name) {
                    out.push_str(value);
                } else if let Some(fallback) = default {
                    out.push_str(fallback);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_variables_with_defaults_and_deduplicates_in_order() {
        let tpl = "systemctl restart {{service:nginx}} && journalctl -u {{service}} -n {{lines:50}} --since {{since}}";
        let vars = parse_snippet_variables(tpl);
        assert_eq!(
            vars,
            vec![
                SnippetVariable {
                    name: "service".into(),
                    default: Some("nginx".into()),
                },
                SnippetVariable {
                    name: "lines".into(),
                    default: Some("50".into()),
                },
                SnippetVariable {
                    name: "since".into(),
                    default: None,
                },
            ]
        );
    }

    #[test]
    fn later_occurrence_can_supply_missing_default() {
        let tpl = "echo {{host}} && ping -c 1 {{host:127.0.0.1}}";
        let vars = parse_snippet_variables(tpl);
        assert_eq!(
            vars,
            vec![SnippetVariable {
                name: "host".into(),
                default: Some("127.0.0.1".into()),
            }]
        );
    }

    #[test]
    fn handles_colons_inside_defaults_and_trimmed_names() {
        let tpl = "curl -fsSL {{ url : http://127.0.0.1:8080/health }}";
        let vars = parse_snippet_variables(tpl);
        assert_eq!(
            vars,
            vec![SnippetVariable {
                name: "url".into(),
                default: Some(" http://127.0.0.1:8080/health ".into()),
            }]
        );
        let rendered = render_snippet_template(tpl, &BTreeMap::new());
        assert_eq!(rendered, "curl -fsSL  http://127.0.0.1:8080/health ");
    }

    #[test]
    fn supports_escaped_literal_braces_without_prompting() {
        let tpl = r#"docker inspect -f '\{\{.State.Status\}\}' {{container:web}}"#;
        let vars = parse_snippet_variables(tpl);
        assert_eq!(
            vars,
            vec![SnippetVariable {
                name: "container".into(),
                default: Some("web".into()),
            }]
        );
        let mut values = BTreeMap::new();
        values.insert("container".into(), "api-1".into());
        let rendered = render_snippet_template(tpl, &values);
        assert_eq!(rendered, "docker inspect -f '{{.State.Status}}' api-1");

        let literal_only = r#"echo \{\{not_a_var\}\}"#;
        assert!(!has_snippet_variables(literal_only));
        assert_eq!(
            render_snippet_template(literal_only, &BTreeMap::new()),
            "echo {{not_a_var}}"
        );
    }

    #[test]
    fn preserves_unclosed_or_empty_placeholders_literally() {
        let tpl = "echo {{}} and {{unclosed";
        assert!(!has_snippet_variables(tpl));
        assert_eq!(render_snippet_template(tpl, &BTreeMap::new()), tpl);
    }

    #[test]
    fn substitutes_repeated_variables_consistently() {
        let tpl = "sudo systemctl restart {{svc}} && sudo systemctl status {{svc}}";
        let mut values = BTreeMap::new();
        values.insert("svc".into(), "postgresql".into());
        assert_eq!(
            render_snippet_template(tpl, &values),
            "sudo systemctl restart postgresql && sudo systemctl status postgresql"
        );
    }
}
