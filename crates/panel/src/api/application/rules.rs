//! A small Laravel-compatible validator.
//!
//! Pterodactyl validates every API request (and every egg variable) with
//! Laravel rule strings such as `required|string|max:191`. Clients rely on the
//! exact error messages and on `meta.rule`, so this module reproduces Laravel's
//! semantics for the rules Pterodactyl and common eggs use: implicit rules,
//! `sometimes`, `nullable`, `bail`, size rules that switch between string
//! length, numbers and array counts, wildcard fields (`ports.*`), custom
//! attribute names, and the database rules `unique`/`exists`.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

use crate::db::Db;
use crate::error::{ApiError, ApiResult, FieldError};

static MESSAGES_JSON: &str = include_str!("laravel_messages.json");

fn messages() -> &'static Value {
    static M: OnceLock<Value> = OnceLock::new();
    M.get_or_init(|| serde_json::from_str(MESSAGES_JSON).expect("bundled validation messages"))
}

/// Rule names Laravel treats as implicit (they run even when the field is missing).
const IMPLICIT: &[&str] = &[
    "accepted",
    "accepted_if",
    "declined",
    "declined_if",
    "filled",
    "missing",
    "missing_if",
    "missing_unless",
    "missing_with",
    "missing_with_all",
    "present",
    "required",
    "required_if",
    "required_if_accepted",
    "required_unless",
    "required_with",
    "required_with_all",
    "required_without",
    "required_without_all",
    "required_array_keys",
];

/// Every rule name Laravel 10 knows; used to refuse unknown rules in egg variables.
pub const KNOWN_RULES: &[&str] = &[
    "accepted",
    "accepted_if",
    "active_url",
    "after",
    "after_or_equal",
    "alpha",
    "alpha_dash",
    "alpha_num",
    "array",
    "ascii",
    "bail",
    "before",
    "before_or_equal",
    "between",
    "boolean",
    "bool",
    "confirmed",
    "current_password",
    "date",
    "date_equals",
    "date_format",
    "decimal",
    "declined",
    "declined_if",
    "different",
    "digits",
    "digits_between",
    "dimensions",
    "distinct",
    "doesnt_start_with",
    "doesnt_end_with",
    "email",
    "ends_with",
    "enum",
    "exclude",
    "exclude_if",
    "exclude_unless",
    "exclude_with",
    "exclude_without",
    "exists",
    "file",
    "filled",
    "gt",
    "gte",
    "image",
    "in",
    "in_array",
    "int",
    "integer",
    "ip",
    "ipv4",
    "ipv6",
    "json",
    "lowercase",
    "lt",
    "lte",
    "mac_address",
    "max",
    "max_digits",
    "mimetypes",
    "mimes",
    "min",
    "min_digits",
    "missing",
    "missing_if",
    "missing_unless",
    "missing_with",
    "missing_with_all",
    "multiple_of",
    "not_in",
    "not_regex",
    "nullable",
    "numeric",
    "present",
    "prohibited",
    "prohibited_if",
    "prohibited_unless",
    "prohibits",
    "regex",
    "required",
    "required_if",
    "required_if_accepted",
    "required_unless",
    "required_with",
    "required_with_all",
    "required_without",
    "required_without_all",
    "required_array_keys",
    "same",
    "size",
    "sometimes",
    "starts_with",
    "string",
    "timezone",
    "unique",
    "uppercase",
    "url",
    "ulid",
    "uuid",
];

/// One rule on a field.
pub enum Rule {
    /// A Laravel rule written as text, e.g. `max:191`.
    Text(String),
    /// `unique` against `table.column`, optionally ignoring one row and with extra equality constraints.
    Unique {
        table: &'static str,
        column: String,
        ignore: Option<(String, u64)>,
        wheres: Vec<(String, Value)>,
    },
    /// `exists` in `table.column` with optional extra SQL (trusted, written in code).
    Exists {
        table: &'static str,
        column: String,
        extra: Option<String>,
    },
    /// Pterodactyl's `Username` rule (`p_username`).
    Username,
    /// A rule written in code: name used in `meta.rule`, check returns true when it passes,
    /// and the message (with `:attribute` placeholders).
    Custom {
        name: &'static str,
        check: Box<dyn Fn(&Value) -> bool + Send + Sync>,
        message: String,
    },
}

impl Rule {
    fn name(&self) -> String {
        match self {
            Rule::Text(t) => rule_name(t),
            Rule::Unique { .. } => "unique".into(),
            Rule::Exists { .. } => "exists".into(),
            Rule::Username => "p_username".into(),
            Rule::Custom { name, .. } => (*name).into(),
        }
    }
}

impl From<&str> for Rule {
    fn from(s: &str) -> Self {
        Rule::Text(s.to_string())
    }
}

impl From<String> for Rule {
    fn from(s: String) -> Self {
        Rule::Text(s)
    }
}

/// Snake-cased rule name, the way Pterodactyl reports it in `meta.rule`.
fn rule_name(t: &str) -> String {
    let n = t.split(':').next().unwrap_or(t).trim();
    match n {
        "notIn" => "not_in".into(),
        "int" => "integer".into(),
        "bool" => "boolean".into(),
        _ => snake(n),
    }
}

fn rule_params(t: &str) -> Vec<String> {
    match t.split_once(':') {
        None => vec![],
        Some((name, rest)) => {
            let name = name.trim();
            if name == "regex" || name == "not_regex" {
                vec![rest.to_string()]
            } else {
                parse_csv(rest)
            }
        }
    }
}

