//! Edit only plain boolean tokens or insert complete block-mapping lines.
//! Validate the decoded YAML on both sides. Never reserialize user YAML or
//! put the Markdown body, comments or unrelated fields into the ledger.
use crate::Error;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use yaml_serde::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Field {
    DisableModelInvocation,
    UserInvocable,
    DisableSlashCommand,
    AllowImplicitInvocation,
}
impl Field {
    fn key(self) -> &'static str {
        match self {
            Self::DisableModelInvocation => "disable-model-invocation",
            Self::UserInvocable => "user-invocable",
            Self::DisableSlashCommand => "disable-slash-command",
            Self::AllowImplicitInvocation => "allow_implicit_invocation",
        }
    }
    fn value(self) -> bool {
        matches!(
            self,
            Self::DisableModelInvocation | Self::DisableSlashCommand
        )
    }
    pub fn codex(self) -> bool {
        self == Self::AllowImplicitInvocation
    }
}

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    pub fields: BTreeMap<Field, Option<bool>>,
    created_mapping: bool,
    created_file: bool,
    created_agents: bool,
    added_newline: bool,
}
impl Policy {
    pub fn remove_agents(&self) -> bool {
        self.created_agents
    }
}

fn parse(yaml: &str) -> Result<Value, Error> {
    let value: Value = yaml_serde::from_str(yaml).map_err(|_| Error::InvalidSkill)?;
    match value {
        Value::Null => Ok(Value::Mapping(Default::default())),
        Value::Mapping(_) => Ok(value),
        _ => Err(Error::InvalidSkill),
    }
}

fn split(text: &str) -> Result<Option<(&str, &str, &str)>, Error> {
    let Some(first) = text
        .split_inclusive('\n')
        .next()
        .filter(|l| l.trim_end() == "---")
    else {
        return Ok(None);
    };
    let mut offset = first.len();
    for line in text[offset..].split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Ok(Some((first, &text[first.len()..offset], &text[offset..])));
        }
        offset += line.len()
    }
    Err(Error::InvalidSkill)
}

fn block(yaml: &str, codex: bool) -> Result<(usize, usize), Error> {
    if !codex {
        return Ok((0, 0));
    }
    let mut start = None;
    let mut pos = 0;
    for line in yaml.split_inclusive('\n') {
        let trimmed = line.trim();
        if let Some(offset) = start {
            if !trimmed.is_empty() && !trimmed.starts_with('#') {
                let indent = line.len() - line.trim_start().len();
                return Ok((offset, if indent == 0 { 2 } else { indent }));
            }
        }
        if line.split('#').next().unwrap().trim_end() == "policy:" {
            start = Some(pos + line.len())
        }
        pos += line.len()
    }
    Ok((start.ok_or(Error::InvalidSkill)?, 2))
}

fn mapping(yaml: &Value, codex: bool) -> Result<&Value, Error> {
    if codex {
        yaml.get("policy")
            .filter(|v| v.is_mapping() || v.is_null())
            .ok_or(Error::InvalidSkill)
    } else {
        Ok(yaml)
    }
}

fn edit(
    yaml: &mut String,
    field: Field,
    to: Option<bool>,
    newline: &str,
) -> Result<Option<bool>, Error> {
    let key = field.key();
    let codex = field.codex();
    let parsed = parse(yaml)?;
    let value = mapping(&parsed, codex)?.get(key);
    let old = value
        .map(|v| v.as_bool().ok_or(Error::InvalidSkill))
        .transpose()?;
    if old == to {
        return Ok(old);
    }
    let (start, indent) = block(yaml, codex)?;
    if let Some(previous) = old {
        let mut pos = start;
        let mut found = false;
        for line in yaml[start..].split_inclusive('\n') {
            let stripped = line.trim_start();
            let spaces = line.len() - stripped.len();
            if !stripped.is_empty() && !stripped.starts_with('#') && spaces < indent {
                break;
            }
            if spaces == indent {
                if let Some(rest) = stripped
                    .strip_prefix(key)
                    .and_then(|s| s.trim_start().strip_prefix(':'))
                {
                    let rest = rest.trim_start();
                    let token = rest.split_whitespace().next().ok_or(Error::InvalidSkill)?;
                    if token != previous.to_string() {
                        return Err(Error::InvalidSkill);
                    }
                    let at = pos + line.len() - rest.len();
                    if let Some(next) = to {
                        yaml.replace_range(at..at + token.len(), &next.to_string());
                    } else {
                        if line.contains('#') {
                            return Err(Error::SkillConflict);
                        }
                        yaml.replace_range(pos..pos + line.len(), "");
                    }
                    found = true;
                    break;
                }
            }
            pos += line.len();
        }
        if !found {
            return Err(Error::InvalidSkill);
        }
    } else if let Some(next) = to {
        yaml.insert_str(
            start,
            &format!("{}{key}: {next}{newline}", " ".repeat(indent)),
        );
    }
    let decoded = parse(yaml)?;
    if mapping(&decoded, codex)?.get(key).and_then(Value::as_bool) != to {
        return Err(Error::InvalidSkill);
    }
    Ok(old)
}

