//! The `if` conditions of a flow, and `{{path}}` templates.
//!
//! ```text
//! triage.json.kind == "code" and not (review.runs >= 3)
//! ```

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Literal(Value),
    Path(Vec<String>),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Compare(Op, Box<Expr>, Box<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Value(Value),
    Path(Vec<String>),
    Op(Op),
    And,
    Or,
    Not,
    Open,
    Close,
}

pub fn parse(source: &str) -> Result<Expr, String> {
    let mut parser = Parser {
        tokens: tokenize(source)?,
        at: 0,
        depth: 0,
    };
    let expr = parser.or()?;
    match parser.tokens.get(parser.at) {
        None => Ok(expr),
        Some(token) => Err(format!("unexpected {token:?} in `{source}`")),
    }
}

/// `a.b-c.d` as segments, or `None` if it is not a path.
pub fn parse_path(source: &str) -> Option<Vec<String>> {
    let segments: Vec<String> = source.trim().split('.').map(str::to_owned).collect();
    segments.iter().all(|s| is_ident(s)).then_some(segments)
}

pub fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
        && !s.starts_with('-')
}

fn tokenize(source: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let (token, len) = match (c, next) {
            (c, _) if c.is_whitespace() => {
                i += 1;
                continue;
            }
            ('(', _) => (Token::Open, 1),
            (')', _) => (Token::Close, 1),
            ('=', Some('=')) => (Token::Op(Op::Eq), 2),
            ('!', Some('=')) => (Token::Op(Op::Ne), 2),
            ('<', Some('=')) => (Token::Op(Op::Le), 2),
            ('>', Some('=')) => (Token::Op(Op::Ge), 2),
            ('<', _) => (Token::Op(Op::Lt), 1),
            ('>', _) => (Token::Op(Op::Gt), 1),
            ('&', Some('&')) => (Token::And, 2),
            ('|', Some('|')) => (Token::Or, 2),
            ('!', _) => (Token::Not, 1),
            ('=', _) => return Err("use `==` to compare".into()),
            ('"' | '\'', _) => {
                let mut text = String::new();
                let mut j = i + 1;
                loop {
                    match chars.get(j) {
                        None => return Err(format!("unclosed string in `{source}`")),
                        Some(&q) if q == c => break,
                        Some('\\') if j + 1 < chars.len() => {
                            text.push(chars[j + 1]);
                            j += 2;
                        }
                        Some(&ch) => {
                            text.push(ch);
                            j += 1;
                        }
                    }
                }
                (Token::Value(Value::String(text)), j + 1 - i)
            }
            (c, n) if c.is_ascii_digit() || (c == '-' && n.is_some_and(|n| n.is_ascii_digit())) => {
                let end = (i + 1..chars.len())
                    .find(|&j| !chars[j].is_ascii_digit() && chars[j] != '.')
                    .unwrap_or(chars.len());
                let text: String = chars[i..end].iter().collect();
                let number: f64 = text.parse().map_err(|_| format!("bad number `{text}`"))?;
                (Token::Value(number.into()), end - i)
            }
            (c, _) if c.is_alphabetic() || c == '_' => {
                let end = (i..chars.len())
                    .find(|&j| !(chars[j].is_alphanumeric() || "_-.".contains(chars[j])))
                    .unwrap_or(chars.len());
                let word: String = chars[i..end].iter().collect();
                let token = match word.as_str() {
                    "and" => Token::And,
                    "or" => Token::Or,
                    "not" => Token::Not,
                    "contains" => Token::Op(Op::Contains),
                    "true" => Token::Value(true.into()),
                    "false" => Token::Value(false.into()),
                    "null" => Token::Value(Value::Null),
                    _ => Token::Path(parse_path(&word).ok_or(format!("bad name `{word}`"))?),
                };
                (token, end - i)
            }
            _ => return Err(format!("unexpected `{c}` in `{source}`")),
        };
        tokens.push(token);
        i += len;
    }
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn eat(&mut self, token: &Token) -> bool {
        let hit = self.tokens.get(self.at) == Some(token);
        self.at += hit as usize;
        hit
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut left = self.and()?;
        while self.eat(&Token::Or) {
            left = Expr::Or(Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut left = self.not()?;
        while self.eat(&Token::And) {
            left = Expr::And(Box::new(left), Box::new(self.not()?));
        }
        Ok(left)
    }

    fn not(&mut self) -> Result<Expr, String> {
        self.depth += 1;
        if self.depth > 64 {
            return Err("condition is nested too deeply".into());
        }
        let expr = if self.eat(&Token::Not) {
            Expr::Not(Box::new(self.not()?))
        } else {
            self.compare()?
        };
        self.depth -= 1;
        Ok(expr)
    }

    fn compare(&mut self) -> Result<Expr, String> {
        let left = self.primary()?;
        if let Some(Token::Op(op)) = self.tokens.get(self.at) {
            let op = *op;
            self.at += 1;
            return Ok(Expr::Compare(op, Box::new(left), Box::new(self.primary()?)));
        }
        Ok(left)
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let token = self.tokens.get(self.at).cloned();
        self.at += 1;
        match token {
            Some(Token::Value(value)) => Ok(Expr::Literal(value)),
            Some(Token::Path(path)) => Ok(Expr::Path(path)),
            Some(Token::Open) => {
                let inner = self.or()?;
                if self.eat(&Token::Close) {
                    Ok(inner)
                } else {
                    Err("missing `)`".into())
                }
            }
            Some(token) => Err(format!("unexpected {token:?}")),
            None => Err("condition ends too early".into()),
        }
    }
}

impl Expr {
    pub fn is_true(&self, scope: &Value) -> bool {
        truthy(&self.eval(scope))
    }

    fn eval(&self, scope: &Value) -> Value {
        match self {
            Expr::Literal(value) => value.clone(),
            Expr::Path(path) => lookup(scope, path).clone(),
            Expr::Not(inner) => (!inner.is_true(scope)).into(),
            Expr::And(a, b) => (a.is_true(scope) && b.is_true(scope)).into(),
            Expr::Or(a, b) => (a.is_true(scope) || b.is_true(scope)).into(),
            Expr::Compare(op, a, b) => compare(*op, &a.eval(scope), &b.eval(scope)).into(),
        }
    }

    pub fn paths(&self) -> Vec<&[String]> {
        match self {
            Expr::Literal(_) => vec![],
            Expr::Path(path) => vec![path],
            Expr::Not(inner) => inner.paths(),
            Expr::And(a, b) | Expr::Or(a, b) | Expr::Compare(_, a, b) => {
                [a.paths(), b.paths()].concat()
            }
        }
    }

    /// The values a condition looked at, so a run can say why it branched.
    pub fn explain(&self, scope: &Value) -> String {
        let mut seen: Vec<String> = Vec::new();
        for path in self.paths() {
            let mut value = lookup(scope, path).to_string();
            if value.chars().count() > 60 {
                value = value.chars().take(60).chain(['…']).collect();
            }
            let line = format!("{} = {value}", path.join("."));
            if !seen.contains(&line) {
                seen.push(line);
            }
        }
        seen.join(", ")
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(_) => true,
    }
}

fn compare(op: Op, a: &Value, b: &Value) -> bool {
    // Models often return numbers as strings, so "0.8" compares as 0.8.
    let number = |v: &Value| match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    };
    let equal = || match (number(a), number(b)) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    };
    let ordered = |test: fn(f64, f64) -> bool| match (number(a), number(b)) {
        (Some(x), Some(y)) => test(x, y),
        _ => false,
    };
    match op {
        Op::Eq => equal(),
        Op::Ne => !equal(),
        Op::Lt => ordered(|x, y| x < y),
        Op::Le => ordered(|x, y| x <= y),
        Op::Gt => ordered(|x, y| x > y),
        Op::Ge => ordered(|x, y| x >= y),
        Op::Contains => match a {
            Value::Array(items) => items.iter().any(|item| compare(Op::Eq, item, b)),
            _ => text(a).to_lowercase().contains(&text(b).to_lowercase()),
        },
    }
}

