//! Egg configuration file parsers (`config.files` in an egg): properties, ini, yaml,
//! json, xml and plain text, implementing Wings' replacement semantics.

use std::collections::HashMap;

use regex::Regex;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

#[derive(Debug, Clone)]
pub struct ConfigurationFile {
    pub file: String,
    pub parser: String,
    pub replace: Vec<Replacement>,
}

impl<'de> Deserialize<'de> for ConfigurationFile {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let obj = v
            .as_object()
            .ok_or_else(|| D::Error::custom("parser: configuration file must be an object"))?;
        for key in ["file", "parser", "replace"] {
            if !obj.contains_key(key) {
                return Err(D::Error::custom(format!(
                    "parser: configuration file is missing the \"{key}\" field"
                )));
            }
        }
        let file = obj["file"]
            .as_str()
            .ok_or_else(|| D::Error::custom("parser: file must be a string"))?
            .to_string();
        let parser = obj["parser"]
            .as_str()
            .ok_or_else(|| D::Error::custom("parser: parser must be a string"))?
            .to_string();
        let replace = match serde_json::from_value::<Vec<Replacement>>(obj["replace"].clone()) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(file = %file, error = %e, "failed to unmarshal configuration file replacement");
                vec![]
            }
        };
        Ok(Self {
            file,
            parser,
            replace,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Replacement {
    pub match_: String,
    pub if_value: String,
    pub replace_with: Value,
}

fn scalar_string(v: Option<&Value>, key: &str) -> Result<Option<String>, String> {
    match v {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(Value::Number(n)) => Ok(Some(n.to_string())),
        Some(Value::Bool(b)) => Ok(Some(b.to_string())),
        Some(Value::Null) => Ok(Some(String::new())),
        Some(_) => Err(format!(
            "parser: {key} must be a string, number, or boolean"
        )),
    }
}

impl<'de> Deserialize<'de> for Replacement {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let obj = v
            .as_object()
            .ok_or_else(|| D::Error::custom("parser: replacement must be an object"))?;
        let match_ = scalar_string(obj.get("match"), "match")
            .map_err(D::Error::custom)?
            .ok_or_else(|| D::Error::custom("parser: replacement is missing \"match\""))?;
        let if_value = scalar_string(obj.get("if_value"), "if_value")
            .map_err(D::Error::custom)?
            .unwrap_or_default();
        let replace_with = obj
            .get("replace_with")
            .or_else(|| obj.get("value"))
            .cloned()
            .ok_or_else(|| D::Error::custom("parser: replacement is missing \"replace_with\""))?;
        Ok(Self {
            match_,
            if_value,
            replace_with,
        })
    }
}

impl Replacement {
    /// Wings' `ReplaceValue.String()` rendering.
    pub fn replace_string(&self) -> String {
        value_string(&self.replace_with)
    }

    fn is_bool(&self) -> bool {
        self.replace_with.is_boolean()
    }

    /// Converts the looked-up value into the JSON type Wings would write.
    fn key_value(&self, value: &str) -> Value {
        if self.is_bool() {
            return Value::Bool(parse_go_bool(value));
        }
        if let Ok(i) = value.parse::<i64>() {
            return Value::from(i);
        }
        Value::String(value.to_string())
    }
}

fn value_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "<nil>".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        _ => "<invalid>".into(),
    }
}

fn parse_go_bool(s: &str) -> bool {
    matches!(s, "1" | "t" | "T" | "TRUE" | "true" | "True")
}

/// Values available for placeholder substitution.
#[derive(Debug, Clone, Default)]
pub struct TemplateContext {
    /// `config.docker.interface` / `config.docker.network.interface`.
    pub docker_interface: String,
    /// Extra `{{server.*}}` / `{{env.*}}` placeholders. The Pterodactyl panel already
    /// substitutes these, but other panels may leave them for the daemon.
    pub vars: HashMap<String, String>,
}

impl TemplateContext {
    fn config_json(&self) -> Value {
        serde_json::json!({
            "docker": {
                "interface": self.docker_interface,
                "network": { "interface": self.docker_interface }
            }
        })
    }
}

