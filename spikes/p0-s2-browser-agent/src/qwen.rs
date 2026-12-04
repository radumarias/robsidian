//! Tool calls for a model whose runtime has no tool support: WebLLM accepts `tools` only
//! for its Hermes models, so the request Rig sends (OpenAI chat-completions JSON) is
//! rewritten into plain messages in the Qwen3.5 chat format, and the model's text is
//! parsed back into OpenAI `tool_calls`.
//!
//! Qwen3.5 uses the Qwen3-Coder tool format (parsers name it `qwen3_coder`): a call is
//!
//! ```text
//! <tool_call>
//! <function=search_notes>
//! <parameter=query>
//! sourdough
//! </parameter>
//! </function>
//! </tool_call>
//! ```
//!
//! and a tool result goes back in a user turn inside `<tool_response>`. The parser also
//! takes the older Hermes form (`<tool_call>{"name": ..., "arguments": {...}}</tool_call>`)
//! and records which form it saw.

use std::fmt::Write as _;

use serde::Serialize;
use serde_json::{Map, Value, json};

/// The tool block of the system prompt, as the Qwen3.5 template words it.
const TOOL_HEADER: &str = "# Tools\n\nYou have access to the following functions:\n\n<tools>";
const TOOL_FOOTER: &str = "</tools>\n\n\
If you choose to call a function ONLY reply in the following format with NO suffix:\n\n\
<tool_call>\n<function=example_function_name>\n<parameter=example_parameter_1>\nvalue_1\n\
</parameter>\n<parameter=example_parameter_2>\nThis is the value for the second parameter\n\
that can span\nmultiple lines\n</parameter>\n</function>\n</tool_call>\n\n\
<IMPORTANT>\nReminder:\n\
- Function calls MUST follow the specified format: an inner <function=...></function> block \
must be nested within <tool_call></tool_call> XML tags\n\
- Required parameters MUST be specified\n\
- You may provide optional reasoning for your function call in natural language BEFORE the \
function call, but NOT after\n\
- If there is no function call available, answer the question like normal with your current \
knowledge and do not tell the user about function calls\n</IMPORTANT>";

/// The text of an OpenAI message `content`: a string, or an array of parts whose text
/// parts are joined.
#[must_use]
pub fn text_of(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The `tools` of an OpenAI request as `(name, description, parameters)`.
#[must_use]
pub fn tools_of(request: &Value) -> Vec<(String, String, Value)> {
    request
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|tool| {
            let function = tool.get("function")?;
            Some((
                function.get("name")?.as_str()?.to_owned(),
                function
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                function
                    .get("parameters")
                    .cloned()
                    .unwrap_or_else(|| json!({"type": "object"})),
            ))
        })
        .collect()
}

/// The system prompt's tool block for `tools`.
#[must_use]
pub fn tool_block(tools: &[(String, String, Value)]) -> String {
    let mut block = String::from(TOOL_HEADER);
    for (name, description, parameters) in tools {
        let tool = json!({
            "type": "function",
            "function": {"name": name, "description": description, "parameters": parameters},
        });
        block.push('\n');
        block.push_str(&tool.to_string());
    }
    block.push('\n');
    block.push_str(TOOL_FOOTER);
    block
}

/// One call in the Qwen3.5 form, as the template renders an earlier assistant turn.
#[must_use]
pub fn render_call(name: &str, arguments: &Value) -> String {
    let mut out = format!("<tool_call>\n<function={name}>\n");
    if let Some(arguments) = arguments.as_object() {
        for (key, value) in arguments {
            let value = match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            let _ = write!(out, "<parameter={key}>\n{value}\n</parameter>\n");
        }
    }
    out.push_str("</function>\n</tool_call>");
    out
}

