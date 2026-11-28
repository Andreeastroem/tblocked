//! View nodes: what a plugin (or a built-in widget) asks the host to draw.
//! Tones only, never raw colours, so every plugin matches every theme.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Dim,
    Accent,
    Accent2,
    Ok,
    Warn,
    Err,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Size {
    Small,
    Normal,
    Large,
}

/// A table cell: a plain string or `{text, tone}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Cell {
    Plain(String),
    Toned { text: String, tone: Option<Tone> },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Series {
    pub name: String,
    pub values: Vec<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Item {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ViewNode {
    Col {
        children: Vec<ViewNode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<u16>,
    },
    Row {
        children: Vec<ViewNode>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<u16>,
    },
    Text {
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<Tone>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<Size>,
    },
    Stat {
        label: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<Tone>,
    },
    Bar {
        value: f64,
        max: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<Tone>,
    },
    Sparkline {
        series: Vec<Series>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<String>,
        /// Seconds between samples, for the hover time ("12s ago").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<f64>,
        /// Optional x labels (one per sample) that replace the "12s ago" text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<Cell>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        actions: Option<Vec<Action>>,
    },
    List {
        items: Vec<Item>,
    },
    Badge {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<Tone>,
    },
    Button {
        id: String,
        label: String,
    },
    Divider {},
}

impl ViewNode {
    pub fn children(&self) -> &[ViewNode] {
        match self {
            ViewNode::Col { children, .. } | ViewNode::Row { children, .. } => children,
            _ => &[],
        }
    }

    /// One line that says what the view shows, for a pane collapsed to its header: the first
    /// stat (`CPU 24%`), else the first line of text (a table gives its first row).
    pub fn summary(&self) -> String {
        fn stat(n: &ViewNode) -> Option<String> {
            match n {
                ViewNode::Stat { label, value, unit, .. } => Some(format!("{label} {value}{}", unit.as_deref().unwrap_or(""))),
                ViewNode::Col { children, .. } | ViewNode::Row { children, .. } => children.iter().find_map(stat),
                _ => None,
            }
        }
        if let Some(s) = stat(self) {
            return s;
        }
        let text = self.text();
        let mut lines = text.lines().filter(|l| !l.trim().is_empty());
        let first = lines.next().unwrap_or("");
        // A table's first line is its column names: the first row says more.
        if matches!(self, ViewNode::Table { .. }) { lines.next().unwrap_or(first) } else { first }.trim().to_string()
    }

    /// Visible text of the whole tree, one line per leaf (⌘F in widget panes).
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.collect_text(&mut out);
        out
    }

    fn collect_text(&self, out: &mut String) {
        let mut line = |s: String| {
            out.push_str(&s);
            out.push('\n');
        };
        match self {
            ViewNode::Col { children, .. } | ViewNode::Row { children, .. } => {
                for c in children {
                    c.collect_text(out);
                }
            }
            ViewNode::Text { value, .. } => line(value.clone()),
            ViewNode::Stat { label, value, unit, .. } => {
                line(format!("{label} {value}{}", unit.as_deref().unwrap_or("")))
            }
            ViewNode::Bar { value, max, label, .. } => {
                line(format!("{} {value}/{max}", label.as_deref().unwrap_or("")))
            }
            ViewNode::Sparkline { series, .. } => {
                for s in series {
                    line(s.name.clone());
                }
            }
            ViewNode::Table { columns, rows, .. } => {
                line(columns.join(" "));
                for r in rows {
                    let cells: Vec<&str> = r
                        .iter()
                        .map(|c| match c {
                            Cell::Plain(t) => t.as_str(),
                            Cell::Toned { text, .. } => text.as_str(),
                        })
                        .collect();
                    line(cells.join(" "));
                }
            }
            ViewNode::List { items } => {
                for i in items {
                    line(format!(
                        "{} {} {}",
                        i.title,
                        i.subtitle.as_deref().unwrap_or(""),
                        i.badge.as_deref().unwrap_or("")
                    ));
                }
            }
            ViewNode::Badge { text, .. } => line(text.clone()),
            ViewNode::Button { label, .. } => line(label.clone()),
            ViewNode::Divider {} => {}
        }
    }
}

/// One validation problem, with the exact JSON path (`$.view.children[2].series`) and a hint.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Problem {
    pub path: String,
    pub error: String,
    pub hint: String,
}

