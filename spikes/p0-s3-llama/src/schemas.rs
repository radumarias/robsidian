//! The two output shapes the JSON check uses, and the code that checks an output fits.
//!
//! The check does not trust the grammar: it parses with `serde_json` into a typed struct
//! that refuses unknown fields, then checks every bound the schema states.

use serde::Deserialize;

/// A typed decision about a note, the shape P3-05a's router asks for.
pub const DECISION_SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "answer": { "type": "string", "enum": ["yes", "no", "unsure"] },
    "confidence": { "type": "integer", "minimum": 0, "maximum": 100 },
    "priority": { "type": "string", "enum": ["low", "normal", "high"] },
    "minutes": { "anyOf": [ { "type": "integer", "minimum": 1, "maximum": 600 }, { "type": "null" } ] },
    "tags": { "type": "array", "items": { "type": "string", "minLength": 1, "maxLength": 24 }, "maxItems": 3 },
    "reason": { "type": "string", "maxLength": 80 }
  },
  "required": ["answer", "confidence", "priority", "minutes", "tags", "reason"],
  "additionalProperties": false
}"#;

/// One call of one of two tools, the shape the agent's tool calls take.
pub const TOOL_CALL_SCHEMA: &str = r#"{
  "oneOf": [
    {
      "type": "object",
      "properties": {
        "tool": { "const": "search_notes" },
        "args": {
          "type": "object",
          "properties": {
            "query": { "type": "string", "minLength": 1, "maxLength": 60 },
            "limit": { "type": "integer", "minimum": 1, "maximum": 20 }
          },
          "required": ["query", "limit"],
          "additionalProperties": false
        }
      },
      "required": ["tool", "args"],
      "additionalProperties": false
    },
    {
      "type": "object",
      "properties": {
        "tool": { "const": "add_task" },
        "args": {
          "type": "object",
          "properties": {
            "note": { "type": "string", "minLength": 1, "maxLength": 60 },
            "text": { "type": "string", "minLength": 1, "maxLength": 120 },
            "done": { "type": "boolean" }
          },
          "required": ["note", "text", "done"],
          "additionalProperties": false
        }
      },
      "required": ["tool", "args"],
      "additionalProperties": false
    }
  ]
}"#;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Decision {
    answer: String,
    confidence: i64,
    priority: String,
    minutes: Option<i64>,
    tags: Vec<String>,
    reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "tool",
    content = "args",
    deny_unknown_fields,
    rename_all = "snake_case"
)]
enum ToolCall {
    SearchNotes(SearchArgs),
    AddTask(AddTaskArgs),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    query: String,
    limit: i64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AddTaskArgs {
    note: String,
    text: String,
    #[allow(dead_code)]
    done: bool,
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

fn bound(what: &str, ok: bool) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(format!("{what} out of bounds"))
    }
}

/// Whether `text` is one JSON value (nothing after it but whitespace).
///
/// # Errors
///
/// `serde_json`'s message when it is not.
pub fn parses(text: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(text).map_err(|e| e.to_string())
}

/// Checks `text` against [`DECISION_SCHEMA`].
///
/// # Errors
///
/// What does not fit.
pub fn check_decision(text: &str) -> Result<(), String> {
    let d: Decision = serde_json::from_str(text).map_err(|e| e.to_string())?;
    bound(
        "answer",
        ["yes", "no", "unsure"].contains(&d.answer.as_str()),
    )?;
    bound("confidence", (0..=100).contains(&d.confidence))?;
    bound(
        "priority",
        ["low", "normal", "high"].contains(&d.priority.as_str()),
    )?;
    bound("minutes", d.minutes.is_none_or(|m| (1..=600).contains(&m)))?;
    bound("tags", d.tags.len() <= 3)?;
    bound("tag", d.tags.iter().all(|t| (1..=24).contains(&chars(t))))?;
    bound("reason", chars(&d.reason) <= 80)
}

/// Checks `text` against [`TOOL_CALL_SCHEMA`].
///
/// # Errors
///
/// What does not fit.
pub fn check_tool_call(text: &str) -> Result<(), String> {
    match serde_json::from_str::<ToolCall>(text).map_err(|e| e.to_string())? {
        ToolCall::SearchNotes(a) => {
            bound("query", (1..=60).contains(&chars(&a.query)))?;
            bound("limit", (1..=20).contains(&a.limit))
        }
        ToolCall::AddTask(a) => {
            bound("note", (1..=60).contains(&chars(&a.note)))?;
            bound("text", (1..=120).contains(&chars(&a.text)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_are_json() {
        parses(DECISION_SCHEMA).unwrap();
        parses(TOOL_CALL_SCHEMA).unwrap();
    }

    #[test]
    fn decision_check() {
        let ok = r#"{"answer":"yes","confidence":90,"priority":"high","minutes":null,"tags":["work"],"reason":"due Friday"}"#;
        check_decision(ok).unwrap();
        let extra = ok.replace(r#""reason""#, r#""x":1,"reason""#);
        assert!(check_decision(&extra).is_err());
        let range = ok.replace("90", "101");
        assert!(check_decision(&range).is_err());
        let tag = ok.replace(r#"["work"]"#, r#"[""]"#);
        assert!(check_decision(&tag).is_err());
        assert!(check_decision(&ok[..ok.len() - 1]).is_err());
    }

    /// llama.cpp's converter allows any `\uXXXX` escape in a string, lone surrogates
    /// included, and `serde_json` refuses those. Not seen in the runs, but possible.
    #[test]
    fn grammar_allows_what_serde_refuses() {
        let lone = r#"{"answer":"no","confidence":1,"priority":"low","minutes":null,"tags":[],"reason":"\ud800"}"#;
        assert!(check_decision(lone).is_err());
    }

    #[test]
    fn tool_call_check() {
        check_tool_call(r#"{"tool":"search_notes","args":{"query":"tax","limit":5}}"#).unwrap();
        check_tool_call(
            r#"{"args":{"note":"Inbox","text":"call Ana","done":false},"tool":"add_task"}"#,
        )
        .unwrap();
        assert!(
            check_tool_call(r#"{"tool":"search_notes","args":{"query":"tax","limit":0}}"#).is_err()
        );
        assert!(check_tool_call(r#"{"tool":"delete","args":{}}"#).is_err());
        assert!(
            check_tool_call(r#"{"tool":"add_task","args":{"query":"tax","limit":5}}"#).is_err()
        );
    }
}