fn config_regex() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{\{\s?config\.([\w.-]+)\s?\}\}").unwrap())
}

fn other_placeholder_regex() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\{\{\s?((?:server|env)\.[\w.-]+)\s?\}\}").unwrap())
}

fn to_snake(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if c.is_uppercase() {
            let prev_lower =
                i > 0 && (chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit());
            let next_lower = chars.get(i + 1).map(|n| n.is_lowercase()).unwrap_or(false);
            if i > 0
                && (prev_lower || (next_lower && chars[i - 1].is_uppercase()))
                && !out.ends_with('_')
            {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else if *c == '-' || *c == ' ' {
            out.push('_');
        } else {
            out.push(*c);
        }
    }
    out
}

pub struct Parser<'a> {
    pub file: &'a ConfigurationFile,
    pub ctx: &'a TemplateContext,
}

impl Parser<'_> {
    /// Wings `LookupConfigurationValue`, extended with `{{server.*}}`/`{{env.*}}` support.
    pub fn lookup(&self, r: &Replacement) -> String {
        let Value::String(raw) = &r.replace_with else {
            return r.replace_string();
        };
        let mut out = raw.clone();
        if let Some(m) = config_regex().captures(raw) {
            let path: Vec<String> = m[1].split('.').map(to_snake).collect();
            let cfg = self.ctx.config_json();
            let mut cur = &cfg;
            let mut found = true;
            for p in &path {
                match cur.get(p) {
                    Some(v) => cur = v,
                    None => {
                        found = false;
                        break;
                    }
                }
            }
            if found && !cur.is_object() && !cur.is_array() {
                let val = match cur {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                out = config_regex()
                    .replace_all(raw, regex::NoExpand(&val))
                    .to_string();
            }
        }
        if !self.ctx.vars.is_empty() {
            out = other_placeholder_regex()
                .replace_all(&out, |c: &regex::Captures| {
                    self.ctx
                        .vars
                        .get(&c[1])
                        .cloned()
                        .unwrap_or_else(|| c[0].to_string())
                })
                .to_string();
        }
        out
    }

    pub fn parse(&self, data: &[u8]) -> anyhow::Result<Vec<u8>> {
        match self.file.parser.as_str() {
            "properties" => self.parse_properties(data),
            "file" => Ok(self.parse_text(data)),
            "yaml" | "yml" => self.parse_yaml(data),
            "json" => self.parse_json(data),
            "ini" => Ok(self.parse_ini(data)),
            "xml" => self.parse_xml(data),
            _ => Ok(data.to_vec()),
        }
    }

    fn parse_text(&self, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len());
        let text = data.strip_suffix(b"\n").unwrap_or(data);
        if data.is_empty() {
            return out;
        }
        for line in text.split(|c| *c == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let mut replaced = false;
            for r in &self.file.replace {
                if !line.starts_with(r.match_.as_bytes()) {
                    continue;
                }
                out.extend_from_slice(r.replace_string().as_bytes());
                replaced = true;
            }
            if !replaced {
                out.extend_from_slice(line);
            }
            out.push(b'\n');
        }
        out
    }

    fn parse_properties(&self, data: &[u8]) -> anyhow::Result<Vec<u8>> {
        let text = String::from_utf8_lossy(data);
        let mut header = String::new();
        for line in text.lines() {
            if !line.is_empty() && !line.starts_with('#') {
                break;
            }
            header.push_str(line);
            header.push('\n');
        }
        let mut props = properties::Properties::parse(&text);
        for r in &self.file.replace {
            let value = self.lookup(r);
            let current = props.get(&r.match_);
            if !r.if_value.is_empty() && current.map(|v| v != r.if_value).unwrap_or(true) {
                continue;
            }
            props.set(&r.match_, &value);
        }
        let mut out = header;
        for (k, v) in props.iter() {
            out.push_str(k);
            out.push('=');
            out.push_str(quote_to_ascii(v).trim_matches('"'));
            out.push('\n');
        }
        Ok(out.into_bytes())
    }

    fn parse_json(&self, data: &[u8]) -> anyhow::Result<Vec<u8>> {
        let mut v: Value = if data.iter().all(|c| c.is_ascii_whitespace()) {
            Value::Object(Map::new())
        } else {
            serde_json::from_slice(data)?
        };
        self.iterate_json(&mut v)?;
        let mut buf = Vec::new();
        let fmt = serde_json::ser::PrettyFormatter::with_indent(b"    ");
        let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
        serde::Serialize::serialize(&v, &mut ser)?;
        Ok(buf)
    }

    fn parse_yaml(&self, data: &[u8]) -> anyhow::Result<Vec<u8>> {
        let y: serde_yaml::Value = if data.iter().all(|c| c.is_ascii_whitespace()) {
            serde_yaml::Value::Mapping(Default::default())
        } else {
            serde_yaml::from_slice(data)?
        };
        let mut v = yaml_to_json(y);
        if v.is_null() {
            v = Value::Object(Map::new());
        }
        self.iterate_json(&mut v)?;
        Ok(serde_yaml::to_string(&v)?.into_bytes())
    }

    /// Wings `IterateOverJson`.
    pub fn iterate_json(&self, root: &mut Value) -> anyhow::Result<()> {
        for r in &self.file.replace {
            let value = self.lookup(r);
            if let Some((head, tail)) = r.match_.split_once(".*") {
                let head = head.trim_matches('.');
                let tail = tail.trim_matches('.');
                let target = if head.is_empty() {
                    Some(&mut *root)
                } else {
                    json_path_mut(root, head)
                };
                if let Some(target) = target {
                    let children: Vec<&mut Value> = match target {
                        Value::Array(a) => a.iter_mut().collect(),
                        Value::Object(o) => o.values_mut().collect(),
                        _ => vec![],
                    };
                    for child in children {
                        match set_at_pathway(r, child, tail, &value) {
                            Ok(()) | Err(PathError::NotFound) => {}
                            Err(e) => {
                                anyhow::bail!("failed to set config value of array child: {e:?}")
                            }
                        }
                    }
                }
                continue;
            }
            match set_at_pathway(r, root, &r.match_, &value) {
                Ok(()) | Err(PathError::NotFound) => {}
                Err(e) => {
                    anyhow::bail!("unable to set config value at pathway: {}: {e:?}", r.match_)
                }
            }
        }
        Ok(())
    }

    fn parse_ini(&self, data: &[u8]) -> Vec<u8> {
        let mut ini = ini::Ini::parse(&String::from_utf8_lossy(data));
        for r in &self.file.replace {
            let mut path: Vec<String> = Vec::new();
            let mut depth = 0i32;
            let mut cur = String::new();
            for c in r.match_.chars() {
                match c {
                    '[' => depth += 1,
                    ']' => depth -= 1,
                    '.' => {
                        if depth > 0 || path.len() == 1 {
                            cur.push(c);
                            continue;
                        }
                        path.push(std::mem::take(&mut cur));
                    }
                    other => cur.push(other),
                }
            }
            path.push(cur);
            let value = self.lookup(r);
            let (section, key) = if path.len() == 2 {
                (path[0].clone(), path[1].clone())
            } else {
                (String::new(), path[0].clone())
            };
            ini.set(&section, &key, &value);
        }
        ini.render().into_bytes()
    }

    fn parse_xml(&self, data: &[u8]) -> anyhow::Result<Vec<u8>> {
        let attr_re = Regex::new(r"^\[([\w]+)='(.*)'\]$").unwrap();
        let mut root: Option<xmltree::Element> = if data.iter().all(|c| c.is_ascii_whitespace()) {
            None
        } else {
            Some(xmltree::Element::parse(data)?)
        };
        for (i, r) in self.file.replace.iter().enumerate() {
            let value = self.lookup(r);
            let parts: Vec<&str> = r.match_.split('.').collect();
            if i == 0 && root.is_none() {
                root = Some(xmltree::Element::new(parts[0]));
            }
            let Some(rt) = root.as_mut() else { continue };
            if !r.match_.contains('*') {
                let mut el = &mut *rt;
                for tag in &parts[1..] {
                    let idx = el
                        .children
                        .iter()
                        .position(|c| matches!(c, xmltree::XMLNode::Element(e) if e.name == *tag));
                    let idx = match idx {
                        Some(i) => i,
                        None => {
                            el.children
                                .push(xmltree::XMLNode::Element(xmltree::Element::new(tag)));
                            el.children.len() - 1
                        }
                    };
                    el = match &mut el.children[idx] {
                        xmltree::XMLNode::Element(e) => e,
                        _ => unreachable!(),
                    };
                }
            }
            let mut targets: Vec<&mut xmltree::Element> = Vec::new();
            if parts[0] == "*" || rt.name == parts[0] {
                collect_xml(rt, &parts[1..], &mut targets);
            }
            for el in targets {
                if let Some(c) = attr_re.captures(&value) {
                    el.attributes.insert(c[1].to_string(), c[2].to_string());
                } else {
                    el.children.retain(|c| {
                        !matches!(c, xmltree::XMLNode::Text(_) | xmltree::XMLNode::CData(_))
                    });
                    el.children.insert(0, xmltree::XMLNode::Text(value.clone()));
                }
            }
        }
        let Some(rt) = root else {
            return Ok(data.to_vec());
        };
        let mut out = Vec::new();
        let cfg = xmltree::EmitterConfig::new()
            .perform_indent(true)
            .indent_string("  ")
            .write_document_declaration(true);
        rt.write_with_config(&mut out, cfg)?;
        out.push(b'\n');
        Ok(out)
    }
}

