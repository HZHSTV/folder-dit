//! Local, caret-scoped completions for the native query editor.
//! Keep the vocabulary and completion behavior aligned with searchSuggestions.ts.
use serde_json::Value;
use std::{collections::HashMap, ops::Range};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Suggestion {
    pub value: String,
    /// Byte offset, as used by GPUI's input cursor.
    pub caret: usize,
    pub label: String,
    pub context: String,
    pub hint: (&'static str, &'static str),
    pub continue_completion: bool,
}

struct Qualifier {
    key: &'static str,
    hint: (&'static str, &'static str),
    presets: &'static [&'static str],
}

const QUALIFIERS: &[Qualifier] = &[
    Qualifier {
        key: "type",
        hint: ("Media type", "素材类型"),
        presets: &["video", "image", "all"],
    },
    Qualifier {
        key: "duration",
        hint: ("Video duration (seconds)", "视频时长（秒）"),
        presets: &[">=10", "<1m", "10..60"],
    },
    Qualifier {
        key: "fps",
        hint: ("Video frame rate", "视频帧率"),
        presets: &["24", "25", "30", "50", "60", ">=50"],
    },
    Qualifier {
        key: "resolution",
        hint: ("Resolution (short edge)", "分辨率（短边）"),
        presets: &["sd", "720p", "1080p", "4k"],
    },
    Qualifier {
        key: "codec",
        hint: ("Video codec", "视频编码"),
        presets: &["h264", "hevc", "prores"],
    },
    Qualifier {
        key: "audio",
        hint: ("Video audio", "视频音频"),
        presets: &["yes", "no"],
    },
    Qualifier {
        key: "classified",
        hint: ("Classification status", "分类状态"),
        presets: &["yes", "no"],
    },
    Qualifier {
        key: "tag",
        hint: ("Label from any project dimension", "项目任意维度的标签"),
        presets: &[],
    },
    // Explicit examples, not dates inferred from the current project or clock.
    Qualifier {
        key: "date",
        hint: ("Shooting date", "拍摄日期"),
        presets: &[
            "2026-01-01",
            ">=2026-01-01",
            "<=2026-12-31",
            "2026-01-01..2026-12-31",
        ],
    },
];
const OPERATORS: &[(&str, (&str, &str))] = &[
    ("AND", ("Match both conditions", "同时匹配条件")),
    ("OR", ("Match either condition", "匹配任一条件")),
    ("NOT", ("Exclude a condition", "排除条件")),
];

fn operator(text: &str) -> bool {
    OPERATORS.iter().any(|(name, _)| *name == text)
}

/// Unlike the parser, tolerate unfinished quotes while the user is typing.
fn tokens(query: &str) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    let mut chars = query.char_indices().peekable();
    while let Some((start, character)) = chars.next() {
        if character.is_whitespace() {
            continue;
        }
        if matches!(character, '(' | ')') {
            result.push(start..start + 1);
            continue;
        }
        let mut quoted = character == '"';
        while let Some(&(_, character)) = chars.peek() {
            if !quoted && (character.is_whitespace() || matches!(character, '(' | ')')) {
                break;
            }
            chars.next();
            if quoted
                && character == '\\'
                && chars.peek().is_some_and(|(_, ch)| matches!(ch, '"' | '\\'))
            {
                chars.next();
            } else if character == '"' {
                quoted = !quoted;
            }
        }
        result.push(start..chars.peek().map_or(query.len(), |(offset, _)| *offset));
    }
    result
}

fn decoded_prefix(value: &str) -> String {
    let Some(value) = value.strip_prefix('"') else {
        return value.to_owned();
    };
    let mut result = String::new();
    let mut chars = value.chars().peekable();
    while let Some(character) = chars.next() {
        if character == '"' {
            break;
        }
        if character == '\\' && chars.peek().is_some_and(|ch| matches!(ch, '"' | '\\')) {
            result.push(chars.next().unwrap());
        } else {
            result.push(character);
        }
    }
    result
}

fn quote(value: &str) -> String {
    if value.is_empty()
        || operator(value)
        || value
            .chars()
            .any(|ch| ch.is_whitespace() || matches!(ch, ':' | '"' | '\\' | '(' | ')'))
    {
        super::quote(value)
    } else {
        value.to_owned()
    }
}