/// str_getcsv-like split used by Laravel for rule parameters.
fn parse_csv(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    for c in s.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// Split a Laravel rule string (`a|b:1,2|regex:/x|y/`) into rules, keeping `|` inside regex patterns.
pub fn split_rules(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = s;
    while !rest.is_empty() {
        let lower = rest.trim_start();
        if lower.starts_with("regex:") || lower.starts_with("not_regex:") {
            // A regex runs until the next `|` that follows the closing delimiter.
            let colon = lower.find(':').unwrap();
            let pat = &lower[colon + 1..];
            if let Some(delim) = pat.chars().next() {
                let close = closing_delim(delim);
                if let Some(end) = pat[delim.len_utf8()..]
                    .rfind(close)
                    .map(|i| i + delim.len_utf8())
                {
                    // Find the first `|` after the last closing delimiter that is followed by a known rule.
                    let after = &pat[end + close.len_utf8()..];
                    let flags_end = after.find('|').unwrap_or(after.len());
                    let total = colon + 1 + end + close.len_utf8() + flags_end;
                    out.push(lower[..total].to_string());
                    rest = &lower[total..];
                    rest = rest.strip_prefix('|').unwrap_or(rest);
                    continue;
                }
            }
        }
        match rest.find('|') {
            Some(i) => {
                out.push(rest[..i].to_string());
                rest = &rest[i + 1..];
            }
            None => {
                out.push(rest.to_string());
                break;
            }
        }
    }
    out.into_iter()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect()
}

fn closing_delim(c: char) -> char {
    match c {
        '(' => ')',
        '{' => '}',
        '[' => ']',
        '<' => '>',
        other => other,
    }
}

/// Laravel's `Str::snake`.
pub fn snake(s: &str) -> String {
    if s.chars().all(|c| !c.is_uppercase()) {
        return s.to_string();
    }
    // ucwords then strip whitespace, then insert `_` before uppercase letters.
    let mut words = String::new();
    let mut up = true;
    for c in s.chars() {
        if c.is_whitespace() {
            up = true;
            continue;
        }
        if up {
            words.extend(c.to_uppercase());
        } else {
            words.push(c);
        }
        up = false;
    }
    let mut out = String::new();
    let chars: Vec<char> = words.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if i > 0 && c.is_uppercase() {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

// ---------- PHP-like value checks ----------

pub fn php_is_numeric(v: &Value) -> bool {
    match v {
        Value::Number(_) => true,
        Value::String(s) => numeric_str(s).is_some(),
        _ => false,
    }
}

fn numeric_str(s: &str) -> Option<f64> {
    let t = s
        .trim_start_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c'])
        .trim_end_matches([' ', '\t', '\n', '\r', '\x0b', '\x0c']);
    if t.is_empty() {
        return None;
    }
    let b = t.as_bytes();
    let mut i = 0;
    if b[i] == b'+' || b[i] == b'-' {
        i += 1;
    }
    let start_digits = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - start_digits;
    let mut frac_digits = 0;
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let s2 = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        frac_digits = i - s2;
    }
    if int_digits == 0 && frac_digits == 0 {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let s3 = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j == s3 {
            return None;
        }
        i = j;
    }
    if i != b.len() {
        return None;
    }
    t.parse::<f64>().ok()
}

pub fn php_number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => numeric_str(s),
        _ => None,
    }
}

/// `filter_var($v, FILTER_VALIDATE_INT) !== false`
pub fn php_is_int(v: &Value) -> bool {
    let s = match v {
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                return true;
            }
            let f = n.as_f64().unwrap_or(0.5);
            return f.fract() == 0.0 && f.abs() < 9.2e18;
        }
        Value::Bool(true) => return true,
        Value::String(s) => s.trim(),
        _ => return false,
    };
    let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'))
        && digits.parse::<i64>().is_ok()
}

fn php_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => {
            if let Some(f) = n.as_f64().filter(|_| n.is_f64()) {
                if f.fract() == 0.0 && f.abs() < 1e15 {
                    return format!("{}", f as i64);
                }
            }
            n.to_string()
        }
        Value::Bool(true) => "1".into(),
        Value::Bool(false) | Value::Null => String::new(),
        _ => String::new(),
    }
}

fn is_empty_value(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.trim().is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(o)) => o.is_empty(),
        _ => false,
    }
}