fn collect_xml<'a>(
    el: &'a mut xmltree::Element,
    rest: &[&str],
    out: &mut Vec<&'a mut xmltree::Element>,
) {
    if rest.is_empty() {
        out.push(el);
        return;
    }
    for c in el.children.iter_mut() {
        if let xmltree::XMLNode::Element(e) = c {
            if rest[0] == "*" || e.name == rest[0] {
                collect_xml(e, &rest[1..], out);
            }
        }
    }
}

fn yaml_to_json(y: serde_yaml::Value) -> Value {
    match y {
        serde_yaml::Value::Null => Value::Null,
        serde_yaml::Value::Bool(b) => Value::Bool(b),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::from(i)
            } else if let Some(u) = n.as_u64() {
                Value::from(u)
            } else {
                serde_json::Number::from_f64(n.as_f64().unwrap_or(0.0))
                    .map(Value::Number)
                    .unwrap_or(Value::Null)
            }
        }
        serde_yaml::Value::String(s) => Value::String(s),
        serde_yaml::Value::Sequence(seq) => {
            Value::Array(seq.into_iter().map(yaml_to_json).collect())
        }
        serde_yaml::Value::Mapping(m) => {
            let mut out = Map::new();
            for (k, v) in m {
                let key = match k {
                    serde_yaml::Value::String(s) => s,
                    serde_yaml::Value::Number(n) => n.to_string(),
                    serde_yaml::Value::Bool(b) => b.to_string(),
                    serde_yaml::Value::Null => "null".into(),
                    other => serde_yaml::to_string(&other)
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                };
                out.insert(key, yaml_to_json(v));
            }
            Value::Object(out)
        }
        serde_yaml::Value::Tagged(t) => yaml_to_json(t.value),
    }
}