/// Rewrites the `messages` of an OpenAI request into messages WebLLM takes for a model
/// without tool support: the tool block goes into the system message, earlier calls into
/// the assistant text, and tool results into a user turn.
#[must_use]
pub fn to_plain_messages(request: &Value) -> Vec<Value> {
    let tools = tools_of(request);
    let messages = request
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut system = Vec::new();
    if !tools.is_empty() {
        system.push(tool_block(&tools));
    }
    let mut out: Vec<Value> = Vec::new();
    let mut responses: Vec<String> = Vec::new();
    let flush = |out: &mut Vec<Value>, responses: &mut Vec<String>| {
        if !responses.is_empty() {
            out.push(json!({"role": "user", "content": responses.join("\n")}));
            responses.clear();
        }
    };
    for message in &messages {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .unwrap_or("user");
        let text = text_of(message.get("content"));
        match role {
            "system" | "developer" => system.push(text),
            "tool" => responses.push(format!("<tool_response>\n{text}\n</tool_response>")),
            "assistant" => {
                flush(&mut out, &mut responses);
                let mut parts = Vec::new();
                if !text.trim().is_empty() {
                    parts.push(text.trim().to_owned());
                }
                for call in message
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let function = call.get("function").unwrap_or(&Value::Null);
                    let name = function.get("name").and_then(Value::as_str).unwrap_or("");
                    let arguments = match function.get("arguments") {
                        Some(Value::String(raw)) => {
                            serde_json::from_str(raw).unwrap_or(Value::Null)
                        }
                        Some(other) => other.clone(),
                        None => Value::Null,
                    };
                    parts.push(render_call(name, &arguments));
                }
                out.push(json!({"role": "assistant", "content": parts.join("\n\n")}));
            }
            _ => {
                flush(&mut out, &mut responses);
                out.push(json!({"role": "user", "content": text}));
            }
        }
    }
    flush(&mut out, &mut responses);
    if !system.is_empty() {
        out.insert(0, json!({"role": "system", "content": system.join("\n\n")}));
    }
    out
}

/// How a call was written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// `<tool_call><function=..>` as Qwen3.5 is trained to write it.
    QwenXml,
    /// `<tool_call>{"name":..,"arguments":..}</tool_call>`, the Hermes form.
    HermesJson,
}

/// A call parsed out of the model's text.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ParsedCall {
    /// The function name.
    pub name: String,
    /// The arguments, as an object.
    pub arguments: Value,
    /// How it was written.
    pub form: Form,
    /// Why it does not fit the tool's schema; empty when it does.
    pub problems: Vec<String>,
}

/// The model's text, split into what it says and the calls it makes.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Parsed {
    /// The text outside the calls, with any `<think>` block removed.
    pub text: String,
    /// The calls, in order.
    pub calls: Vec<ParsedCall>,
    /// `<tool_call>` blocks that could not be read at all.
    pub unreadable: Vec<String>,
}

/// Splits `output` into text and calls, and checks each call against `tools`.
#[must_use]
pub fn parse_output(output: &str, tools: &[(String, String, Value)]) -> Parsed {
    let mut rest = strip_think(output);
    let mut parsed = Parsed::default();
    let mut text = String::new();
    while let Some(start) = rest.find("<tool_call>") {
        text.push_str(&rest[..start]);
        let after = &rest[start + "<tool_call>".len()..];
        let (inner, next) = match after.find("</tool_call>") {
            Some(end) => (&after[..end], &after[end + "</tool_call>".len()..]),
            // A call cut off by the token limit or a stop token: read what is there.
            None => (after, ""),
        };
        match parse_call(inner.trim()) {
            Some((name, arguments, form)) => {
                let problems = check(&name, &arguments, tools);
                parsed.calls.push(ParsedCall {
                    name,
                    arguments,
                    form,
                    problems,
                });
            }
            None => parsed.unreadable.push(inner.trim().to_owned()),
        }
        rest = next.to_owned();
    }
    text.push_str(&rest);
    text.trim().clone_into(&mut parsed.text);
    parsed
}

fn strip_think(output: &str) -> String {
    match (output.find("<think>"), output.find("</think>")) {
        (_, Some(end)) => {
            let before = output[..end]
                .find("<think>")
                .map_or("", |start| &output[..start]);
            format!("{before}{}", &output[end + "</think>".len()..])
        }
        (Some(start), None) => output[..start].to_owned(),
        (None, None) => output.to_owned(),
    }
}

