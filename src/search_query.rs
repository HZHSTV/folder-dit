//! Text adaptation for the native search field. Matching remains in the model.
pub(crate) mod suggestions;

use crate::model::FilterCriteria;
use serde_json::{Value, json};

#[derive(Debug, PartialEq)]
enum Token {
    Text(String),
    Filter(String, String),
    And,
    Or,
    Not,
    Open,
    Close,
}

pub(crate) fn parse(input: &str) -> Result<Value, String> {
    if input.len() > 8192 || input.chars().any(char::is_control) {
        return Err("搜索语法过长或包含控制字符".into());
    }
    let tokens = tokenize(input)?;
    let mut result = empty();
    if tokens.is_empty() {
        return Ok(result);
    }
    // The web field joins plain text across unique qualifiers into one phrase.
    // Explicit boolean syntax or repeated qualifiers opts into the AST grammar.
    let mut keys = std::collections::HashSet::new();
    let boolean = tokens.iter().any(|token| match token {
        Token::Filter(key, _) => !keys.insert(key),
        Token::Text(_) => false,
        _ => true,
    });
    if !boolean {
        let defaults = empty();
        let mut text = Vec::new();
        for token in tokens {
            match token {
                Token::Text(value) => text.push(value),
                Token::Filter(key, value) => {
                    let values = leaf(&key, &value)?;
                    for (field, value) in values.as_object().unwrap() {
                        if field == "advanced" {
                            for (field, value) in value.as_object().unwrap() {
                                if value != &defaults["advanced"][field] {
                                    result["advanced"][field] = value.clone();
                                }
                            }
                        } else if value != &defaults[field] {
                            result[field] = value.clone();
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
        result["query"] = json!(text.join(" "));
        let checked: FilterCriteria =
            serde_json::from_value(result.clone()).map_err(|e| e.to_string())?;
        checked.validate()?;
        return Ok(result);
    }
    let mut parser = Parser {
        tokens,
        at: 0,
        nodes: 0,
    };
    let expression = parser.or(0)?;
    if parser.at != parser.tokens.len() {
        return Err("搜索表达式无效".into());
    }
    // Use the same bounded AST validator as the command adapter.
    let checked: crate::model::FilterExpression =
        serde_json::from_value(expression.clone()).map_err(|e| e.to_string())?;
    checked.validate()?;
    if expression["op"] == "filter" {
        result = expression["filters"].clone();
    } else {
        result["expression"] = expression;
    }
    Ok(result)
}

fn empty() -> Value {
    serde_json::to_value(FilterCriteria::default()).unwrap()
}

pub(crate) fn format(filters: &Value) -> String {
    if filters.get("expression").is_some_and(Value::is_object) {
        return format_expression(&filters["expression"]);
    }
    format_leaf(filters)
}
fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}
fn format_expression(expression: &Value) -> String {
    match expression["op"].as_str().unwrap_or("") {
        "filter" => {
            let leaf = format_leaf(&expression["filters"]);
            if leaf.is_empty() {
                "type:all".into()
            } else {
                leaf
            }
        }
        "not" => format!("NOT ({})", format_expression(&expression["expr"])),
        "and" | "or" => expression["children"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|child| format!("({})", format_expression(child)))
            .collect::<Vec<_>>()
            .join(if expression["op"] == "or" {
                " OR "
            } else {
                " AND "
            }),
        _ => String::new(),
    }
}
fn format_leaf(filters: &Value) -> String {
    let mut parts = Vec::new();
    for (field, prefix) in [("query", ""), ("tagQuery", "tag:")] {
        if let Some(text) = filters[field].as_str().filter(|text| !text.is_empty()) {
            parts.push(format!("{prefix}{}", quote(text)));
        }
    }
    let advanced = &filters["advanced"];
    for (field, key) in [
        ("mediaType", "type"),
        ("audio", "audio"),
        ("videoCodec", "codec"),
    ] {
        if let Some(text) = advanced[field]
            .as_str()
            .filter(|text| !text.is_empty() && *text != "all")
        {
            let text = if key == "audio" {
                match text {
                    "with" => "yes",
                    "without" => "no",
                    other => other,
                }
            } else {
                text
            };
            parts.push(format!("{key}:{}", quote(text)));
        }
    }
    if let Some(value) = match advanced["resolution"].as_str() {
        Some("sd") => Some("sd"),
        Some("hd") => Some("720p"),
        Some("full_hd") => Some("1080p"),
        Some("uhd") => Some("4k"),
        _ => None,
    } {
        parts.push(format!("resolution:{value}"));
    }
    if let Some(value) = match advanced["classification"].as_str() {
        Some("marked") => Some("yes"),
        Some("unmarked") => Some("no"),
        _ => None,
    } {
        parts.push(format!("classified:{value}"));
    }
    for (prefix, key) in [("duration", "duration"), ("frameRate", "fps")] {
        let bound = |suffix: &str| {
            let number = advanced[format!("{prefix}{suffix}")].as_f64();
            let strict = advanced[format!("{prefix}{suffix}Exclusive")] == true;
            (number, strict)
        };
        let (low, ls) = bound("Min");
        let (high, hs) = bound("Max");
        if low.is_some() || high.is_some() {
            let l = low
                .map(|v| format!("{}{v}", if ls { ">" } else { "" }))
                .unwrap_or("*".into());
            let h = high
                .map(|v| format!("{}{v}", if hs { "<" } else { "" }))
                .unwrap_or("*".into());
            parts.push(format!("{key}:{l}..{h}"));
        }
    }
    let from = filters["dateFrom"].as_str().filter(|s| !s.is_empty());
    let to = filters["dateTo"].as_str().filter(|s| !s.is_empty());
    if from.is_some() || to.is_some() {
        parts.push(format!(
            "date:{}..{}",
            from.unwrap_or("*"),
            to.unwrap_or("*")
        ));
    }
    parts.join(" ")
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let chars = input.chars().collect::<Vec<_>>();
    let mut at = 0;
    let mut tokens = Vec::new();
    while at < chars.len() {
        if chars[at].is_whitespace() {
            at += 1;
            continue;
        }
        if chars[at] == '(' || chars[at] == ')' {
            tokens.push(if chars[at] == '(' {
                Token::Open
            } else {
                Token::Close
            });
            at += 1;
            continue;
        }
        let mut word = String::new();
        let mut key = None;
        let mut quoted = false;
        while at < chars.len() && !chars[at].is_whitespace() && chars[at] != '(' && chars[at] != ')'
        {
            if chars[at] == '"' {
                if !word.is_empty() {
                    return Err("引号位置无效".into());
                }
                quoted = true;
                at += 1;
                let mut closed = false;
                while at < chars.len() {
                    if chars[at] == '"' {
                        at += 1;
                        closed = true;
                        break;
                    }
                    if chars[at] == '\\'
                        && at + 1 < chars.len()
                        && matches!(chars[at + 1], '"' | '\\')
                    {
                        at += 1;
                    }
                    word.push(chars[at]);
                    at += 1;
                }
                if !closed {
                    return Err("搜索中的引号未闭合".into());
                }
                if at < chars.len()
                    && !chars[at].is_whitespace()
                    && chars[at] != ')'
                    && chars[at] != '('
                {
                    return Err("引号后需要空格或结束".into());
                }
                break;
            } else if chars[at] == ':' && key.is_none() {
                key = Some(std::mem::take(&mut word).to_ascii_lowercase());
                at += 1;
            } else {
                word.push(chars[at]);
                at += 1;
            }
        }
        let token = if let Some(key) = key {
            Token::Filter(key, word)
        } else if !quoted {
            match word.as_str() {
                "AND" => Token::And,
                "OR" => Token::Or,
                "NOT" => Token::Not,
                _ => Token::Text(word),
            }
        } else {
            Token::Text(word)
        };
        if let Token::Text(text) = &token
            && let Some(Token::Text(previous)) = tokens.last_mut()
        {
            previous.push(' ');
            previous.push_str(text);
        } else {
            tokens.push(token);
        }
    }
    Ok(tokens)
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    nodes: usize,
}
impl Parser {
    fn node(&mut self, value: Value) -> Result<Value, String> {
        self.nodes += 1;
        if self.nodes > 64 {
            Err("搜索表达式最多包含 64 个节点".into())
        } else {
            Ok(value)
        }
    }
    fn or(&mut self, depth: usize) -> Result<Value, String> {
        let mut children = vec![self.and(depth)?];
        while self.tokens.get(self.at) == Some(&Token::Or) {
            self.at += 1;
            children.push(self.and(depth)?);
        }
        if children.len() == 1 {
            Ok(children.remove(0))
        } else {
            self.node(json!({"op":"or","children":children}))
        }
    }
    fn and(&mut self, depth: usize) -> Result<Value, String> {
        let mut children = vec![self.term(depth)?];
        while !matches!(
            self.tokens.get(self.at),
            None | Some(Token::Or | Token::Close)
        ) {
            if self.tokens.get(self.at) == Some(&Token::And) {
                self.at += 1;
            }
            children.push(self.term(depth)?);
        }
        if children.len() == 1 {
            Ok(children.remove(0))
        } else {
            self.node(json!({"op":"and","children":children}))
        }
    }
    fn term(&mut self, depth: usize) -> Result<Value, String> {
        // Parentheses add syntax depth without necessarily adding an AST node.
        // Keep the browser's syntax limit; the shared validator enforces the
        // separate eight-level expression limit after parsing.
        if depth >= 64 {
            return Err("搜索表达式过于复杂".into());
        }
        match self.tokens.get(self.at) {
            Some(Token::Not) => {
                self.at += 1;
                let expr = self.term(depth + 1)?;
                self.node(json!({"op":"not","expr":expr}))
            }
            Some(Token::Open) => {
                self.at += 1;
                let expr = self.or(depth + 1)?;
                if self.tokens.get(self.at) != Some(&Token::Close) {
                    return Err("搜索括号未闭合".into());
                }
                self.at += 1;
                Ok(expr)
            }
            Some(Token::Text(text)) => {
                let mut filters = empty();
                filters["query"] = json!(text);
                self.at += 1;
                self.node(json!({"op":"filter","filters":filters}))
            }
            Some(Token::Filter(key, value)) => {
                let filters = leaf(key, value)?;
                self.at += 1;
                self.node(json!({"op":"filter","filters":filters}))
            }
            _ => Err("搜索表达式缺少条件".into()),
        }
    }
}

fn leaf(key: &str, value: &str) -> Result<Value, String> {
    if value.is_empty() {
        return Err(format!("搜索条件 {key} 缺少值"));
    }
    let mut filters = empty();
    let normalized = value.to_ascii_lowercase();
    let invalid = || format!("搜索条件 {key} 的值无效：{value}");
    match key {
        "tag" => filters["tagQuery"] = json!(value),
        "codec" => filters["advanced"]["videoCodec"] = json!(value),
        "type" if ["all", "video", "image"].contains(&normalized.as_str()) => {
            filters["advanced"]["mediaType"] = json!(normalized)
        }
        "audio" if ["yes", "no"].contains(&normalized.as_str()) => {
            filters["advanced"]["audio"] = json!(match normalized.as_str() {
                "yes" => "with",
                _ => "without",
            })
        }
        "classified" if ["yes", "no"].contains(&normalized.as_str()) => {
            filters["advanced"]["classification"] = json!(match normalized.as_str() {
                "yes" => "marked",
                _ => "unmarked",
            })
        }
        "resolution" => {
            filters["advanced"]["resolution"] = json!(match normalized.as_str() {
                "sd" => "sd",
                "720p" => "hd",
                "1080p" => "full_hd",
                "4k" => "uhd",
                _ => return Err(invalid()),
            })
        }
        "duration" | "fps" => {
            let (low, high, low_strict, high_strict) =
                numeric_range(value, key == "duration").ok_or_else(invalid)?;
            let prefix = if key == "duration" {
                "duration"
            } else {
                "frameRate"
            };
            filters["advanced"][format!("{prefix}Min")] = json!(low);
            filters["advanced"][format!("{prefix}Max")] = json!(high);
            filters["advanced"][format!("{prefix}MinExclusive")] = json!(low_strict);
            filters["advanced"][format!("{prefix}MaxExclusive")] = json!(high_strict);
        }
        "date" => {
            let date = |value: &str| -> Option<String> {
                let value = match value.len() {
                    8 if value.bytes().all(|b| b.is_ascii_digit()) => value.to_owned(),
                    10 if value.bytes().enumerate().all(|(index, b)| {
                        if matches!(index, 4 | 7) {
                            b == b'-'
                        } else {
                            b.is_ascii_digit()
                        }
                    }) =>
                    {
                        value.replace('-', "")
                    }
                    _ => return None,
                };
                folder::file_ops::is_valid_manual_date(&value).then_some(value)
            };
            let (from, to) = if let Some((from, to)) = value.split_once("..") {
                (
                    if from == "*" {
                        String::new()
                    } else {
                        date(from).ok_or_else(invalid)?
                    },
                    if to == "*" {
                        String::new()
                    } else {
                        date(to).ok_or_else(invalid)?
                    },
                )
            } else if let Some(from) = value.strip_prefix(">=") {
                (date(from).ok_or_else(invalid)?, String::new())
            } else if let Some(to) = value.strip_prefix("<=") {
                (String::new(), date(to).ok_or_else(invalid)?)
            } else {
                let date = date(value).ok_or_else(invalid)?;
                (date.clone(), date)
            };
            if !from.is_empty() && !to.is_empty() && from > to {
                return Err(invalid());
            }
            filters["dateFrom"] = json!(from);
            filters["dateTo"] = json!(to);
        }
        "type" | "audio" | "classified" => return Err(invalid()),
        _ => return Err(format!("未知搜索条件：{key}")),
    }
    let criteria: FilterCriteria =
        serde_json::from_value(filters.clone()).map_err(|e| e.to_string())?;
    criteria.validate()?;
    Ok(filters)
}

fn numeric_range(text: &str, duration: bool) -> Option<(Option<f64>, Option<f64>, bool, bool)> {
    if text.contains("...") {
        return None;
    }
    let number = |text: &str| -> Option<f64> {
        let (text, scale) = if duration {
            match text.chars().last()?.to_ascii_lowercase() {
                's' => (&text[..text.len() - 1], 1.),
                'm' => (&text[..text.len() - 1], 60.),
                'h' => (&text[..text.len() - 1], 3600.),
                _ => (text, 1.),
            }
        } else {
            (text, 1.)
        };
        if text.starts_with(['+', '-']) {
            return None;
        }
        let value = text.parse::<f64>().ok()? * scale;
        (value.is_finite()
            && value >= 0.
            && !(value == 0.
                && text
                    .split(['e', 'E'])
                    .next()?
                    .bytes()
                    .any(|b| matches!(b, b'1'..=b'9'))))
        .then_some(value)
    };
    let parse_bound = |text: &str, low: bool| -> Option<(Option<f64>, bool)> {
        if text == "*" {
            return Some((None, false));
        }
        let inclusive = if low { ">=" } else { "<=" };
        let strict = if low { ">" } else { "<" };
        if let Some(text) = text.strip_prefix(inclusive) {
            Some((Some(number(text)?), false))
        } else if let Some(text) = text.strip_prefix(strict) {
            Some((Some(number(text)?), true))
        } else {
            Some((Some(number(text)?), false))
        }
    };
    let result = if let Some((low, high)) = text.split_once("..") {
        let (low, ls) = parse_bound(low, true)?;
        let (high, hs) = parse_bound(high, false)?;
        (low, high, ls, hs)
    } else if text.starts_with('>') {
        let (v, s) = parse_bound(text, true)?;
        (v, None, s, false)
    } else if text.starts_with('<') {
        let (v, s) = parse_bound(text, false)?;
        (None, v, false, s)
    } else {
        let n = number(text)?;
        (Some(n), Some(n), false, false)
    };
    if let (Some(low), Some(high)) = (result.0, result.1)
        && low > high
    {
        None
    } else {
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn precedence_ranges_and_literal_phrases() {
        let result = parse("type:video duration:>1m OR NOT (tag:\"Red Team\" fps:<=24)").unwrap();
        assert_eq!(result["expression"]["op"], "or");
        assert_eq!(
            result["expression"]["children"][0]["children"][1]["filters"]["advanced"]["durationMin"],
            60.
        );
        assert_eq!(result["expression"]["children"][1]["op"], "not");
        assert_eq!(parse("family holiday").unwrap()["query"], "family holiday");
        assert_eq!(
            parse("\"OR (file:one)\"").unwrap()["query"],
            "OR (file:one)"
        );
    }
    #[test]
    fn formatted_filters_keep_boolean_semantics() {
        for query in [
            "duration:>10..<=20",
            "type:video OR NOT (tag:wide fps:>=24)",
            "date:20260101..*",
            "\"OR (file:one)\"",
            "resolution:4k classified:no audio:no codec:h264",
            "type:all OR tag:x",
            "NOT type:all",
            "tag:x AND (type:all OR NOT type:all)",
            "\"\" OR tag:x",
            "NOT \"\"",
            "date:2026-01-02..2026-03-04",
            "date:>=2026-01-02",
        ] {
            let parsed = parse(query).unwrap();
            let formatted = format(&parsed);
            assert_eq!(parse(&formatted).unwrap(), parsed, "{query} -> {formatted}");
        }
        assert_eq!(format(&parse("").unwrap()), "");
    }
    #[test]
    fn invalid_drafts_never_become_filters() {
        for input in [
            "unknown:yes",
            "type:sound",
            "audio:all",
            "audio:with",
            "audio:without",
            "classified:all",
            "resolution:all",
            "duration:NaN",
            "fps:1h",
            "date:2026-02-30",
            "date:2026-01-02-",
            "date:2026--01-02",
            "date:2026-0102",
            "date:2026-01-02..2026--03-04",
            "date:<=2026-01-02-",
            "(x",
            "x OR",
            "tag:\"open",
            "duration:1e-9999",
            "duration:3..2",
            "duration:0...2",
            "fps:0...2",
            "duration:1..2..3",
        ] {
            assert!(parse(input).is_err(), "{input}");
        }
        assert!(parse(&"NOT ".repeat(9)).is_err());
        assert!(parse(&vec!["tag:a"; 65].join(" OR ")).is_err());
    }
    #[test]
    fn web_query_compatibility() {
        let filters = parse("family type:video holiday audio:yes").unwrap();
        assert_eq!(filters["query"], "family holiday");
        assert_eq!(filters["advanced"]["audio"], "with");
        assert!(filters["expression"].is_null());
        assert_eq!(parse("rock and roll").unwrap()["query"], "rock and roll");
        assert_eq!(parse("audio:no").unwrap()["advanced"]["audio"], "without");
        assert_eq!(parse("tag:one tag:two").unwrap()["expression"]["op"], "and");
        assert_eq!(parse(&format(&filters)).unwrap(), filters);
    }

    #[test]
    fn adjacent_text_keeps_the_web_phrase_grouping() {
        for (query, equivalent) in [
            (
                "camera one OR camera two",
                "\"camera one\" OR \"camera two\"",
            ),
            ("NOT camera one", "NOT \"camera one\""),
            (
                "camera \"type:video\" archive OR audio:yes",
                "\"camera type:video archive\" OR audio:yes",
            ),
            (
                "family type:video holiday audio:yes",
                "\"family holiday\" type:video audio:yes",
            ),
        ] {
            assert_eq!(parse(query).unwrap(), parse(equivalent).unwrap(), "{query}");
        }
        // Explicit AND separates filename predicates; plain spaces do not.
        let filters = parse("camera AND one").unwrap();
        let children = filters["expression"]["children"].as_array().unwrap();
        assert_eq!(children.len(), 2);
        assert_eq!(children[0]["filters"]["query"], "camera");
        assert_eq!(children[1]["filters"]["query"], "one");
    }

    #[test]
    fn redundant_parentheses_do_not_reduce_the_expression_depth_limit() {
        let query = format!("{}tag:a", "NOT ".repeat(7));
        let filters = parse(&query).unwrap();
        assert_eq!(parse(&format(&filters)).unwrap(), filters);
        assert_eq!(
            parse(&format!("{}tag:a{}", "(".repeat(10), ")".repeat(10))).unwrap(),
            parse("tag:a").unwrap()
        );
        assert!(parse(&format!("{}tag:a", "NOT ".repeat(8))).is_err());
        assert!(parse(&format!("{}tag:a{}", "(".repeat(65), ")".repeat(65))).is_err());
    }
}