#[derive(Debug)]
pub enum PathError {
    NotFound,
    Collision,
}

fn split_path(path: &str) -> Vec<String> {
    path.split('.')
        .map(|s| s.replace("~1", ".").replace("~0", "~"))
        .collect()
}

fn json_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for seg in split_path(path) {
        cur = match cur {
            Value::Object(o) => o.get(&seg)?,
            Value::Array(a) => a.get(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

fn json_path_mut<'a>(v: &'a mut Value, path: &str) -> Option<&'a mut Value> {
    let mut cur = v;
    for seg in split_path(path) {
        cur = match cur {
            Value::Object(o) => o.get_mut(&seg)?,
            Value::Array(a) => a.get_mut(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// gabs `SetP`: creates intermediate objects as needed.
fn set_p(root: &mut Value, path: &str, value: Value) -> Result<(), PathError> {
    let segs = split_path(path);
    let mut cur = root;
    for (i, seg) in segs.iter().enumerate() {
        let last = i == segs.len() - 1;
        if cur.is_null() {
            *cur = Value::Object(Map::new());
        }
        match cur {
            Value::Object(o) => {
                if last {
                    o.insert(seg.clone(), value);
                    return Ok(());
                }
                cur = o
                    .entry(seg.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
            }
            Value::Array(a) => {
                let idx: usize = seg.parse().map_err(|_| PathError::Collision)?;
                let el = a.get_mut(idx).ok_or(PathError::Collision)?;
                if last {
                    *el = value;
                    return Ok(());
                }
                cur = el;
            }
            _ => return Err(PathError::Collision),
        }
    }
    Ok(())
}

fn set_value_at_path(root: &mut Value, path: &str, value: Value) -> Result<(), PathError> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^([^\[\]]+)\[([\d]+)](\..+)?$").unwrap());
    let Some(m) = re.captures(path) else {
        return set_p(root, path, value);
    };
    let arr_path = m.get(1).unwrap().as_str().to_string();
    let idx: usize = m[2].parse().unwrap_or(0);
    let rest = m
        .get(3)
        .map(|r| r.as_str().trim_start_matches('.').to_string());
    let exists = json_path(root, &arr_path)
        .and_then(|v| v.as_array())
        .map(|a| idx < a.len())
        .unwrap_or(false);
    if !exists {
        let is_array = json_path(root, &arr_path)
            .map(|v| v.is_array())
            .unwrap_or(false);
        let missing = json_path(root, &arr_path).is_none();
        if idx != 0 || !(missing || !is_array) {
            return Err(PathError::Collision);
        }
        let seed = if rest.is_some() {
            Value::Array(vec![Value::Object(Map::new())])
        } else {
            Value::Array(vec![Value::Null])
        };
        set_p(root, &arr_path, seed)?;
    }
    let el = json_path_mut(root, &arr_path)
        .and_then(|v| v.as_array_mut())
        .and_then(|a| a.get_mut(idx))
        .ok_or(PathError::NotFound)?;
    match rest {
        Some(r) => set_p(el, &r, value),
        None => {
            *el = value;
            Ok(())
        }
    }
}

fn value_at_path(root: &Value, path: &str) -> String {
    match json_path(root, path) {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => "null".into(),
    }
}

fn set_at_pathway(
    r: &Replacement,
    root: &mut Value,
    path: &str,
    value: &str,
) -> Result<(), PathError> {
    if r.if_value.is_empty() {
        return set_value_at_path(root, path, r.key_value(value));
    }
    if let Some(pattern) = r.if_value.strip_prefix("regex:") {
        if json_path(root, path).is_none() {
            return Err(PathError::NotFound);
        }
        let re = match Regex::new(pattern) {
            Ok(re) => re,
            Err(e) => {
                tracing::warn!(if_value = pattern, error = %e, "configuration if_value using invalid regexp, cannot perform replacement");
                return Ok(());
            }
        };
        let v = value_at_path(root, path);
        if re.is_match(&v) {
            let replaced = re.replace_all(&v, value).to_string();
            return set_value_at_path(root, path, Value::String(replaced));
        }
        return Ok(());
    }
    if json_path(root, path).is_some() && value_at_path(root, path) != r.if_value {
        return Ok(());
    }
    set_value_at_path(root, path, r.key_value(value))
}

/// Go's `strconv.QuoteToASCII`.
pub fn quote_to_ascii(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if (' '..='~').contains(&c) => out.push(c),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c if (c as u32) <= 0xffff => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push('"');
    out
}

mod properties {
    /// Minimal Java .properties model preserving key order (magiconair/properties).
    pub struct Properties {
        entries: Vec<(String, String)>,
    }

    impl Properties {
        pub fn parse(text: &str) -> Self {
            let mut entries: Vec<(String, String)> = Vec::new();
            let mut logical = String::new();
            let mut continuing = false;
            for raw in text.lines() {
                let line = if continuing { raw.trim_start() } else { raw };
                let trailing_bs = line.chars().rev().take_while(|c| *c == '\\').count();
                if trailing_bs % 2 == 1 {
                    logical.push_str(&line[..line.len() - 1]);
                    continuing = true;
                    continue;
                }
                logical.push_str(line);
                continuing = false;
                let l = std::mem::take(&mut logical);
                let t = l.trim_start();
                if t.is_empty() || t.starts_with('#') || t.starts_with('!') {
                    continue;
                }
                let (k, v) = split_kv(t);
                let k = unescape(&k);
                let v = unescape(&v);
                if let Some(e) = entries.iter_mut().find(|(ek, _)| *ek == k) {
                    e.1 = v;
                } else {
                    entries.push((k, v));
                }
            }
            if !logical.is_empty() {
                let t = logical.trim_start().to_string();
                if !t.is_empty() && !t.starts_with('#') && !t.starts_with('!') {
                    let (k, v) = split_kv(&t);
                    entries.push((unescape(&k), unescape(&v)));
                }
            }
            Self { entries }
        }

        pub fn get(&self, k: &str) -> Option<&str> {
            self.entries
                .iter()
                .find(|(ek, _)| ek == k)
                .map(|(_, v)| v.as_str())
        }

        pub fn set(&mut self, k: &str, v: &str) {
            if let Some(e) = self.entries.iter_mut().find(|(ek, _)| ek == k) {
                e.1 = v.to_string();
            } else {
                self.entries.push((k.to_string(), v.to_string()));
            }
        }

        pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
            self.entries.iter().map(|(k, v)| (k.as_str(), v.as_str()))
        }
    }

    fn split_kv(line: &str) -> (String, String) {
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        let mut key = String::new();
        while i < chars.len() {
            let c = chars[i];
            if c == '\\' && i + 1 < chars.len() {
                key.push(c);
                key.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '=' || c == ':' || c.is_whitespace() {
                break;
            }
            key.push(c);
            i += 1;
        }
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i < chars.len() && (chars[i] == '=' || chars[i] == ':') {
            i += 1;
        }
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        (key, chars[i..].iter().collect())
    }

    fn unescape(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('f') => out.push('\x0c'),
                Some('u') => {
                    let hex: String = (0..4).filter_map(|_| it.next()).collect();
                    if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                Some(other) => out.push(other),
                None => {}
            }
        }
        out
    }
}

mod ini {
    /// Order preserving INI document that rewrites only the keys it touches.
    pub struct Ini {
        sections: Vec<Section>,
    }

    struct Section {
        name: String,
        header: Option<String>,
        lines: Vec<Line>,
    }

    enum Line {
        Raw(String),
        Kv {
            key: String,
            value: String,
            raw: Option<String>,
        },
    }

    impl Ini {
        pub fn parse(text: &str) -> Self {
            let mut sections = vec![Section {
                name: String::new(),
                header: None,
                lines: vec![],
            }];
            for line in text.lines() {
                let t = line.trim();
                if t.starts_with('[') && t.ends_with(']') {
                    sections.push(Section {
                        name: t[1..t.len() - 1].trim().to_string(),
                        header: Some(line.to_string()),
                        lines: vec![],
                    });
                    continue;
                }
                let cur = sections.last_mut().unwrap();
                if t.is_empty() || t.starts_with(';') || t.starts_with('#') {
                    cur.lines.push(Line::Raw(line.to_string()));
                    continue;
                }
                let split = t.find(['=', ':']);
                match split {
                    Some(i) => cur.lines.push(Line::Kv {
                        key: t[..i].trim().to_string(),
                        value: t[i + 1..].trim().to_string(),
                        raw: Some(line.to_string()),
                    }),
                    None => cur.lines.push(Line::Kv {
                        key: t.to_string(),
                        value: String::new(),
                        raw: Some(line.to_string()),
                    }),
                }
            }
            Self { sections }
        }

        pub fn set(&mut self, section: &str, key: &str, value: &str) {
            let idx = match self.sections.iter().position(|s| s.name == section) {
                Some(i) => i,
                None => {
                    self.sections.push(Section {
                        name: section.to_string(),
                        header: Some(format!("[{section}]")),
                        lines: vec![],
                    });
                    self.sections.len() - 1
                }
            };
            let s = &mut self.sections[idx];
            for l in s.lines.iter_mut() {
                if let Line::Kv {
                    key: k,
                    value: v,
                    raw,
                } = l
                {
                    if k == key {
                        *v = value.to_string();
                        *raw = None;
                        return;
                    }
                }
            }
            // Insert after the last key so trailing blank lines stay at the end.
            let pos = s
                .lines
                .iter()
                .rposition(|l| matches!(l, Line::Kv { .. }))
                .map(|p| p + 1)
                .unwrap_or(s.lines.len());
            s.lines.insert(
                pos,
                Line::Kv {
                    key: key.to_string(),
                    value: value.to_string(),
                    raw: None,
                },
            );
        }

        pub fn render(&self) -> String {
            let mut out = String::new();
            for s in &self.sections {
                if let Some(h) = &s.header {
                    if !out.is_empty() && !out.ends_with("\n\n") {
                        // keep sections visually separated like go-ini
                    }
                    out.push_str(h);
                    out.push('\n');
                }
                for l in &s.lines {
                    match l {
                        Line::Raw(r) => out.push_str(r),
                        Line::Kv { raw: Some(r), .. } => out.push_str(r),
                        Line::Kv {
                            key,
                            value,
                            raw: None,
                        } => {
                            out.push_str(key);
                            out.push_str(" = ");
                            out.push_str(value);
                        }
                    }
                    out.push('\n');
                }
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(parser: &str, replace: Value) -> ConfigurationFile {
        serde_json::from_value(
            serde_json::json!({"file": "x", "parser": parser, "replace": replace}),
        )
        .unwrap()
    }

    fn run(parser: &str, replace: Value, input: &str) -> String {
        let f = cfg(parser, replace);
        let ctx = TemplateContext {
            docker_interface: "172.18.0.1".into(),
            vars: HashMap::from([("server.build.default.port".to_string(), "25565".to_string())]),
        };
        String::from_utf8(
            Parser {
                file: &f,
                ctx: &ctx,
            }
            .parse(input.as_bytes())
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn properties_parser() {
        let out = run(
            "properties",
            serde_json::json!([
                {"match": "server-port", "replace_with": "25565"},
                {"match": "server-ip", "replace_with": "0.0.0.0"},
                {"match": "enable-query", "replace_with": "true"},
                {"match": "online-mode", "if_value": "false", "replace_with": "true"},
                {"match": "motd", "replace_with": "Héllo"}
            ]),
            "#Minecraft server properties\n#Mon Jan 01\nserver-port=1\nmotd=A Minecraft Server\nonline-mode=true\nlevel-name=world\n",
        );
        assert_eq!(
            out,
            "#Minecraft server properties\n#Mon Jan 01\nserver-port=25565\nmotd=H\\u00e9llo\nonline-mode=true\nlevel-name=world\nserver-ip=0.0.0.0\nenable-query=true\n"
        );
    }

    #[test]
    fn yaml_parser_with_wildcards_and_config_placeholders() {
        let out = run(
            "yaml",
            serde_json::json!([
                {"match": "listeners[0].host", "replace_with": "0.0.0.0:{{server.build.default.port}}"},
                {"match": "servers.*.address", "replace_with": "{{config.docker.interface}}:25566"},
                {"match": "online_mode", "replace_with": true},
                {"match": "player_limit", "replace_with": "{{ config.docker.interface }}"},
                {"match": "ip_forward", "if_value": "regex:^fal(se)$", "replace_with": "tru$1"}
            ]),
            "listeners:\n- host: 0.0.0.0:25577\n  motd: hi\nservers:\n  lobby:\n    address: localhost:1\n  hub:\n    address: localhost:2\nonline_mode: false\nip_forward: false\n",
        );
        let v: serde_yaml::Value = serde_yaml::from_str(&out).unwrap();
        assert_eq!(v["listeners"][0]["host"], "0.0.0.0:25565");
        assert_eq!(v["listeners"][0]["motd"], "hi");
        assert_eq!(v["servers"]["lobby"]["address"], "172.18.0.1:25566");
        assert_eq!(v["servers"]["hub"]["address"], "172.18.0.1:25566");
        assert_eq!(v["online_mode"], true);
        assert_eq!(v["player_limit"], "172.18.0.1");
        assert_eq!(v["ip_forward"], "truse");
    }

    #[test]
    fn json_parser() {
        let out = run(
            "json",
            serde_json::json!([
                {"match": "server.port", "replace_with": "{{server.build.default.port}}"},
                {"match": "server.name", "if_value": "old", "replace_with": "new"},
                {"match": "server.keep", "if_value": "x", "replace_with": "changed"},
                {"match": "list[0]", "replace_with": "first"},
                {"match": "created.deep.key", "replace_with": "v"}
            ]),
            r#"{"server": {"port": 1, "name": "old", "keep": "y"}}"#,
        );
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["server"]["port"], 25565);
        assert_eq!(v["server"]["name"], "new");
        assert_eq!(v["server"]["keep"], "y");
        assert_eq!(v["list"][0], "first");
        assert_eq!(v["created"]["deep"]["key"], "v");
        assert!(out.contains("\n    \""), "json uses 4 space indent");
    }

    #[test]
    fn ini_parser() {
        let out = run(
            "ini",
            serde_json::json!([
                {"match": "Server.Port", "replace_with": "{{server.build.default.port}}"},
                {"match": "rootkey", "replace_with": "1"},
                {"match": "New.dotted.key", "replace_with": "x"}
            ]),
            "; comment\n[Server]\nPort = 7777\nName=Game\n",
        );
        assert_eq!(
            out,
            "; comment\nrootkey = 1\n[Server]\nPort = 25565\nName=Game\n[New]\ndotted.key = x\n"
        );
    }

    #[test]
    fn xml_parser() {
        let out = run(
            "xml",
            serde_json::json!([
                {"match": "config.server.port", "replace_with": "{{server.build.default.port}}"},
                {"match": "config.server.bind", "replace_with": "[host='0.0.0.0']"},
                {"match": "config.items.*", "replace_with": "z"}
            ]),
            "<?xml version=\"1.0\"?><config><server><port>1</port></server><items><a>1</a><b>2</b></items></config>",
        );
        let el = xmltree::Element::parse(out.as_bytes()).unwrap();
        let server = el.get_child("server").unwrap();
        assert_eq!(
            server.get_child("port").unwrap().get_text().unwrap(),
            "25565"
        );
        assert_eq!(
            server.get_child("bind").unwrap().attributes["host"],
            "0.0.0.0"
        );
        assert_eq!(
            el.get_child("items")
                .unwrap()
                .get_child("b")
                .unwrap()
                .get_text()
                .unwrap(),
            "z"
        );
    }

    #[test]
    fn text_file_parser() {
        let out = run(
            "file",
            serde_json::json!([{"match": "port=", "replace_with": "port=25565"}]),
            "name=x\nport=1\n",
        );
        assert_eq!(out, "name=x\nport=25565\n");
    }

    #[test]
    fn rejects_incomplete_definitions() {
        assert!(
            serde_json::from_value::<ConfigurationFile>(serde_json::json!({"file": "a"})).is_err()
        );
        let f: ConfigurationFile = serde_json::from_value(
            serde_json::json!({"file": "a", "parser": "json", "replace": "bad"}),
        )
        .unwrap();
        assert!(f.replace.is_empty());
    }

    #[test]
    fn quote_ascii_matches_go() {
        assert_eq!(quote_to_ascii("a\"b\\c\n§"), "\"a\\\"b\\\\c\\n\\u00a7\"");
        assert_eq!(quote_to_ascii("😀"), "\"\\U0001f600\"");
    }
}
