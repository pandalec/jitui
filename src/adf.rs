use serde_json::Value;

// Renders a Jira ADF node tree into plain text: nested content is
// flattened in order, paragraphs and headings end with a newline.
fn node_to_text(node: &Value, out: &mut String) {
    let node_type = node.get("type").and_then(Value::as_str).unwrap_or("");
    match node_type {
        "text" => {
            if let Some(text) = node.get("text").and_then(Value::as_str) {
                out.push_str(text);
            }
        }
        "hardBreak" => out.push('\n'),
        _ => {
            if let Some(content) = node.get("content").and_then(Value::as_array) {
                for child in content {
                    node_to_text(child, out);
                }
            }
            if matches!(node_type, "paragraph" | "heading") {
                out.push('\n');
            }
        }
    }
}

pub fn to_plain_text(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    match value {
        // Legacy plain-text or wiki descriptions come through as is.
        Value::String(text) => normalize(text),
        Value::Object(_) => {
            let mut out = String::new();
            node_to_text(value, &mut out);
            normalize(&out)
        }
        _ => String::new(),
    }
}

fn normalize(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(text.len());
    let mut blank = false;
    for line in text.split('\n') {
        if line.trim().is_empty() {
            if !blank {
                out.push('\n');
            }
            blank = true;
        } else {
            out.push_str(line);
            out.push('\n');
            blank = false;
        }
    }
    out.trim_matches('\n').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn renders_nested_paragraphs_and_headings() {
        let adf = json!({
            "type": "doc",
            "content": [
                {"type": "heading", "attrs": {"level": 1}, "content": [
                    {"type": "text", "text": "Overview"}
                ]},
                {"type": "paragraph", "content": [
                    {"type": "text", "text": "First"},
                    {"type": "hardBreak"},
                    {"type": "text", "text": "Second"}
                ]},
                {"type": "paragraph", "content": [
                    {"type": "text", "text": "Third"}
                ]}
            ]
        });
        assert_eq!(to_plain_text(Some(&adf)), "Overview\nFirst\nSecond\nThird");

        // Trailing paragraph newlines are trimmed for display.
        let single = json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Only"}]}
        ]});
        assert_eq!(to_plain_text(Some(&single)), "Only");
    }

    #[test]
    fn passes_plain_strings_through() {
        assert_eq!(to_plain_text(Some(&json!("a\nb"))), "a\nb");
    }

    #[test]
    fn empty_and_missing_descriptions_are_empty() {
        assert_eq!(to_plain_text(None), "");
        assert_eq!(to_plain_text(Some(&json!(null))), "");
    }

    #[test]
    fn collapses_runs_of_blank_lines() {
        let adf = json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "a"}]},
            {"type": "paragraph"},
            {"type": "paragraph"},
            {"type": "paragraph", "content": [{"type": "text", "text": "b"}]}
        ]});
        assert_eq!(to_plain_text(Some(&adf)), "a\n\nb");
    }
}