fn tags(prefix: &str, rules: &[Value]) -> Vec<(String, String)> {
    let by_id: HashMap<_, _> = rules
        .iter()
        .filter_map(|rule| Some((rule["id"].as_u64()?, rule)))
        .collect();
    let mut matches: Vec<(String, Vec<String>)> = Vec::new();
    let mut by_name = HashMap::new();
    for rule in rules {
        let Some(name) = rule["name"].as_str().filter(|name| !name.trim().is_empty()) else {
            continue;
        };
        let key = name.to_lowercase();
        if !key.contains(prefix) {
            continue;
        }
        let index = if let Some(index) = by_name.get(&key) {
            *index
        } else if matches.len() < 10 {
            let index = matches.len();
            by_name.insert(key, index);
            matches.push((name.to_owned(), Vec::new()));
            index
        } else {
            continue;
        };
        let mut path = Vec::new();
        let mut visited = std::collections::HashSet::from([rule["id"].as_u64().unwrap_or(0)]);
        let mut parent = rule["parent"].as_u64();
        while let Some(id) = parent.filter(|id| visited.insert(*id)) {
            let Some(ancestor) = by_id.get(&id) else {
                break;
            };
            if let Some(name) = ancestor["name"].as_str() {
                path.push(name);
            }
            parent = ancestor["parent"].as_u64();
        }
        path.reverse();
        let context = path.join(" / ");
        if !context.is_empty() && !matches[index].1.contains(&context) {
            matches[index].1.push(context);
        }
    }
    matches
        .into_iter()
        .map(|(name, contexts)| (name, contexts.join(" · ")))
        .collect()
}

