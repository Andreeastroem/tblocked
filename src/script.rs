//! `--script <file>`: a timed list of steps for promo recordings (the `promo` branch only).
//!
//! One step per line; `#` starts a comment. The clock starts when the shell first reaches a
//! prompt.
//!
//! ```text
//! speed 55          # ms per typed character (default 55, with a little jitter)
//! wait 1.2          # pause, seconds
//! type git status   # typed into the editor one character at a time
//! enter             # press ↩
//! key esc           # esc | up | down | space | tab | backspace
//! wait_idle         # until the shell is back at a prompt
//! action split_right  # any keymap action (as in --action)
//! exit              # quit
//! ```

use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub enum Step {
    Wait(f64),
    WaitIdle,
    Type(String),
    Enter,
    Key(tb_app::Key),
    Speed(u64),
    Action(tb_app::Action),
    Exit,
}

pub struct Script {
    pub steps: VecDeque<Step>,
    pub chars: VecDeque<char>,
    pub started: bool,
    pub due: Instant,
    pub char_ms: u64,
    pub typed: usize,
}

impl Script {
    pub fn load(path: &std::path::Path) -> Result<Script, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut steps = VecDeque::new();
        for (i, raw) in text.lines().enumerate() {
            let line = raw.trim_start();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
            let bad = |what: &str| format!("{}:{}: {what}", path.display(), i + 1);
            steps.push_back(match cmd {
                "wait" => Step::Wait(rest.trim().parse().map_err(|_| bad("wait needs seconds"))?),
                "wait_idle" => Step::WaitIdle,
                "type" => Step::Type(rest.to_string()),
                "enter" => Step::Enter,
                "key" => Step::Key(match rest.trim() {
                    "esc" => tb_app::Key::Escape,
                    "up" => tb_app::Key::Up,
                    "down" => tb_app::Key::Down,
                    "space" => tb_app::Key::Space,
                    "tab" => tb_app::Key::Tab,
                    "backspace" => tb_app::Key::Backspace,
                    _ => return Err(bad("key: esc|up|down|space|tab|backspace")),
                }),
                "speed" => Step::Speed(rest.trim().parse().map_err(|_| bad("speed needs milliseconds"))?),
                "action" => Step::Action(tb_app::Action::parse(rest.trim()).ok_or_else(|| bad("unknown action"))?),
                "exit" => Step::Exit,
                other => return Err(bad(&format!("unknown step `{other}`"))),
            });
        }
        Ok(Script { steps, chars: VecDeque::new(), started: false, due: Instant::now(), char_ms: 55, typed: 0 })
    }

    /// Next delay between typed characters: the base speed with deterministic jitter.
    pub fn char_delay(&mut self) -> Duration {
        self.typed += 1;
        let j = 60 + (self.typed * 37 % 80) as u64; // 60..140 %
        Duration::from_millis(self.char_ms * j / 100)
    }

    pub fn pending(&self) -> bool {
        !self.steps.is_empty() || !self.chars.is_empty()
    }
}