fn lookup<'a>(scope: &'a Value, path: &[String]) -> &'a Value {
    path.iter().fold(scope, |value, key| match value {
        Value::Array(items) => key
            .parse::<usize>()
            .ok()
            .and_then(|i| items.get(i))
            .unwrap_or(&Value::Null),
        _ => value.get(key).unwrap_or(&Value::Null),
    })
}

fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(text).collect::<Vec<_>>().join("\n"),
        other => other.to_string(),
    }
}

/// The paths inside `{{ }}`, each checked for syntax.
pub fn template_paths(template: &str) -> Result<Vec<Vec<String>>, String> {
    let mut paths = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let end = after.find("}}").ok_or("`{{` without a closing `}}`")?;
        let source = &after[..end];
        paths.push(parse_path(source).ok_or(format!("bad reference `{{{{{source}}}}}`"))?);
        rest = &after[end + 2..];
    }
    Ok(paths)
}

/// Fills `{{path}}`. Values are inserted once and never re-expanded.
pub fn render(template: &str, scope: &Value) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest[start..].find("}}") else {
            break;
        };
        out.push_str(&rest[..start]);
        if let Some(path) = parse_path(&rest[start + 2..start + end]) {
            out.push_str(&text(lookup(scope, &path)));
        }
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check(source: &str) -> bool {
        let scope = json!({
            "input": "Fix the login bug",
            "triage": {"ok": true, "runs": 2, "output": "It is CODE", "json": {"kind": "code", "score": "0.8", "tags": ["a", "b"]}},
        });
        parse(source).unwrap().is_true(&scope)
    }

    #[test]
    fn conditions() {
        for yes in [
            r#"triage.json.kind == "code""#,
            "triage.ok",
            "triage.runs < 3 and triage.json.score >= 0.8",
            r#"triage.output contains "code""#,
            r#"triage.json.tags contains 'b'"#,
            "missing.json.x == null",
            "not missing.ok",
            "false and false or true",
            "!(triage.runs > 5) && triage.runs != 1",
            "triage.json.tags.0 == 'a'",
        ] {
            assert!(check(yes), "{yes}");
        }
        for no in [
            "missing.runs < 3",
            r#"triage.json.kind == "image""#,
            "not triage.ok or false",
        ] {
            assert!(!check(no), "{no}");
        }
    }

    #[test]
    fn syntax_errors() {
        for bad in ["", "a =", "a = 1", "(a", "a b", "\"open", "== 1", "a..b"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert!(parse(&"(".repeat(100_000)).is_err());
    }

    #[test]
    fn templates_do_not_reexpand() {
        let scope = json!({"input": "{{secret.output}}", "secret": {"output": "x"}});
        assert_eq!(render("a {{ input }} b", &scope), "a {{secret.output}} b");
        assert!(template_paths("{{input").is_err());
        assert!(template_paths("{{a b}}").is_err());
    }
}
