//! SKILL.md frontmatter parsing.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// Full frontmatter structure for a SKILL.md file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillFrontmatter {
    /// Skill metadata (required fields)
    #[serde(flatten)]
    pub metadata: SkillMetadata,

    /// Arguments accepted by the skill (optional)
    #[serde(default)]
    pub arguments: Vec<SkillArgument>,

    /// Example invocations (optional)
    #[serde(default)]
    pub examples: Vec<SkillExample>,

    /// Raw content after frontmatter (the skill instructions)
    #[serde(skip)]
    pub content: String,
}

/// Core skill metadata.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SkillMetadata {
    /// Unique skill name (required)
    pub name: String,

    /// Human-readable description (required)
    pub description: String,

    /// Version string (optional)
    #[serde(default)]
    pub version: String,

    /// Author information (optional)
    #[serde(default)]
    pub author: String,

    /// Tags for categorization (optional)
    #[serde(default)]
    pub tags: Vec<String>,

    /// Whether the skill is published (default: false)
    #[serde(default)]
    pub publish: bool,

    /// Minimum memnoth version required (optional)
    #[serde(default)]
    pub min_version: String,

    /// Dependencies on other skills (optional)
    #[serde(default)]
    pub depends_on: Vec<String>,

    /// Required capabilities/tools (optional)
    #[serde(default)]
    pub requires: Vec<String>,

    /// Working directory for the skill (optional)
    #[serde(default)]
    pub working_dir: String,
}

/// Skill argument definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillArgument {
    /// Argument name (required)
    pub name: String,

    /// Human-readable description (required)
    pub description: String,

    /// Argument type (default: "string")
    #[serde(default = "default_arg_type", rename = "type", alias = "arg_type")]
    pub arg_type: String,

    /// Whether argument is required (default: true)
    #[serde(default = "default_true")]
    pub required: bool,

    /// Default value if not provided (optional)
    #[serde(default)]
    pub default: Option<serde_json::Value>,

    /// Enum values for validation (optional)
    #[serde(default)]
    pub enum_values: Vec<String>,

    /// Whether this argument accepts multiple values (default: false)
    #[serde(default)]
    pub multiple: bool,
}

fn default_arg_type() -> String {
    "string".to_string()
}

fn default_true() -> bool {
    true
}

/// Skill example invocation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillExample {
    /// Example description
    pub description: String,

    /// Example arguments
    pub args: HashMap<String, serde_json::Value>,
}

/// Parse a SKILL.md file and extract frontmatter and content.
///
/// A file without a frontmatter header takes its skill name from its folder
/// (the usual `skill-name/SKILL.md` layout) instead of a shared `unnamed` that
/// would make every such skill collide on add.
pub fn parse_skill_file(path: &Path) -> Result<SkillFrontmatter> {
    let content = std::fs::read_to_string(path)
        .with_context(|| format!("Failed to read skill file: {}", path.display()))?;

    let mut parsed = parse_skill_content(&content)?;
    let has_frontmatter = content.starts_with("---\n") || content.starts_with("---\r\n");
    if !has_frontmatter
        && parsed.metadata.name == "unnamed"
        && let Some(folder) = path
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .map(str::trim)
            .filter(|folder| !folder.is_empty() && *folder != "." && *folder != "..")
    {
        parsed.metadata.name = folder.to_string();
    }
    Ok(parsed)
}