fn parse_call(inner: &str) -> Option<(String, Value, Form)> {
    if let Some(body) = inner.strip_prefix("<function=") {
        let close = body.find('>')?;
        let name = body[..close].trim().to_owned();
        let mut body = &body[close + 1..];
        if let Some(end) = body.find("</function>") {
            body = &body[..end];
        }
        let mut arguments = Map::new();
        while let Some(start) = body.find("<parameter=") {
            let after = &body[start + "<parameter=".len()..];
            let close = after.find('>')?;
            let key = after[..close].trim().to_owned();
            let value_and_rest = &after[close + 1..];
            let (value, next) = match value_and_rest.find("</parameter>") {
                Some(end) => (
                    &value_and_rest[..end],
                    &value_and_rest[end + "</parameter>".len()..],
                ),
                None => (value_and_rest, ""),
            };
            let value = value.strip_prefix('\n').unwrap_or(value);
            let value = value.strip_suffix('\n').unwrap_or(value);
            arguments.insert(key, Value::String(value.to_owned()));
            body = next;
        }
        if name.is_empty() {
            return None;
        }
        return Some((name, Value::Object(arguments), Form::QwenXml));
    }
    let value: Value = serde_json::from_str(inner).ok()?;
    let name = value.get("name")?.as_str()?.to_owned();
    let arguments = match value.get("arguments") {
        Some(Value::String(raw)) => serde_json::from_str(raw).ok()?,
        Some(object @ Value::Object(_)) => object.clone(),
        None => Value::Object(Map::new()),
        Some(_) => return None,
    };
    Some((name, arguments, Form::HermesJson))
}

/// Converts the string values of the Qwen XML form to the types the schema names, so
/// `limit` arrives as a number. A value that does not convert is left as it is and then
/// fails the check.
pub fn coerce(call: &mut ParsedCall, tools: &[(String, String, Value)]) {
    if call.form != Form::QwenXml {
        return;
    }
    let Some((_, _, schema)) = tools.iter().find(|(name, _, _)| *name == call.name) else {
        return;
    };
    let Some(arguments) = call.arguments.as_object_mut() else {
        return;
    };
    for (key, value) in arguments.iter_mut() {
        let kind = schema
            .pointer(&format!("/properties/{key}/type"))
            .and_then(Value::as_str)
            .unwrap_or("string");
        if kind == "string" {
            continue;
        }
        if let Value::String(raw) = value
            && let Ok(converted) = serde_json::from_str::<Value>(raw.trim())
        {
            *value = converted;
        }
    }
    call.problems = check(&call.name, &call.arguments, tools);
}

/// Why `arguments` do not fit tool `name`'s schema (a small subset of JSON Schema:
/// required, known properties, and the type of each).
#[must_use]
pub fn check(name: &str, arguments: &Value, tools: &[(String, String, Value)]) -> Vec<String> {
    let Some((_, _, schema)) = tools.iter().find(|(tool, _, _)| tool == name) else {
        return vec![format!("no tool named {name:?}")];
    };
    let Some(arguments) = arguments.as_object() else {
        return vec!["arguments are not an object".into()];
    };
    let mut problems = Vec::new();
    for required in schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !arguments.contains_key(required) {
            problems.push(format!("missing {required:?}"));
        }
    }
    let properties = schema.get("properties").and_then(Value::as_object);
    for (key, value) in arguments {
        let Some(property) = properties.and_then(|p| p.get(key)) else {
            problems.push(format!("unknown argument {key:?}"));
            continue;
        };
        let fits = match property.get("type").and_then(Value::as_str) {
            Some("string") => value.as_str().is_some_and(|s| !s.trim().is_empty()),
            Some("integer") => value.is_u64() || value.is_i64(),
            Some("number") => value.is_number(),
            Some("boolean") => value.is_boolean(),
            Some("array") => value.is_array(),
            Some("object") => value.is_object(),
            _ => true,
        };
        if !fits {
            problems.push(format!("{key:?} is not a valid {}", property["type"]));
        }
    }
    problems
}