const KNOWN: &[&str] = &[
    "col", "row", "text", "stat", "bar", "sparkline", "table", "list", "badge", "button", "divider",
];

/// Validate a view given as JSON, reporting every problem with its path. serde alone loses
/// the path inside internally tagged enums, so each node is checked on its own.
pub fn validate(value: &Value, path: &str, out: &mut Vec<Problem>) {
    let Some(obj) = value.as_object() else {
        out.push(Problem {
            path: path.into(),
            error: "a view node must be an object".into(),
            hint: r#"use {"type":"text","value":"hi"}"#.into(),
        });
        return;
    };
    let Some(ty) = obj.get("type").and_then(Value::as_str) else {
        out.push(Problem {
            path: format!("{path}.type"),
            error: "missing \"type\"".into(),
            hint: format!("set \"type\" to one of: {}", KNOWN.join(", ")),
        });
        return;
    };
    if !KNOWN.contains(&ty) {
        out.push(Problem {
            path: format!("{path}.type"),
            error: format!("unknown node type \"{ty}\""),
            hint: format!("use one of: {}", KNOWN.join(", ")),
        });
        return;
    }
    let mut shallow = value.clone();
    if matches!(ty, "col" | "row") {
        match obj.get("children") {
            Some(Value::Array(kids)) => {
                for (i, k) in kids.iter().enumerate() {
                    validate(k, &format!("{path}.children[{i}]"), out);
                }
                shallow["children"] = Value::Array(vec![]);
            }
            _ => {
                out.push(Problem {
                    path: format!("{path}.children"),
                    error: "\"children\" must be an array of view nodes".into(),
                    hint: "add \"children\": [ … ]".into(),
                });
                return;
            }
        }
    }
    if let Err(e) = serde_json::from_value::<ViewNode>(shallow.clone()) {
        let msg = e.to_string();
        let msg = msg.split(" at line ").next().unwrap_or(&msg).to_string();
        let field = culprit::<ViewNode>(&shallow, &msg);
        let at = match field {
            Some(f) => format!("{path}.{f}"),
            None => path.to_string(),
        };
        out.push(Problem {
            path: at,
            error: msg,
            hint: format!("see `tblocked plugin schema` for the \"{ty}\" node"),
        });
    }
}

/// serde loses the path inside internally tagged enums, so find the bad field: an unknown
/// field is named in the message; otherwise the first key whose removal turns the error into
/// "missing field" (or into success) is the one with the bad value.
pub(crate) fn culprit<T: serde::de::DeserializeOwned>(node: &Value, msg: &str) -> Option<String> {
    if let Some(rest) = msg.strip_prefix("unknown field `").or_else(|| msg.strip_prefix("missing field `")) {
        return rest.split('`').next().map(String::from);
    }
    let obj = node.as_object()?;
    for k in obj.keys().filter(|k| *k != "type") {
        let mut probe = node.clone();
        probe.as_object_mut()?.remove(k);
        match serde_json::from_value::<T>(probe) {
            Ok(_) => return Some(k.clone()),
            Err(e) if e.to_string().starts_with(&format!("missing field `{k}`")) => {
                return Some(k.clone());
            }
            Err(_) => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roundtrip_and_text() {
        let v: ViewNode = serde_json::from_value(json!({
            "type":"col","children":[
                {"type":"text","value":"hi","tone":"ok"},
                {"type":"table","columns":["a"],"rows":[["x",{"text":"y","tone":"err"}]]},
                {"type":"divider"}
            ]})).unwrap();
        assert!(v.text().contains("hi"));
        assert!(v.text().contains("x y"));
    }

    #[test]
    fn nested_error_has_exact_path() {
        let v = json!({"type":"col","children":[
            {"type":"text","value":"ok"},
            {"type":"row","children":[{"type":"bar","value":1}]}]});
        let mut p = vec![];
        validate(&v, "$.view", &mut p);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].path, "$.view.children[1].children[0].max");
        assert!(p[0].error.contains("max"), "{}", p[0].error);
    }

    #[test]
    fn raw_colours_are_rejected() {
        let v = json!({"type":"text","value":"x","tone":"#ff0000"});
        let mut p = vec![];
        validate(&v, "$.view", &mut p);
        assert_eq!(p[0].path, "$.view.tone");
    }

    #[test]
    fn unknown_type_lists_known() {
        let mut p = vec![];
        validate(&json!({"type":"chart"}), "$.view", &mut p);
        assert!(p[0].hint.contains("sparkline"));
    }
}