/// Parse SKILL.md content from a string.
pub fn parse_skill_content(content: &str) -> Result<SkillFrontmatter> {
    // Check for frontmatter delimiter
    let (frontmatter_str, body) = if let Some(opened) = content.strip_prefix("---\n") {
        let end = opened
            .find("\n---\n")
            .or_else(|| opened.find("\n---"))
            .ok_or_else(|| anyhow::anyhow!("Unclosed frontmatter delimiter"))?;
        let fm = &opened[..end];
        let body = &opened[end + 5..]; // Skip "\n---\n"
        (fm, body.trim_start())
    } else if let Some(opened) = content.strip_prefix("---\r\n") {
        let end = opened
            .find("\r\n---\r\n")
            .or_else(|| opened.find("\r\n---"))
            .ok_or_else(|| anyhow::anyhow!("Unclosed frontmatter delimiter"))?;
        let fm = &opened[..end];
        let body = &opened[end + 6..]; // Skip "\r\n---\r\n"
        (fm, body.trim_start())
    } else {
        // No frontmatter - treat entire content as body with minimal metadata
        return Ok(SkillFrontmatter {
            metadata: SkillMetadata {
                name: "unnamed".to_string(),
                description: "Skill without frontmatter".to_string(),
                ..Default::default()
            },
            arguments: Vec::new(),
            examples: Vec::new(),
            content: content.to_string(),
        });
    };

    let mut frontmatter: SkillFrontmatter = match toml::from_str(frontmatter_str) {
        Ok(parsed) => parsed,
        Err(toml_error) => {
            let value = parse_yaml_frontmatter(frontmatter_str).map_err(|yaml_error| {
                anyhow::anyhow!(
                    "Failed to parse frontmatter as TOML ({toml_error}) or YAML ({yaml_error})"
                )
            })?;
            serde_json::from_value(value)
                .context("Failed to parse frontmatter as a SKILL.md header")?
        }
    };

    frontmatter.content = body.trim().to_string();

    // Validate required fields
    if frontmatter.metadata.name.trim().is_empty() {
        return Err(anyhow::anyhow!("Skill name is required in frontmatter"));
    }
    if frontmatter.metadata.description.trim().is_empty() {
        return Err(anyhow::anyhow!(
            "Skill description is required in frontmatter"
        ));
    }

    // Set default version if not provided
    if frontmatter.metadata.version.is_empty() {
        frontmatter.metadata.version = "0.1.0".to_string();
    }

    // Normalize arg_type to lowercase
    for arg in &mut frontmatter.arguments {
        arg.arg_type = arg.arg_type.to_lowercase();
    }

    Ok(frontmatter)
}

/// Parse the YAML subset used by SKILL.md frontmatter: a mapping of keys to
/// scalars, inline arrays, block lists, and nested mappings. TOML is tried
/// first; this only runs when TOML rejects the header, as it does for the
/// standard `name: ...` form.
fn parse_yaml_frontmatter(source: &str) -> Result<serde_json::Value> {
    let lines: Vec<(usize, String)> = source
        .lines()
        .filter_map(|line| {
            let stripped = strip_yaml_comment(line);
            if stripped.trim().is_empty() {
                return None;
            }
            let indent = stripped.len() - stripped.trim_start_matches(' ').len();
            Some((indent, stripped.trim().to_string()))
        })
        .collect();
    if lines.is_empty() {
        return Ok(serde_json::json!({}));
    }
    let (value, next) = parse_yaml_block(&lines, 0, lines[0].0)?;
    if next < lines.len() {
        anyhow::bail!("unexpected indentation near: {}", lines[next].1);
    }
    Ok(value)
}

fn strip_yaml_comment(line: &str) -> String {
    let mut quote = None;
    let mut chars = line.chars().peekable();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        if let Some(active) = quote {
            out.push(ch);
            if ch == active {
                // A doubled single quote is an escaped quote inside '...'.
                if active == '\'' && chars.peek() == Some(&'\'') {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                } else if active == '"' && chars.peek() == Some(&'"') {
                    if let Some(next) = chars.next() {
                        out.push(next);
                    }
                } else {
                    quote = None;
                }
            } else if ch == '\\' && active == '"' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
        } else if ch == '#' && (out.is_empty() || out.ends_with(' ')) {
            break;
        } else {
            if ch == '\'' || ch == '"' {
                quote = Some(ch);
            }
            out.push(ch);
        }
    }
    out
}

fn parse_yaml_block(
    lines: &[(usize, String)],
    index: usize,
    indent: usize,
) -> Result<(serde_json::Value, usize)> {
    if lines[index].1.starts_with("- ") || lines[index].1 == "-" {
        parse_yaml_seq(lines, index, indent)
    } else {
        parse_yaml_map(lines, index, indent)
    }
}

fn parse_yaml_map(
    lines: &[(usize, String)],
    mut index: usize,
    indent: usize,
) -> Result<(serde_json::Value, usize)> {
    let mut map = serde_json::Map::new();
    while index < lines.len() {
        let (line_indent, line) = &lines[index];
        if *line_indent < indent {
            break;
        }
        if *line_indent > indent {
            anyhow::bail!("unexpected indentation near: {line}");
        }
        if line.starts_with("- ") || line == "-" {
            break;
        }
        let Some((key, raw_value)) = split_yaml_key(line) else {
            anyhow::bail!("expected `key: value` near: {line}");
        };
        let key = unquote_yaml_key(key.trim())?;
        let raw_value = raw_value.trim();
        let value = if raw_value.is_empty() {
            index += 1;
            if index < lines.len() && lines[index].0 > indent {
                let (child, next) = parse_yaml_block(lines, index, lines[index].0)?;
                index = next;
                child
            } else {
                serde_json::Value::Null
            }
        } else {
            index += 1;
            parse_yaml_scalar(raw_value)?
        };
        map.insert(key, value);
    }
    Ok((serde_json::Value::Object(map), index))
}