pub(crate) fn suggest(query: &str, caret: usize, rules: &[Value]) -> Vec<Suggestion> {
    if query.len() > 8192 || !query.is_char_boundary(caret) || query.chars().any(char::is_control) {
        return Vec::new();
    }
    let tokens = tokens(query);
    let mut active = tokens
        .iter()
        .find(|token| token.contains(&caret))
        .or_else(|| tokens.iter().find(|token| token.end == caret))
        .cloned()
        .unwrap_or(caret..caret);
    if &query[active.clone()] == ")" && caret == active.start {
        active = tokens
            .iter()
            .find(|token| token.end == caret)
            .cloned()
            .unwrap_or(active);
    }
    let mut raw = &query[active.clone()];
    if raw.starts_with('"') {
        return Vec::new();
    }
    if caret == active.end && (raw == "(" || operator(raw)) {
        active = caret..caret;
        raw = "";
    }
    if raw == ")" {
        return Vec::new();
    }
    let source_before = &query[..active.start];
    let before = format!(
        "{source_before}{}",
        if active.is_empty()
            && source_before
                .chars()
                .next_back()
                .is_some_and(|ch| !ch.is_whitespace() && ch != '(')
        {
            " "
        } else {
            ""
        }
    );
    let after = &query[active.end..];
    let prefix = &query[active.start..caret];
    let replacement = |text: String, label: String, context: String, hint, keep_open, delimiter| {
        let existing_space = after.chars().next().filter(|ch| ch.is_whitespace());
        let separator = if delimiter && existing_space.is_none() {
            " "
        } else {
            ""
        };
        Suggestion {
            caret: before.len()
                + text.len()
                + if delimiter {
                    existing_space.map_or(1, char::len_utf8)
                } else {
                    0
                },
            value: format!("{before}{text}{separator}{after}"),
            label,
            context,
            hint,
            continue_completion: keep_open,
        }
    };
    let mut result = Vec::new();
    let colon = raw.find(':');
    if colon.is_none_or(|colon| caret <= active.start + colon) {
        if raw.contains('"') || !prefix.chars().all(|ch| ch.is_ascii_alphabetic()) {
            return result;
        }
        for qualifier in QUALIFIERS
            .iter()
            .filter(|q| q.key.starts_with(&prefix.to_ascii_lowercase()))
        {
            let text = format!("{}:", qualifier.key);
            result.push(replacement(
                text.clone(),
                text,
                String::new(),
                qualifier.hint,
                true,
                false,
            ));
        }
        let previous = tokens
            .iter()
            .rev()
            .find(|token| token.end <= active.start)
            .map_or("", |token| &query[token.clone()]);
        let after_operand = previous == ")"
            || (!previous.is_empty()
                && previous != "("
                && !operator(previous)
                && super::parse(previous).is_ok());
        for &(name, hint) in OPERATORS {
            if name.starts_with(prefix) && (after_operand || (name == "NOT" && previous != "NOT")) {
                result.push(replacement(
                    name.into(),
                    name.into(),
                    String::new(),
                    hint,
                    true,
                    true,
                ));
            }
        }
    } else {
        let colon = colon.unwrap();
        let key = raw[..colon].to_ascii_lowercase();
        let Some(qualifier) = QUALIFIERS.iter().find(|q| q.key == key) else {
            return result;
        };
        let value_prefix = decoded_prefix(&prefix[colon + 1..]).to_lowercase();
        let raw_value = decoded_prefix(&raw[colon + 1..]).to_lowercase();
        let complete = caret == active.end && super::parse(raw).is_ok();
        // Check the complete vocabulary before the tag popup's ten-item cap.
        // Otherwise an exact tag behind ten partial matches steals Enter.
        if complete
            && if key == "tag" {
                rules.iter().any(|rule| {
                    rule["name"]
                        .as_str()
                        .is_some_and(|name| name.to_lowercase() == raw_value)
                })
            } else {
                qualifier.presets.iter().any(|preset| *preset == raw_value)
            }
        {
            return result;
        }
        let candidates = if key == "tag" {
            tags(&value_prefix, rules)
        } else {
            qualifier
                .presets
                .iter()
                .filter(|preset| preset.starts_with(&value_prefix))
                .map(|preset| ((*preset).to_owned(), String::new()))
                .collect()
        };
        for (value, context) in candidates {
            let text = format!(
                "{key}:{}",
                if key == "tag" {
                    quote(&value)
                } else {
                    value.clone()
                }
            );
            if super::parse(&text).is_ok() {
                let label = if key == "tag" { value } else { text.clone() };
                result.push(replacement(
                    text,
                    label,
                    context,
                    qualifier.hint,
                    false,
                    true,
                ));
            }
        }
    }
    result.retain(|item| item.value.len() <= 8192);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rules() -> Vec<Value> {
        vec![
            json!({"id":1,"parent":null,"name":"旅行"}),
            json!({"id":2,"parent":1,"name":"夜景 \"A\" \\ 镜头"}),
            json!({"id":3,"parent":null,"name":"Wide shot"}),
        ]
    }
    fn end(query: &str) -> Vec<Suggestion> {
        suggest(query, query.len(), &rules())
    }
    fn labels(items: &[Suggestion]) -> Vec<&str> {
        items.iter().map(|item| item.label.as_str()).collect()
    }

    #[test]
    fn names_continue_into_parser_valid_values_without_submitting() {
        let all = end("");
        assert_eq!(
            labels(&all),
            [
                "type:",
                "duration:",
                "fps:",
                "resolution:",
                "codec:",
                "audio:",
                "classified:",
                "tag:",
                "date:",
                "NOT"
            ]
        );
        for name in all.iter().filter(|name| name.label != "NOT") {
            assert!(name.continue_completion);
            assert_eq!(name.caret, name.value.len());
            let values = suggest(&name.value, name.caret, &rules());
            assert!(!values.is_empty(), "{}", name.label);
            for value in values {
                assert!(super::super::parse(&value.value).is_ok(), "{}", value.value);
                assert!(!value.continue_completion);
                assert_eq!(value.caret, value.value.len());
            }
        }
        assert_eq!(labels(&end("TYPE:video duration:10 t")), ["type:", "tag:"]);
        assert_eq!(labels(&end("CO")), ["codec:"]);
        assert_eq!(labels(&end("codec:H")), ["codec:h264", "codec:hevc"]);
        assert_eq!(labels(&end("fps:3")), ["fps:30"]);
    }

    #[test]
    fn replacements_preserve_surrounding_query_and_byte_caret() {
        let query = "旅行 co  fps:30";
        let name = &suggest(query, "旅行 co".len(), &rules())[0];
        assert_eq!(name.value, "旅行 codec:  fps:30");
        assert_eq!(name.caret, "旅行 codec:".len());
        let value = &suggest(&name.value, name.caret, &rules())[0];
        assert_eq!(value.value, "旅行 codec:h264  fps:30");
        assert_eq!(&value.value[value.caret..], " fps:30");
        let unicode_space = &suggest("codec:H　fps:30", "codec:H".len(), &rules())[0];
        assert_eq!(&unicode_space.value[unicode_space.caret..], "fps:30");
        let middle = &suggest("type:video fps:30", 7, &rules())[0];
        assert_eq!(middle.value, "type:video fps:30");
        assert_eq!(middle.caret, "type:video ".len());
    }

    #[test]
    fn tags_quote_user_names_and_include_ancestor_context() {
        let value = &end("type:video tag:\"夜")[0];
        assert_eq!(value.context, "旅行");
        assert_eq!(
            super::super::parse(&value.value).unwrap()["tagQuery"],
            rules()[1]["name"]
        );
        let query = "tag:wi fps:30";
        let value = &suggest(query, 6, &rules())[0];
        assert_eq!(value.value, "tag:\"Wide shot\" fps:30");
        assert_eq!(&value.value[value.caret..], "fps:30");
        let special = ["AND", "x:y", "(wide)", "x\\y", "x\"y", "中文 🎬"];
        for name in special {
            let rules = vec![json!({"id":1,"parent":null,"name":name})];
            let value = &suggest("tag:", 4, &rules)[0];
            assert_eq!(super::super::parse(&value.value).unwrap()["tagQuery"], name);
        }
    }

    #[test]
    fn completed_values_and_literal_filenames_do_not_suggest() {
        for query in [
            "type:video",
            "TYPE:VIDEO",
            "duration:10..60",
            "fps:50",
            "codec:\"h264\"",
            "tag:\"Wide shot\"",
            "date:2026-01-01",
            "\"type:video\"",
            "\"unfinished fps:",
            "holiday.mp4",
            "not-a-key",
            "unknown:",
            "(tag:\"Wide shot\")",
        ] {
            assert!(end(query).is_empty(), "{query}");
        }
        assert!(!end("codec:\"h264").is_empty());
        assert!(!end("\"name \\\" fps:30 \\\\ ending\" ").is_empty());
        assert!(suggest("旅行", 1, &rules()).is_empty());
        assert!(suggest("type:", usize::MAX, &rules()).is_empty());
        assert!(end(&"x".repeat(8193)).is_empty());
    }

    #[test]
    fn boolean_groups_and_repeated_qualifiers_remain_editable() {
        for query in [
            "type:video AND ",
            "type:video OR ",
            "type:video AND",
            "NOT ",
            "type:video AND NOT ",
            "type:video AND (",
        ] {
            assert!(
                end(query).iter().any(|item| item.label == "tag:"),
                "{query}"
            );
        }
        assert_eq!(labels(&end("type:video AN")), ["AND"]);
        assert!(end("type:video an").is_empty());
        assert_eq!(end("type:video AND")[0].value, "type:video AND type:");
        assert_eq!(
            end("tag:旅行 OR tag:wi")[0].value,
            "tag:旅行 OR tag:\"Wide shot\" "
        );
        let before_close = &suggest("(type:vi)", 8, &rules())[0];
        assert_eq!(before_close.value, "(type:video )");
        assert_eq!(&before_close.value[before_close.caret..], ")");
        for qualifier in QUALIFIERS.iter().filter(|q| q.key != "tag") {
            let prefix = format!(
                "{}:{} {}:",
                qualifier.key, qualifier.presets[0], qualifier.key
            );
            for value in end(&prefix) {
                assert!(super::super::parse(&value.value).is_ok());
            }
        }
    }

    #[test]
    fn tag_results_are_bounded_deduplicated_and_cycle_safe() {
        let mut rules: Vec<_> = (1..=15)
            .map(|id| json!({"id":id,"parent":null,"name":format!("Tag {id}")}))
            .collect();
        rules.push(json!({"id":16,"parent":1,"name":"tag 2"}));
        rules[0]["parent"] = json!(16);
        let values = suggest("tag:", 4, &rules);
        assert_eq!(values.len(), 10);
        assert!(values[1].context.contains("Tag 1"));
    }

    #[test]
    fn exact_tag_after_ten_partial_matches_leaves_enter_for_submission() {
        let mut rules: Vec<_> = (0..10)
            .map(|id| json!({"id":id,"parent":null,"name":format!("Tag 11 extra {id}")}))
            .collect();
        rules.push(json!({"id":10,"parent":null,"name":"Tag 11"}));
        let incomplete = "tag:\"Tag 11";
        assert_eq!(suggest(incomplete, incomplete.len(), &rules).len(), 10);
        for query in ["tag:\"Tag 11\"", "tag:\"TAG 11\""] {
            assert!(suggest(query, query.len(), &rules).is_empty());
        }
    }
}