/// Remove the previous overlay first. This makes independently enabling and
/// releasing either policy reversible, even if a boolean already existed.
pub fn render(
    raw: Option<&str>,
    previous: &Policy,
    fields: &[Field],
    codex: bool,
    agents_exists: bool,
) -> Result<(Option<String>, Policy), Error> {
    if fields
        .iter()
        .chain(previous.fields.keys())
        .any(|f| f.codex() != codex)
    {
        return Err(Error::InvalidState);
    }
    let text = raw.unwrap_or("");
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let parts = if codex { None } else { split(text)? };
    let mut yaml = if codex {
        text.to_owned()
    } else {
        parts.map_or("", |p| p.1).to_owned()
    };
    for (&field, &old) in &previous.fields {
        if mapping(&parse(&yaml)?, codex)?
            .get(field.key())
            .and_then(Value::as_bool)
            != Some(field.value())
        {
            return Err(Error::SkillConflict);
        }
        edit(&mut yaml, field, old, nl)?;
    }
    let mut has_mapping = if codex {
        parse(&yaml)?.get("policy").is_some()
    } else {
        parts.is_some()
    };
    if previous.created_mapping {
        if codex {
            if let Some(rest) = yaml.strip_prefix(&format!("policy:{nl}")) {
                if parse(rest)?.get("policy").is_none()
                    && parse(&yaml)?.get("policy").is_some_and(Value::is_null)
                {
                    yaml = rest.to_owned();
                    has_mapping = false;
                }
            }
        } else if yaml.is_empty() {
            has_mapping = false
        }
    }
    if previous.added_newline && yaml.ends_with(nl) {
        yaml.truncate(yaml.len() - nl.len())
    }
    let missing = raw.is_none() || previous.created_file && yaml.is_empty();
    let mut next = Policy::default();
    if !fields.is_empty() {
        next.created_mapping = !has_mapping;
        next.created_file = missing;
        next.created_agents = codex && (!agents_exists || previous.created_agents);
        if codex && !has_mapping {
            yaml.insert_str(0, &format!("policy:{nl}"));
        } else if codex && block(&yaml, true)?.0 == yaml.len() && !yaml.ends_with('\n') {
            yaml.push_str(nl);
            next.added_newline = true;
        }
        for &field in fields {
            let old = edit(&mut yaml, field, Some(field.value()), nl)?;
            next.fields.insert(field, old);
        }
    }
    let output = if codex {
        if missing && fields.is_empty() {
            None
        } else {
            Some(yaml)
        }
    } else if let Some((start, _, tail)) = parts {
        if !has_mapping && fields.is_empty() {
            Some(tail.split_once('\n').map_or("", |p| p.1).to_owned())
        } else {
            Some(format!("{start}{yaml}{tail}"))
        }
    } else if fields.is_empty() {
        Some(text.to_owned())
    } else {
        Some(format!("---{nl}{yaml}---{nl}{text}"))
    };
    Ok((output, next))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_edits_and_inverse() {
        use Field::*;
        for (input,fields,codex) in [
            ("---\r\nname: demo # keep\r\nuser-invocable: true # keep\r\n---\r\ntext",vec![DisableModelInvocation,UserInvocable,DisableSlashCommand],false),
            ("text",vec![UserInvocable],false),
            ("interface:\n  name: 'demo'\npolicy: # retain\n    allow_implicit_invocation: true # keep\n    other: x",vec![AllowImplicitInvocation],true),
            ("interface:\n  name: 'demo'",vec![AllowImplicitInvocation],true)
        ]{
            let (new,p)=render(Some(input),&Policy::default(),&fields,codex,true).unwrap();
            let (restored,_)=render(new.as_deref(),&p,&[],codex,true).unwrap();
            assert_eq!(restored.as_deref(),Some(input));
        }
    }
}