/// Translate a PHP PCRE pattern (`/.../flags`) to a Rust regex. `\w`, `\d`, `\s`
/// are ASCII-only in PCRE without the `u` flag, like in PHP.
pub fn php_regex(pattern: &str) -> Option<regex::Regex> {
    let mut chars = pattern.chars();
    let open = chars.next()?;
    let close = closing_delim(open);
    let body_and_flags: &str = &pattern[open.len_utf8()..];
    let end = body_and_flags.rfind(close)?;
    let body = &body_and_flags[..end];
    let flags = &body_and_flags[end + close.len_utf8()..];
    let unicode = flags.contains('u');
    let mut out = String::new();
    let mut prefix = String::new();
    for f in flags.chars() {
        match f {
            'i' => prefix.push('i'),
            'm' => prefix.push('m'),
            's' => prefix.push('s'),
            'x' => prefix.push('x'),
            _ => {}
        }
    }
    if !prefix.is_empty() {
        out.push_str(&format!("(?{prefix})"));
    }
    let mut in_class = false;
    let mut it = body.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                let Some(n) = it.next() else { break };
                if !unicode {
                    let rep = match (n, in_class) {
                        ('w', false) => Some("[0-9A-Za-z_]"),
                        ('w', true) => Some("0-9A-Za-z_"),
                        ('W', false) => Some("[^0-9A-Za-z_]"),
                        ('d', false) => Some("[0-9]"),
                        ('d', true) => Some("0-9"),
                        ('D', false) => Some("[^0-9]"),
                        ('s', false) => Some("[\\t\\n\\x0B\\x0C\\r ]"),
                        ('s', true) => Some("\\t\\n\\x0B\\x0C\\r "),
                        _ => None,
                    };
                    if let Some(r) = rep {
                        out.push_str(r);
                        continue;
                    }
                }
                match n {
                    'A' => out.push_str("\\A"),
                    'z' | 'Z' => out.push_str("\\z"),
                    '/' => out.push('/'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            }
            '[' if !in_class => {
                in_class = true;
                out.push('[');
                if it.peek() == Some(&'^') {
                    out.push(it.next().unwrap());
                }
                if it.peek() == Some(&']') {
                    it.next();
                    out.push_str("\\]");
                }
            }
            '[' if in_class => out.push_str("\\["),
            ']' if in_class => {
                in_class = false;
                out.push(']');
            }
            '$' if !in_class && !flags.contains('m') && !flags.contains('D') => {
                // PCRE `$` also matches before a final newline.
                out.push_str("(?:\\n?\\z)");
            }
            other => out.push(other),
        }
    }
    regex::Regex::new(&out).ok()
}

fn valid_email(s: &str) -> bool {
    let Some((local, domain)) = s.rsplit_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && s.len() <= 254
        && !s.chars().any(|c| c.is_whitespace() || c.is_control())
        && !local.starts_with('.')
        && !local.ends_with('.')
        && !local.contains("..")
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
        && !domain.contains('@')
        && domain.chars().all(|c| {
            c.is_alphanumeric() || c == '-' || c == '.' || c == '[' || c == ']' || c == ':'
        })
}

fn valid_url(s: &str) -> bool {
    match url::Url::parse(s) {
        Ok(u) => u.has_host() && s.contains("://") && !s.contains(char::is_whitespace),
        Err(_) => false,
    }
}

// ---------- the validator ----------

struct FieldSpec {
    field: String,
    rules: Vec<Rule>,
}

pub struct Validation<'a> {
    data: &'a Value,
    fields: Vec<FieldSpec>,
    attributes: HashMap<String, String>,
    errors: Vec<FieldError>,
}

