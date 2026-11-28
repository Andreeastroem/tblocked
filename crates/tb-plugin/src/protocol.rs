//! Protocol v1: newline-delimited JSON over stdin/stdout, one message per line.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::view::ViewNode;

pub const PROTOCOL: u32 = 1;
/// A stdout line longer than this is dropped and reported.
pub const MAX_LINE: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PaneSize {
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Git {
    pub branch: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct BlockInfo {
    pub command: String,
    pub output: String,
    pub exit: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ThemeInfo {
    pub dark: bool,
}

/// Host → plugin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMsg {
    /// First message. Reply with `hello`.
    Init {
        protocol: u32,
        pane: PaneSize,
        theme: ThemeInfo,
        config: Value,
    },
    Event {
        event: String,
        target: Option<String>,
        #[serde(default)]
        data: Value,
    },
    /// Only sent when the manifest declares `permissions.context = true`.
    Context {
        cwd: Option<String>,
        git: Option<Git>,
    },
    /// Block actions and palette entries: run once.
    Invoke {
        action: String,
        block: Option<BlockInfo>,
        #[serde(default)]
        arg: Option<String>,
    },
    Resize {
        pane: PaneSize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    #[default]
    Pane,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

/// One choice of a two-step palette entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub label: String,
    /// Sent back as `invoke.arg` when picked (default: the label).
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub hint: Option<String>,
}

/// Plugin → host. (`render.view` is validated node by node; see `view::validate`.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginMsg {
    Hello {
        protocol: u32,
    },
    Render {
        view: ViewNode,
        #[serde(default)]
        target: Target,
    },
    Notify {
        text: String,
    },
    /// Needs `permissions.terminal = ["run"]`.
    Run {
        command: String,
    },
    /// Needs `permissions.open_url = true`.
    OpenUrl {
        url: String,
    },
    Log {
        level: Level,
        msg: String,
    },
    /// The answer to `invoke` without `arg` for a palette entry whose label ends in "…".
    Choices {
        items: Vec<Choice>,
    },
}

impl PluginMsg {
    pub fn kind(&self) -> &'static str {
        match self {
            PluginMsg::Hello { .. } => "hello",
            PluginMsg::Render { .. } => "render",
            PluginMsg::Notify { .. } => "notify",
            PluginMsg::Run { .. } => "run",
            PluginMsg::OpenUrl { .. } => "open_url",
            PluginMsg::Log { .. } => "log",
            PluginMsg::Choices { .. } => "choices",
        }
    }
}

/// Parse one stdout line. On failure every problem carries its JSON path and a hint.
pub fn parse_line(line: &str) -> Result<PluginMsg, Vec<crate::view::Problem>> {
    use crate::view::{Problem, validate};
    let value: Value = serde_json::from_str(line).map_err(|e| {
        vec![Problem {
            path: "$".into(),
            error: format!("not valid JSON: {e}"),
            hint: "stdout carries protocol messages only, one JSON object per line; log to stderr".into(),
        }]
    })?;
    let mut problems = vec![];
    if value.get("type").and_then(Value::as_str) == Some("render") {
        match value.get("view") {
            Some(v) => validate(v, "$.view", &mut problems),
            None => problems.push(Problem {
                path: "$.view".into(),
                error: "render needs a \"view\"".into(),
                hint: r#"send {"type":"render","view":{"type":"text","value":"hi"}}"#.into(),
            }),
        }
        if !problems.is_empty() {
            return Err(problems);
        }
    }
    serde_json::from_value::<PluginMsg>(value.clone()).map_err(|e| {
        let msg = e.to_string();
        let path = match crate::view::culprit::<PluginMsg>(&value, &msg) {
            Some(f) => format!("$.{f}"),
            None => "$".into(),
        };
        vec![Problem {
            path,
            error: msg,
            hint: "message types: hello, render, notify, run, open_url, log, choices (see `tb plugin schema`)".into(),
        }]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_each_message() {
        for l in [
            r#"{"type":"hello","protocol":1}"#,
            r#"{"type":"render","view":{"type":"text","value":"x"}}"#,
            r#"{"type":"render","target":"block","view":{"type":"divider"}}"#,
            r#"{"type":"notify","text":"x"}"#,
            r#"{"type":"run","command":"ls"}"#,
            r#"{"type":"open_url","url":"https://x"}"#,
            r#"{"type":"log","level":"info","msg":"m"}"#,
        ] {
            assert!(parse_line(l).is_ok(), "{l}");
        }
    }

    #[test]
    fn errors_have_paths() {
        let e = parse_line(r#"{"type":"render","view":{"type":"stat","label":"a"}}"#).unwrap_err();
        assert_eq!(e[0].path, "$.view.value");
        assert!(e[0].error.contains("value"), "{:?}", e);
        let e = parse_line(r#"{"type":"log","level":"loud","msg":"m"}"#).unwrap_err();
        assert!(e[0].path.contains("level"), "{:?}", e);
        let e = parse_line("hello").unwrap_err();
        assert!(e[0].error.contains("JSON"));
    }

    #[test]
    fn init_serializes_flat() {
        let m = HostMsg::Init {
            protocol: 1,
            pane: PaneSize { cols: 80, rows: 24 },
            theme: ThemeInfo { dark: true },
            config: Value::Null,
        };
        let s = serde_json::to_string(&m).unwrap();
        assert!(s.starts_with(r#"{"type":"init""#), "{s}");
    }
}