fn parse_yaml_seq(
    lines: &[(usize, String)],
    mut index: usize,
    indent: usize,
) -> Result<(serde_json::Value, usize)> {
    let mut items = Vec::new();
    while index < lines.len() {
        let (line_indent, line) = &lines[index];
        if *line_indent != indent || !(line.starts_with("- ") || line == "-") {
            break;
        }
        let rest = line.strip_prefix("-").unwrap_or(line).trim();
        if rest.is_empty() {
            index += 1;
            if index < lines.len() && lines[index].0 > indent {
                let (child, next) = parse_yaml_block(lines, index, lines[index].0)?;
                items.push(child);
                index = next;
            } else {
                items.push(serde_json::Value::Null);
            }
            continue;
        }
        if let Some((key, raw_value)) = split_yaml_key(rest) {
            // `- name: value` starts a mapping whose remaining keys sit at the
            // next indentation level.
            let mut map = serde_json::Map::new();
            let key = unquote_yaml_key(key.trim())?;
            let raw_value = raw_value.trim();
            map.insert(
                key,
                if raw_value.is_empty() {
                    serde_json::Value::Null
                } else {
                    parse_yaml_scalar(raw_value)?
                },
            );
            index += 1;
            while index < lines.len() && lines[index].0 > indent {
                let child_indent = lines[index].0;
                let (child, next) = parse_yaml_map(lines, index, child_indent)?;
                if let serde_json::Value::Object(child_map) = child {
                    for (k, v) in child_map {
                        map.insert(k, v);
                    }
                }
                index = next;
            }
            items.push(serde_json::Value::Object(map));
        } else {
            items.push(parse_yaml_scalar(rest)?);
            index += 1;
        }
    }
    Ok((serde_json::Value::Array(items), index))
}

fn split_yaml_key(line: &str) -> Option<(&str, &str)> {
    let mut quote = None;
    let mut escaped = false;
    for (i, ch) in line.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' && active == '"' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' => quote = Some(ch),
            ':' => {
                let rest = &line[i + 1..];
                if rest.is_empty() || rest.starts_with(' ') {
                    return Some((&line[..i], rest));
                }
            }
            _ => {}
        }
    }
    None
}

fn unquote_yaml_key(key: &str) -> Result<String> {
    let value = parse_yaml_scalar(key)?;
    match value {
        serde_json::Value::String(text) => Ok(text),
        other => Ok(other.to_string()),
    }
}

fn parse_yaml_scalar(raw: &str) -> Result<serde_json::Value> {
    let raw = raw.trim();
    if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
        return serde_json::from_str::<String>(raw)
            .map(serde_json::Value::String)
            .map_err(|error| anyhow::anyhow!("invalid quoted string: {error}"));
    }
    if raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2 {
        return Ok(serde_json::Value::String(
            raw[1..raw.len() - 1].replace("''", "'"),
        ));
    }
    if raw.starts_with('[') && raw.ends_with(']') {
        let inner = raw[1..raw.len() - 1].trim();
        if inner.is_empty() {
            return Ok(serde_json::Value::Array(Vec::new()));
        }
        let mut items = Vec::new();
        let mut start = 0usize;
        let mut quote = None;
        let mut escaped = false;
        let mut depth = 0usize;
        for (i, ch) in inner.char_indices() {
            if let Some(active) = quote {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && active == '"' {
                    escaped = true;
                } else if ch == active {
                    quote = None;
                }
                continue;
            }
            match ch {
                '\'' | '"' => quote = Some(ch),
                '[' | '{' => depth += 1,
                ']' | '}' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    items.push(parse_yaml_scalar(inner[start..i].trim())?);
                    start = i + 1;
                }
                _ => {}
            }
            let _ = i;
        }
        items.push(parse_yaml_scalar(inner[start..].trim())?);
        return Ok(serde_json::Value::Array(items));
    }
    match raw {
        "true" | "True" | "TRUE" => return Ok(serde_json::Value::Bool(true)),
        "false" | "False" | "FALSE" => return Ok(serde_json::Value::Bool(false)),
        "null" | "Null" | "NULL" | "~" => return Ok(serde_json::Value::Null),
        _ => {}
    }
    if let Ok(number) = raw.parse::<i64>() {
        return Ok(serde_json::json!(number));
    }
    if let Ok(number) = raw.parse::<f64>()
        && raw.contains('.')
    {
        return Ok(serde_json::json!(number));
    }
    Ok(serde_json::Value::String(raw.to_string()))
}