/// Look up a dotted path (`a.b.0`).
pub fn get<'v>(data: &'v Value, path: &str) -> Option<&'v Value> {
    let mut cur = data;
    for part in path.split('.') {
        cur = match cur {
            Value::Object(o) => o.get(part)?,
            Value::Array(a) => a.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

impl<'a> Validation<'a> {
    pub fn new(data: &'a Value) -> Self {
        Validation {
            data,
            fields: vec![],
            attributes: HashMap::new(),
            errors: vec![],
        }
    }

    /// Add rules from a Laravel rule string.
    pub fn rules(mut self, field: &str, rules: &str) -> Self {
        let list: Vec<Rule> = split_rules(rules).into_iter().map(Rule::Text).collect();
        self.push(field, list);
        self
    }

    /// Add rules as a list (strings and special rules).
    pub fn rule_list(mut self, field: &str, rules: Vec<Rule>) -> Self {
        self.push(field, rules);
        self
    }

    fn push(&mut self, field: &str, rules: Vec<Rule>) {
        if let Some(existing) = self.fields.iter_mut().find(|f| f.field == field) {
            existing.rules.extend(rules);
        } else {
            self.fields.push(FieldSpec {
                field: field.to_string(),
                rules,
            });
        }
    }

    pub fn attribute(mut self, field: &str, name: &str) -> Self {
        self.attributes.insert(field.to_string(), name.to_string());
        self
    }

    /// Expand `a.*.b` style fields against the data.
    fn expand(&self, field: &str) -> Vec<String> {
        let Some(star) = field.find('*') else {
            return vec![field.to_string()];
        };
        let prefix = field[..star].trim_end_matches('.');
        let suffix = &field[star + 1..];
        let base = if prefix.is_empty() {
            Some(self.data)
        } else {
            get(self.data, prefix)
        };
        let keys: Vec<String> = match base {
            Some(Value::Array(a)) => (0..a.len()).map(|i| i.to_string()).collect(),
            Some(Value::Object(o)) => o.keys().cloned().collect(),
            _ => vec![],
        };
        let mut out = vec![];
        for k in keys {
            let f = if prefix.is_empty() {
                format!("{k}{suffix}")
            } else {
                format!("{prefix}.{k}{suffix}")
            };
            out.extend(self.expand(&f));
        }
        out
    }

    fn display(&self, attr: &str, primary: &str) -> String {
        if let Some(n) = self
            .attributes
            .get(attr)
            .or_else(|| self.attributes.get(primary))
        {
            return n.clone();
        }
        if attr != primary {
            // Attributes expanded from a wildcard are shown as they are.
            return attr.to_string();
        }
        snake(attr).replace('_', " ")
    }

    fn has_rule(rules: &[Rule], names: &[&str]) -> bool {
        rules.iter().any(|r| names.contains(&r.name().as_str()))
    }

    /// Run all rules. DB rules run against `db`.
    pub async fn run(mut self, db: &Db) -> ApiResult<()> {
        let fields = std::mem::take(&mut self.fields);
        // Laravel validates explicit fields first, then fields expanded from wildcards.
        for spec in fields.iter().filter(|f| !f.field.contains('*')) {
            self.validate_attribute(db, &spec.field.clone(), &spec.field, &spec.rules)
                .await?;
        }
        for spec in fields.iter().filter(|f| f.field.contains('*')) {
            for attr in self.expand(&spec.field) {
                self.validate_attribute(db, &attr, &spec.field, &spec.rules)
                    .await?;
            }
        }
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(ApiError::Validation(self.errors))
        }
    }

    /// Run only rules that need no database.
    pub fn run_sync(self) -> ApiResult<()> {
        futures::executor::block_on(async move {
            let mut s = self;
            let fields = std::mem::take(&mut s.fields);
            for spec in fields.iter().filter(|f| !f.field.contains('*')) {
                s.validate_attribute_inner(None, &spec.field.clone(), &spec.field, &spec.rules)
                    .await?;
            }
            for spec in fields.iter().filter(|f| f.field.contains('*')) {
                for attr in s.expand(&spec.field) {
                    s.validate_attribute_inner(None, &attr, &spec.field, &spec.rules)
                        .await?;
                }
            }
            if s.errors.is_empty() {
                Ok(())
            } else {
                Err(ApiError::Validation(s.errors))
            }
        })
    }

    async fn validate_attribute(
        &mut self,
        db: &Db,
        attr: &str,
        primary: &str,
        rules: &[Rule],
    ) -> ApiResult<()> {
        self.validate_attribute_inner(Some(db), attr, primary, rules)
            .await
    }

    async fn validate_attribute_inner(
        &mut self,
        db: Option<&Db>,
        attr: &str,
        primary: &str,
        rules: &[Rule],
    ) -> ApiResult<()> {
        let value = get(self.data, attr).cloned();
        let present = value.is_some();
        if Self::has_rule(rules, &["sometimes"]) && !present {
            return Ok(());
        }
        let nullable = Self::has_rule(rules, &["nullable"]);
        let bail = Self::has_rule(rules, &["bail"]);
        let numeric = Self::has_rule(rules, &["numeric", "integer", "decimal"]);
        let array_rule = Self::has_rule(rules, &["array"]);
        let mut failed_any = false;
        for rule in rules {
            let name = rule.name();
            if matches!(name.as_str(), "sometimes" | "nullable" | "bail") {
                continue;
            }
            let implicit =
                IMPLICIT.contains(&name.as_str()) || matches!(rule, Rule::Custom { .. } if false);
            // Laravel's isValidatable.
            let blank_string = matches!(&value, Some(Value::String(s)) if s.trim().is_empty());
            if !implicit {
                if blank_string || !present {
                    continue;
                }
                if nullable && matches!(value, Some(Value::Null)) {
                    continue;
                }
            }
            // Database rules don't run once the field already failed (Laravel's
            // hasNotFailedPreviousRuleIfPresenceRule).
            if matches!(name.as_str(), "unique" | "exists")
                && self.errors.iter().any(|e| e.field == attr)
            {
                continue;
            }
            let v = value.clone().unwrap_or(Value::Null);
            let outcome = self
                .check(db, rule, &name, attr, &v, present, numeric, array_rule)
                .await?;
            if let Some(message) = outcome {
                let detail = self.format_message(&message, attr, primary);
                self.errors.push(FieldError {
                    field: attr.to_string(),
                    rule: name.clone(),
                    detail,
                });
                failed_any = true;
                if bail || implicit {
                    break;
                }
            }
        }
        let _ = failed_any;
        Ok(())
    }

    fn format_message(&self, message: &str, attr: &str, primary: &str) -> String {
        message.replace(":attribute", &self.display(attr, primary))
    }

    fn size_of(&self, v: &Value, numeric: bool) -> f64 {
        if numeric {
            if let Some(n) = php_number(v) {
                return n;
            }
        }
        match v {
            Value::Array(a) => a.len() as f64,
            Value::Object(o) => o.len() as f64,
            other => php_string(other).chars().count() as f64,
        }
    }

    fn size_message(&self, key: &str, numeric: bool, array: bool) -> String {
        let kind = if numeric {
            "numeric"
        } else if array {
            "array"
        } else {
            "string"
        };
        messages()
            .get(key)
            .and_then(|m| m.get(kind))
            .and_then(|m| m.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("validation.{key}.{kind}"))
    }

    fn message(key: &str) -> String {
        messages()
            .get(key)
            .and_then(|m| m.as_str())
            .map(String::from)
            .unwrap_or_else(|| format!("validation.{key}"))
    }

    #[allow(clippy::too_many_arguments)]
    async fn check(
        &self,
        db: Option<&Db>,
        rule: &Rule,
        name: &str,
        attr: &str,
        v: &Value,
        present: bool,
        numeric: bool,
        array: bool,
    ) -> ApiResult<Option<String>> {
        match rule {
            Rule::Username => {
                let ok = Regex::username().is_match(&php_string(v).to_lowercase());
                Ok((!ok).then(|| "The :attribute must start and end with alpha-numeric characters and\n                contain only letters, numbers, dashes, underscores, and periods.".to_string()))
            }
            Rule::Custom { check, message, .. } => Ok((!check(v)).then(|| message.clone())),
            Rule::Unique {
                table,
                column,
                ignore,
                wheres,
            } => {
                let Some(db) = db else { return Ok(None) };
                let mut sql = format!(
                    "SELECT COUNT(*) FROM `{table}` WHERE `{}` = ?",
                    ident(column)
                );
                if let Some((col, _)) = ignore {
                    sql.push_str(&format!(" AND `{}` <> ?", ident(col)));
                }
                for (c, _) in wheres {
                    sql.push_str(&format!(" AND `{}` = ?", ident(c)));
                }
                let mut q = sqlx::query_scalar::<_, i64>(&sql).bind(php_string(v));
                if let Some((_, id)) = ignore {
                    q = q.bind(*id);
                }
                for (_, val) in wheres {
                    q = q.bind(php_string(val));
                }
                let n = q.fetch_one(db).await?;
                Ok((n > 0).then(|| Self::message("unique")))
            }
            Rule::Exists {
                table,
                column,
                extra,
            } => {
                let Some(db) = db else { return Ok(None) };
                let values: Vec<String> = match v {
                    Value::Array(a) => a.iter().map(php_string).collect(),
                    other => vec![php_string(other)],
                };
                let mut sql = format!(
                    "SELECT COUNT(*) FROM `{table}` WHERE `{}` = ?",
                    ident(column)
                );
                if let Some(e) = extra {
                    sql.push_str(" AND ");
                    sql.push_str(e);
                }
                for val in &values {
                    let n = sqlx::query_scalar::<_, i64>(&sql)
                        .bind(val)
                        .fetch_one(db)
                        .await?;
                    if n == 0 {
                        return Ok(Some(Self::message("exists")));
                    }
                }
                Ok(None)
            }
            Rule::Text(text) => {
                let params = rule_params(text);
                let p = |i: usize| params.get(i).cloned().unwrap_or_default();
                let fail = |key: &str| Ok(Some(Self::message(key)));
                let pass = Ok(None);
                match name {
                    "required" => {
                        if is_empty_value(Some(v)) || !present {
                            fail("required")
                        } else {
                            pass
                        }
                    }
                    "present" => {
                        if present {
                            pass
                        } else {
                            fail("present")
                        }
                    }
                    "filled" => {
                        if present && is_empty_value(Some(v)) {
                            fail("filled")
                        } else {
                            pass
                        }
                    }
                    "required_with" | "required_with_all" => {
                        let others: Vec<bool> = params
                            .iter()
                            .map(|o| !is_empty_value(get(self.data, o)))
                            .collect();
                        let trigger = if name == "required_with" {
                            others.iter().any(|b| *b)
                        } else {
                            others.iter().all(|b| *b)
                        };
                        if trigger && (is_empty_value(Some(v)) || !present) {
                            let values = params
                                .iter()
                                .map(|o| self.display(o, o))
                                .collect::<Vec<_>>()
                                .join(" / ");
                            Ok(Some(Self::message(name).replace(":values", &values)))
                        } else {
                            pass
                        }
                    }
                    "required_without" | "required_without_all" => {
                        let missing: Vec<bool> = params
                            .iter()
                            .map(|o| is_empty_value(get(self.data, o)))
                            .collect();
                        let trigger = if name == "required_without" {
                            missing.iter().any(|b| *b)
                        } else {
                            missing.iter().all(|b| *b)
                        };
                        if trigger && (is_empty_value(Some(v)) || !present) {
                            let values = params
                                .iter()
                                .map(|o| self.display(o, o))
                                .collect::<Vec<_>>()
                                .join(" / ");
                            Ok(Some(Self::message(name).replace(":values", &values)))
                        } else {
                            pass
                        }
                    }
                    "required_if" | "required_unless" => {
                        let other = p(0);
                        let other_val = get(self.data, &other).map(|x| match x {
                            Value::Bool(true) => "true".to_string(),
                            Value::Bool(false) => "false".to_string(),
                            o => php_string(o),
                        });
                        let matches = other_val
                            .as_ref()
                            .map(|ov| params[1..].iter().any(|x| x == ov))
                            .unwrap_or(false);
                        let trigger = if name == "required_if" {
                            matches
                        } else {
                            !matches
                        };
                        if trigger && (is_empty_value(Some(v)) || !present) {
                            let msg = Self::message(name)
                                .replace(":other", &self.display(&other, &other))
                                .replace(":values", &params[1..].join(", "))
                                .replace(":value", &params.get(1).cloned().unwrap_or_default());
                            Ok(Some(msg))
                        } else {
                            pass
                        }
                    }
                    "accepted" => {
                        let ok = matches!(v, Value::Bool(true))
                            || matches!(php_string(v).as_str(), "yes" | "on" | "1" | "true");
                        if ok {
                            pass
                        } else {
                            fail("accepted")
                        }
                    }
                    "string" => {
                        if v.is_string() {
                            pass
                        } else {
                            fail("string")
                        }
                    }
                    "integer" => {
                        if php_is_int(v) {
                            pass
                        } else {
                            fail("integer")
                        }
                    }
                    "numeric" => {
                        if php_is_numeric(v) {
                            pass
                        } else {
                            fail("numeric")
                        }
                    }
                    "boolean" => {
                        let ok = match v {
                            Value::Bool(_) => true,
                            Value::Number(n) => {
                                n.as_i64().map(|i| i == 0 || i == 1).unwrap_or(false)
                            }
                            Value::String(s) => s == "0" || s == "1",
                            _ => false,
                        };
                        if ok {
                            pass
                        } else {
                            fail("boolean")
                        }
                    }
                    "array" => {
                        if v.is_array() || v.is_object() {
                            pass
                        } else {
                            fail("array")
                        }
                    }
                    "json" => {
                        let ok = v
                            .as_str()
                            .map(|s| serde_json::from_str::<Value>(s).is_ok())
                            .unwrap_or(false);
                        if ok {
                            pass
                        } else {
                            fail("json")
                        }
                    }
                    "max" | "min" | "size" | "between" => {
                        let size = self.size_of(v, numeric && php_is_numeric(v));
                        let num = |s: String| s.trim().parse::<f64>().unwrap_or(0.0);
                        let (ok, msg) = match name {
                            "max" => (
                                size <= num(p(0)),
                                self.size_message("max", numeric, array)
                                    .replace(":max", &p(0)),
                            ),
                            "min" => (
                                size >= num(p(0)),
                                self.size_message("min", numeric, array)
                                    .replace(":min", &p(0)),
                            ),
                            "size" => (
                                size == num(p(0)),
                                self.size_message("size", numeric, array)
                                    .replace(":size", &p(0)),
                            ),
                            _ => (
                                size >= num(p(0)) && size <= num(p(1)),
                                self.size_message("between", numeric, array)
                                    .replace(":min", &p(0))
                                    .replace(":max", &p(1)),
                            ),
                        };
                        // A non-numeric value for a numeric field can't be sized; Laravel compares its length.
                        Ok((!ok).then_some(msg))
                    }
                    "gt" | "gte" | "lt" | "lte" => {
                        let other = get(self.data, &p(0));
                        let me = self.size_of(v, numeric);
                        let them = match other {
                            Some(o) => self.size_of(o, numeric),
                            None => match p(0).trim().parse::<f64>() {
                                Ok(n) => n,
                                Err(_) => return Ok(None),
                            },
                        };
                        let ok = match name {
                            "gt" => me > them,
                            "gte" => me >= them,
                            "lt" => me < them,
                            _ => me <= them,
                        };
                        let shown = other.map(php_string).unwrap_or_else(|| p(0));
                        Ok((!ok).then(|| {
                            self.size_message(name, numeric, array)
                                .replace(":value", &shown)
                        }))
                    }
                    "digits" | "digits_between" => {
                        let s = php_string(v);
                        let all = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                        let len = s.len() as f64;
                        let num = |s: String| s.trim().parse::<f64>().unwrap_or(0.0);
                        let ok = all
                            && if name == "digits" {
                                len == num(p(0))
                            } else {
                                len >= num(p(0)) && len <= num(p(1))
                            };
                        Ok((!ok).then(|| {
                            Self::message(name)
                                .replace(":digits", &p(0))
                                .replace(":min", &p(0))
                                .replace(":max", &p(1))
                        }))
                    }
                    "in" | "not_in" => {
                        let ok = match v {
                            Value::Array(_) | Value::Object(_) => false,
                            other => {
                                let s = php_string(other);
                                params.contains(&s)
                            }
                        };
                        let pass_ok = if name == "in" {
                            ok
                        } else {
                            !ok && !v.is_array()
                        };
                        if pass_ok {
                            pass
                        } else {
                            fail(name)
                        }
                    }
                    "regex" | "not_regex" => {
                        if !v.is_string() && !php_is_numeric(v) {
                            return fail(name);
                        }
                        match php_regex(&p(0)) {
                            Some(re) => {
                                let m = re.is_match(&php_string(v));
                                if m == (name == "regex") {
                                    pass
                                } else {
                                    fail(name)
                                }
                            }
                            None => {
                                tracing::warn!(pattern = %p(0), "unsupported validation regex; skipping");
                                pass
                            }
                        }
                    }
                    "alpha" | "alpha_num" | "alpha_dash" => {
                        if !v.is_string() && !php_is_numeric(v) {
                            return fail(name);
                        }
                        let s = php_string(v);
                        let ok = !s.is_empty()
                            && s.chars().all(|c| match name {
                                "alpha" => c.is_alphabetic(),
                                "alpha_num" => c.is_alphanumeric(),
                                _ => c.is_alphanumeric() || c == '_' || c == '-',
                            });
                        if ok {
                            pass
                        } else {
                            fail(name)
                        }
                    }
                    "email" => {
                        if v.as_str().map(valid_email).unwrap_or(false) {
                            pass
                        } else {
                            fail("email")
                        }
                    }
                    "url" | "active_url" => {
                        if v.as_str().map(valid_url).unwrap_or(false) {
                            pass
                        } else {
                            fail(name)
                        }
                    }
                    "ip" | "ipv4" | "ipv6" => {
                        let parsed = v.as_str().and_then(|s| s.parse::<std::net::IpAddr>().ok());
                        let ok = match (name, parsed) {
                            (_, None) => false,
                            ("ipv4", Some(ip)) => ip.is_ipv4(),
                            ("ipv6", Some(ip)) => ip.is_ipv6(),
                            _ => true,
                        };
                        if ok {
                            pass
                        } else {
                            fail(name)
                        }
                    }
                    "uuid" => {
                        if v.as_str()
                            .map(|s| uuid::Uuid::parse_str(s).is_ok() && s.len() == 36)
                            .unwrap_or(false)
                        {
                            pass
                        } else {
                            fail("uuid")
                        }
                    }
                    "starts_with" | "ends_with" | "doesnt_start_with" | "doesnt_end_with" => {
                        let s = php_string(v);
                        let hit = params.iter().any(|x| {
                            if name.contains("start") {
                                s.starts_with(x.as_str())
                            } else {
                                s.ends_with(x.as_str())
                            }
                        });
                        let ok = if name.starts_with("doesnt") {
                            !hit
                        } else {
                            hit
                        };
                        Ok((!ok)
                            .then(|| Self::message(name).replace(":values", &params.join(", "))))
                    }
                    "lowercase" | "uppercase" => {
                        let s = php_string(v);
                        let ok = if name == "lowercase" {
                            s == s.to_lowercase()
                        } else {
                            s == s.to_uppercase()
                        };
                        if ok {
                            pass
                        } else {
                            fail(name)
                        }
                    }
                    "same" | "different" | "confirmed" => {
                        let other_name = if name == "confirmed" {
                            format!("{attr}_confirmation")
                        } else {
                            p(0)
                        };
                        let other = get(self.data, &other_name);
                        let equal = other == Some(v);
                        let ok = if name == "different" { !equal } else { equal };
                        Ok((!ok).then(|| {
                            Self::message(name)
                                .replace(":other", &self.display(&other_name, &other_name))
                        }))
                    }
                    "exists" | "unique" => {
                        // Rule strings from egg variables: `exists:table,column`.
                        let Some(db) = db else { return Ok(None) };
                        let table = p(0);
                        if table.is_empty()
                            || !table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        {
                            return Ok(None);
                        }
                        let column = params
                            .get(1)
                            .cloned()
                            .filter(|c| c != "NULL")
                            .unwrap_or_else(|| attr.rsplit('.').next().unwrap_or(attr).to_string());
                        let sql = format!(
                            "SELECT COUNT(*) FROM `{}` WHERE `{}` = ?",
                            ident(&table),
                            ident(&column)
                        );
                        let n = sqlx::query_scalar::<_, i64>(&sql)
                            .bind(php_string(v))
                            .fetch_one(db)
                            .await
                            .unwrap_or(0);
                        let ok = if name == "exists" { n > 0 } else { n == 0 };
                        if ok {
                            pass
                        } else {
                            fail(name)
                        }
                    }
                    // Rules that need files, dates or other input are accepted as-is.
                    _ => pass,
                }
            }
        }
    }
}

fn ident(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect()
}

struct Regex;
impl Regex {
    fn username() -> &'static regex::Regex {
        static R: OnceLock<regex::Regex> = OnceLock::new();
        R.get_or_init(|| regex::Regex::new(r"^[a-z0-9][0-9A-Za-z_.\-]+[a-z0-9]$").unwrap())
    }
}