/// The structural tag that constrains a call to `tool` while leaving text outside calls
/// free (xgrammar's `triggered_tags` with the `qwen_xml_parameter` content format).
#[must_use]
pub fn structural_tag(tools: &[(String, String, Value)]) -> Value {
    let tags: Vec<Value> = tools
        .iter()
        .map(|(name, _, parameters)| {
            json!({
                "type": "tag",
                "begin": format!("<tool_call>\n<function={name}>\n"),
                "content": {"type": "qwen_xml_parameter", "json_schema": parameters},
                // xgrammar's parameter grammar takes no newline after the last
                // `</parameter>`, so the newline that Qwen writes there is part of `end`.
                "end": "\n</function>\n</tool_call>",
            })
        })
        .collect();
    json!({
        "type": "structural_tag",
        "format": {"type": "triggered_tags", "triggers": ["<tool_call>"], "tags": tags},
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Vec<(String, String, Value)> {
        vec![(
            "search_notes".into(),
            "Search".into(),
            json!({
                "type": "object",
                "properties": {"query": {"type": "string"}, "limit": {"type": "integer"}},
                "required": ["query"],
            }),
        )]
    }

    #[test]
    fn parses_the_qwen_form_and_coerces_types() {
        let out = "Let me look.\n<tool_call>\n<function=search_notes>\n<parameter=query>\nsourdough starter\n</parameter>\n<parameter=limit>\n3\n</parameter>\n</function>\n</tool_call>";
        let mut parsed = parse_output(out, &tools());
        assert_eq!(parsed.text, "Let me look.");
        assert_eq!(parsed.calls.len(), 1);
        coerce(&mut parsed.calls[0], &tools());
        let call = &parsed.calls[0];
        assert_eq!(call.form, Form::QwenXml);
        assert_eq!(
            call.arguments,
            json!({"query": "sourdough starter", "limit": 3})
        );
        assert!(call.problems.is_empty(), "{:?}", call.problems);
    }

    #[test]
    fn parses_the_hermes_form_and_think_blocks() {
        let out = "<think>\nhmm\n</think>\n<tool_call>\n{\"name\": \"search_notes\", \"arguments\": {\"query\": \"Lisbon\"}}\n</tool_call>";
        let parsed = parse_output(out, &tools());
        assert_eq!(parsed.text, "");
        assert_eq!(parsed.calls[0].form, Form::HermesJson);
        assert_eq!(parsed.calls[0].problems, Vec::<String>::new());
    }

    #[test]
    fn flags_bad_calls() {
        let out = "<tool_call>\n<function=read_note>\n<parameter=path>\nx\n</parameter>\n</function>\n</tool_call><tool_call>{oops}</tool_call>";
        let parsed = parse_output(out, &tools());
        assert_eq!(
            parsed.calls[0].problems,
            vec!["no tool named \"read_note\""]
        );
        assert_eq!(parsed.unreadable, vec!["{oops}"]);
        let parsed = parse_output(
            "<tool_call>\n<function=search_notes>\n</function>\n</tool_call>",
            &tools(),
        );
        assert_eq!(parsed.calls[0].problems, vec!["missing \"query\""]);
        assert_eq!(parse_output("Just an answer.", &tools()).calls, vec![]);
    }

    #[test]
    fn a_cut_off_call_is_still_read() {
        let out = "<tool_call>\n<function=search_notes>\n<parameter=query>\nbudget";
        let parsed = parse_output(out, &tools());
        assert_eq!(parsed.calls[0].arguments, json!({"query": "budget"}));
    }

    #[test]
    fn rewrites_a_tool_round_trip_into_plain_messages() {
        let request = json!({
            "messages": [
                {"role": "system", "content": "You keep notes."},
                {"role": "user", "content": [{"type": "text", "text": "Find Lisbon"}]},
                {"role": "assistant", "content": null, "tool_calls": [{"id": "c1", "type": "function",
                    "function": {"name": "search_notes", "arguments": "{\"query\":\"Lisbon\"}"}}]},
                {"role": "tool", "tool_call_id": "c1", "content": "Trips/Lisbon.md"},
            ],
            "tools": [{"type": "function", "function": {"name": "search_notes", "description": "Search",
                "parameters": {"type": "object"}}}],
        });
        let messages = to_plain_messages(&request);
        let roles: Vec<&str> = messages
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["system", "user", "assistant", "user"]);
        let system = messages[0]["content"].as_str().unwrap();
        assert!(system.starts_with("# Tools"));
        assert!(system.ends_with("You keep notes."));
        assert!(
            messages[2]["content"]
                .as_str()
                .unwrap()
                .contains("<function=search_notes>")
        );
        assert_eq!(
            messages[3]["content"],
            "<tool_response>\nTrips/Lisbon.md\n</tool_response>"
        );
    }

    #[test]
    fn the_structural_tag_names_each_tool() {
        let tag = structural_tag(&tools());
        assert_eq!(tag["format"]["triggers"], json!(["<tool_call>"]));
        assert_eq!(
            tag["format"]["tags"][0]["begin"],
            "<tool_call>\n<function=search_notes>\n"
        );
    }
}