/// Validate a skill's frontmatter.
pub fn validate_skill(frontmatter: &SkillFrontmatter) -> Result<()> {
    // Check for duplicate argument names
    let mut seen = std::collections::HashSet::new();
    for arg in &frontmatter.arguments {
        if !seen.insert(&arg.name) {
            return Err(anyhow::anyhow!("Duplicate argument name: {}", arg.name));
        }
    }

    // Validate enum arguments have values
    for arg in &frontmatter.arguments {
        if arg.arg_type == "enum" && arg.enum_values.is_empty() {
            return Err(anyhow::anyhow!(
                "Enum argument '{}' must have enum_values",
                arg.name
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn test_parse_skill_with_frontmatter() {
        let content = r#"---
name = "test-skill"
description = "A test skill"
version = "1.0.0"
author = "Test Author"
tags = ["test", "example"]
publish = false
requires = ["fs_read", "fs_write"]
---

# Test Skill

This is the skill content.
"#;

        let mut file = NamedTempFile::new().unwrap();
        file.write_all(content.as_bytes()).unwrap();
        file.flush().unwrap();

        let skill = parse_skill_file(file.path()).unwrap();

        assert_eq!(skill.metadata.name, "test-skill");
        assert_eq!(skill.metadata.description, "A test skill");
        assert_eq!(skill.metadata.version, "1.0.0");
        assert_eq!(skill.metadata.author, "Test Author");
        assert_eq!(skill.metadata.tags, vec!["test", "example"]);
        assert!(!skill.metadata.publish);
        assert_eq!(skill.metadata.requires, vec!["fs_read", "fs_write"]);
        assert_eq!(skill.content, "# Test Skill\n\nThis is the skill content.");
    }

    #[test]
    fn test_parse_skill_with_arguments() {
        let content = r#"---
name = "test-skill"
description = "A test skill with arguments"
arguments = [
  { name = "input", description = "Input file", type = "string", required = true },
  { name = "output", description = "Output file", type = "string", required = false, default = "out.txt" },
  { name = "mode", description = "Processing mode", type = "enum", enum_values = ["fast", "slow"], required = false }
]
---

Skill content here.
"#;

        let mut file = NamedTempFile::new().unwrap();
        file.write_all(content.as_bytes()).unwrap();
        file.flush().unwrap();

        let skill = parse_skill_file(file.path()).unwrap();

        assert_eq!(skill.arguments.len(), 3);
        assert_eq!(skill.arguments[0].name, "input");
        assert_eq!(skill.arguments[0].arg_type, "string");
        assert!(skill.arguments[0].required);
        assert_eq!(skill.arguments[1].name, "output");
        assert_eq!(
            skill.arguments[1].default,
            Some(serde_json::json!("out.txt"))
        );
        assert_eq!(skill.arguments[2].arg_type, "enum");
        assert_eq!(skill.arguments[2].enum_values, vec!["fast", "slow"]);
    }

    #[test]
    fn test_parse_repository_skill_yaml_header() {
        let content = include_str!("../../../skills/memnoth/SKILL.md");
        let skill = parse_skill_content(content).unwrap();
        assert_eq!(skill.metadata.name, "memnoth");
        assert!(
            skill
                .metadata
                .description
                .contains("Remember facts and decisions")
        );
        assert!(skill.content.contains("bi-temporal memory and code graph"));
    }

    #[test]
    fn test_parse_yaml_header_with_lists_and_arguments() {
        let content = r#"---
name: yaml-skill
description: A YAML described skill
tags: [one, "two words"]
arguments:
  - name: input
    description: Input file
    type: string
    required: true
  - name: mode
    description: Mode
    type: enum
    enum_values: [fast, slow]
    required: false
---

Body.
"#;
        let skill = parse_skill_content(content).unwrap();
        assert_eq!(skill.metadata.name, "yaml-skill");
        assert_eq!(skill.metadata.tags, vec!["one", "two words"]);
        assert_eq!(skill.arguments.len(), 2);
        assert_eq!(skill.arguments[0].name, "input");
        assert_eq!(skill.arguments[1].enum_values, vec!["fast", "slow"]);
        assert!(!skill.arguments[1].required);
        assert_eq!(skill.content, "Body.");
    }

    #[test]
    fn test_parse_skill_without_frontmatter() {
        let content = "# Just content\n\nNo frontmatter here.";

        let skill = parse_skill_content(content).unwrap();

        assert_eq!(skill.metadata.name, "unnamed");
        assert_eq!(skill.content, content);
    }

    #[test]
    fn test_validate_skill_duplicate_args() {
        let content = r#"---
name = "test"
description = "Test"
arguments = [
  { name = "foo", description = "First" },
  { name = "foo", description = "Second" }
]
---
"#;

        let skill = parse_skill_content(content).unwrap();
        let result = validate_skill(&skill);

        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Duplicate argument")
        );
    }
}