/// Check that every rule in a rule string is one Laravel knows (Pterodactyl's
/// `ValidatesValidationRules`). Returns the first unknown rule.
pub fn unknown_rule(rules: &str) -> Option<String> {
    for r in split_rules(rules) {
        let name = rule_name(&r);
        if !KNOWN_RULES.contains(&name.as_str())
            && !KNOWN_RULES.contains(&r.split(':').next().unwrap_or(""))
        {
            return Some(r.split(':').next().unwrap_or(&r).to_string());
        }
    }
    None
}

/// Apply Laravel's TrimStrings and ConvertEmptyStringsToNull middleware to request input.
pub fn normalize_input(v: &mut Value) {
    fn walk(v: &mut Value, key: Option<&str>) {
        match v {
            Value::String(s) => {
                if !matches!(key, Some("password") | Some("password_confirmation")) {
                    let t = s.trim_matches(|c: char| {
                        c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\0' || c == '\x0b'
                    });
                    if t.len() != s.len() {
                        *s = t.to_string();
                    }
                }
                if s.is_empty() {
                    *v = Value::Null;
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| walk(x, None)),
            Value::Object(o) => {
                for (k, x) in o.iter_mut() {
                    walk(x, Some(k.as_str()));
                }
            }
            _ => {}
        }
    }
    walk(v, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn errs(data: Value, field: &str, rules: &str) -> Vec<(String, String)> {
        match Validation::new(&data).rules(field, rules).run_sync() {
            Ok(()) => vec![],
            Err(ApiError::Validation(e)) => e.into_iter().map(|e| (e.rule, e.detail)).collect(),
            Err(_) => panic!(),
        }
    }

    #[test]
    fn required_and_strings() {
        assert_eq!(
            errs(json!({}), "name", "required|string"),
            vec![("required".into(), "The name field is required.".into())]
        );
        assert_eq!(
            errs(json!({"name": 5}), "name", "required|string"),
            vec![("string".into(), "The name must be a string.".into())]
        );
        assert!(errs(json!({"name": "ok"}), "name", "required|string|max:5").is_empty());
        assert_eq!(
            errs(json!({"name": "toolong"}), "name", "string|max:5")[0].1,
            "The name may not be greater than 5 characters."
        );
        assert_eq!(
            errs(json!({"first_name": null}), "first_name", "required")[0].1,
            "The first name field is required."
        );
    }

    #[test]
    fn numeric_sizes() {
        assert_eq!(
            errs(json!({"memory": 0}), "memory", "required|numeric|min:1")[0].1,
            "The memory must be at least 1."
        );
        assert_eq!(
            errs(json!({"io": 5}), "io", "required|numeric|between:10,1000")[0].1,
            "The io must be between 10 and 1000."
        );
        assert_eq!(
            errs(json!({"port": "abc"}), "port", "integer|between:1,65535")[0].0,
            "integer"
        );
        assert!(errs(json!({"port": "25565"}), "port", "integer|between:1,65535").is_empty());
        // Without a numeric rule the size is the string length.
        assert!(errs(json!({"v": 123456}), "v", "max:6").is_empty());
        assert_eq!(errs(json!({"v": 1234567}), "v", "max:6")[0].0, "max");
    }

    #[test]
    fn nullable_sometimes_bail() {
        assert!(errs(json!({"d": null}), "d", "nullable|string").is_empty());
        assert_eq!(errs(json!({"d": null}), "d", "string")[0].0, "string");
        assert!(errs(json!({}), "d", "sometimes|required|string").is_empty());
        assert_eq!(errs(json!({"d": 5}), "d", "string|max:0").len(), 2);
        assert_eq!(errs(json!({"d": 5}), "d", "bail|string|max:0").len(), 1);
    }

    #[test]
    fn booleans_in_regex() {
        assert!(errs(json!({"b": true}), "b", "boolean").is_empty());
        assert!(errs(json!({"b": "1"}), "b", "boolean").is_empty());
        assert_eq!(
            errs(json!({"b": "true"}), "b", "boolean")[0].1,
            "The b field must be true or false."
        );
        assert_eq!(
            errs(json!({"v": "c"}), "v", "in:a,b")[0].1,
            "The selected v is invalid."
        );
        assert!(errs(json!({"v": "1.20.4"}), "v", r"regex:/^([0-9_\.-]{1,20})$/").is_empty());
        assert_eq!(
            errs(json!({"v": "x y"}), "v", r"regex:/^([\w\d._-]+)(\.jar)$/")[0].1,
            "The v format is invalid."
        );
        assert!(errs(
            json!({"v": "server.jar"}),
            "v",
            r"required|regex:/^([\w\d._-]+)(\.jar)$/"
        )
        .is_empty());
        // `\w` is ASCII-only without /u.
        assert!(!errs(json!({"v": "é"}), "v", r"regex:/^\w+$/").is_empty());
        assert!(errs(json!({"v": "Abc"}), "v", r"regex:/^abc$/i").is_empty());
    }

    #[test]
    fn alpha_dash_and_url() {
        assert!(errs(json!({"v": "my-db_1"}), "v", "alpha_dash").is_empty());
        assert_eq!(
            errs(json!({"v": "my db"}), "v", "alpha_dash")[0].0,
            "alpha_dash"
        );
        assert!(errs(json!({"v": "https://example.com/x"}), "v", "url").is_empty());
        assert_eq!(errs(json!({"v": "nope"}), "v", "url")[0].0, "url");
    }

    #[test]
    fn wildcards_and_attributes() {
        let data = json!({"ports": ["25565", 5, null]});
        let e = Validation::new(&data)
            .rules("ports.*", "string")
            .run_sync()
            .unwrap_err();
        let ApiError::Validation(e) = e else { panic!() };
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].field, "ports.1");
        assert_eq!(e[0].detail, "The ports.1 must be a string.");
        let data = json!({"environment": {"X": null}});
        let e = Validation::new(&data)
            .rules("environment.X", "required")
            .attribute("environment.X", "Jar File variable")
            .run_sync()
            .unwrap_err();
        let ApiError::Validation(e) = e else { panic!() };
        assert_eq!(e[0].detail, "The Jar File variable field is required.");
    }

    #[test]
    fn split_keeps_regex_pipes() {
        assert_eq!(
            split_rules("required|regex:/^(a|b)$/|max:5"),
            vec!["required", "regex:/^(a|b)$/", "max:5"]
        );
        assert_eq!(split_rules("nullable|string"), vec!["nullable", "string"]);
        assert_eq!(unknown_rule("required|string|max:20"), None);
        assert_eq!(unknown_rule("required|bogus"), Some("bogus".into()));
    }

    #[test]
    fn snake_case() {
        assert_eq!(snake("daemonListen"), "daemon_listen");
        assert_eq!(snake("first_name"), "first_name");
        assert_eq!(rule_name("required_with:limits"), "required_with");
        assert_eq!(rule_name("notIn:A,B"), "not_in");
    }

    #[test]
    fn php_ints() {
        assert!(php_is_int(&json!("10")));
        assert!(!php_is_int(&json!("010")));
        assert!(!php_is_int(&json!("1.5")));
        assert!(php_is_int(&json!(3)));
        assert!(php_is_numeric(&json!("1e3")));
        assert!(!php_is_numeric(&json!("abc")));
    }

    #[test]
    fn normalizes_input() {
        let mut v = json!({"a": "  x ", "b": "", "password": " p ", "c": [" y "]});
        normalize_input(&mut v);
        assert_eq!(
            v,
            json!({"a": "x", "b": null, "password": " p ", "c": ["y"]})
        );
    }
}
