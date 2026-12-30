//! What Claude Code says while it works (`--output-format stream-json`, one
//! JSON object a line), turned into the few things the Agent tab shows.

use serde_json::Value;

/// More lines of a step than this are not kept.
const MOST_LINES: usize = 60;
/// Nor more characters of a line.
const MOST_CHARS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Read,
    Search,
    Edit,
    Command,
    Web,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Plain,
    Added,
    Removed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Done,
    /// It needed a permission nobody gave.
    Refused,
    /// The user was asked, and said no.
    Declined,
    Failed,
}

pub type Line = (Mark, String);

/// Lines added and taken away, and the first of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Diff {
    pub added: usize,
    pub removed: usize,
    pub lines: Vec<Line>,
}

impl Diff {
    fn push(&mut self, mark: Mark, text: &str) {
        match mark {
            Mark::Added => self.added += 1,
            Mark::Removed => self.removed += 1,
            Mark::Plain => {}
        }
        if self.lines.len() < MOST_LINES {
            self.lines.push((mark, tidy(text)));
        }
    }
}

/// One use of a tool.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub id: String,
    pub kind: Kind,
    pub verb: String,
    /// The file, the words looked for or the command.
    pub what: String,
    pub meta: String,
    pub diff: Diff,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// The conversation's id, to go on with it later.
    Session(String),
    Step(Step),
    /// How the step `id` went.
    Outcome { id: String, state: State, meta: String, diff: Option<Diff> },
    /// It begins to write something new.
    Begins,
    /// The next piece of what it writes.
    Writes(String),
    /// Nothing looks over its commands in the mode "auto" here: they are refused.
    NoAuto,
    /// The answer.
    Done { text: String, failed: bool },
}

pub(super) fn tidy(s: &str) -> String {
    s.trim_end_matches('\r').replace('\t', "    ").chars().filter(|c| !c.is_control()).take(MOST_CHARS).collect()
}

pub(super) fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

/// `path` as seen from `folder`, with forward slashes.
pub(super) fn short_path(path: &str, folder: &str) -> String {
    let (path, folder) = (path.replace('\\', "/"), folder.replace('\\', "/"));
    let folder = folder.trim_end_matches('/');
    let inside = path.get(..folder.len()).is_some_and(|start| !folder.is_empty() && start.eq_ignore_ascii_case(folder));
    match path.get(folder.len()..).and_then(|rest| rest.strip_prefix('/')) {
        Some(rest) if inside => rest.to_string(),
        _ => path,
    }
}

/// `old` to `new`, without the lines both begin and end with.
pub(super) fn compare(old: &str, new: &str, out: &mut Diff) {
    let (old, new): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| a == b).count();
    old[start..old.len() - end].iter().for_each(|l| out.push(Mark::Removed, l));
    new[start..new.len() - end].iter().for_each(|l| out.push(Mark::Added, l));
}

pub(super) fn step(call: &Value, folder: &str) -> Step {
    let (name, input) = (str_of(call, "name"), &call["input"]);
    let file = || short_path(str_of(input, "file_path"), folder);
    let first_line = |key: &str| tidy(str_of(input, key).lines().next().unwrap_or_default());
    let mut diff = Diff::default();
    let (kind, verb, what) = match name {
        "Read" => (Kind::Read, "Baca", file()),
        "Grep" | "Glob" | "LS" => (Kind::Search, "Cari", first_line(if name == "LS" { "path" } else { "pattern" })),
        "Edit" => {
            compare(str_of(input, "old_string"), str_of(input, "new_string"), &mut diff);
            (Kind::Edit, "Edit", file())
        }
        "MultiEdit" => {
            for e in input["edits"].as_array().into_iter().flatten() {
                compare(str_of(e, "old_string"), str_of(e, "new_string"), &mut diff);
            }
            (Kind::Edit, "Edit", file())
        }
        "Write" => {
            compare("", str_of(input, "content"), &mut diff);
            (Kind::Edit, "Tulis", file())
        }
        "Bash" | "PowerShell" => (Kind::Command, name, first_line("command")),
        "WebSearch" => (Kind::Web, "Web", first_line("query")),
        "WebFetch" => (Kind::Web, "Web", first_line("url")),
        other => (Kind::Other, other, first_line("description")),
    };
    Step { id: str_of(call, "id").into(), kind, verb: verb.into(), what, meta: String::new(), diff, state: State::Running }
}

/// A tool's answer: plain text, or several pieces of which some are.
fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

pub(super) fn outcome(result: &Value, more: &Value) -> Update {
    let failed = result["is_error"].as_bool().unwrap_or(false);
    let text = text_of(&result["content"]);
    let mut diff = Diff::default();
    let mut meta = String::new();
    if let Some(n) = more["file"]["totalLines"].as_u64() {
        meta = format!("{n} baris");
    } else if let Some(n) = more["numFiles"].as_u64() {
        meta = format!("{n} file");
    } else if let Some(patch) = more["structuredPatch"].as_array().filter(|p| !p.is_empty()) {
        // What really changed: every place, when it was replaced in several.
        for l in patch.iter().filter_map(|h| h["lines"].as_array()).flatten().filter_map(Value::as_str) {
            if let Some(l) = l.strip_prefix('+') {
                diff.push(Mark::Added, l);
            } else if let Some(l) = l.strip_prefix('-') {
                diff.push(Mark::Removed, l);
            }
        }
    } else if failed || more.get("stdout").is_some() {
        let text = text.replace("<tool_use_error>", "").replace("</tool_use_error>", "");
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        // The end of what a command says matters most.
        lines[lines.len().saturating_sub(MOST_LINES)..].iter().for_each(|l| diff.push(Mark::Plain, l));
    }
    Update::Outcome {
        id: str_of(result, "tool_use_id").into(),
        state: if failed { State::Failed } else { State::Done },
        meta,
        diff: (!diff.lines.is_empty()).then_some(diff),
    }
}

/// What it writes, piece by piece. What its helpers write stays with them.
fn piece(v: &Value) -> Option<Update> {
    if !v["parent_tool_use_id"].is_null() {
        return None;
    }
    let e = &v["event"];
    match str_of(e, "type") {
        "content_block_start" if e["content_block"]["type"] == "text" => Some(Update::Begins),
        "content_block_delta" if e["delta"]["type"] == "text_delta" => Some(Update::Writes(str_of(&e["delta"], "text").into())),
        _ => None,
    }
}

/// What one line says. Lines of other kinds, and those that aren't JSON, say nothing.
pub fn read(line: &str, folder: &str) -> Vec<Update> {
    let Ok(v) = serde_json::from_str::<Value>(line) else { return Vec::new() };
    let parts = || v["message"]["content"].as_array().into_iter().flatten();
    match (str_of(&v, "type"), str_of(&v, "subtype")) {
        ("system", "init") => vec![Update::Session(str_of(&v, "session_id").into())],
        ("system", "permission_denied") => vec![Update::Outcome { id: str_of(&v, "tool_use_id").into(), state: State::Refused, meta: String::new(), diff: None }],
        ("system", "informational") if str_of(&v, "tag").starts_with("auto_mode_no") => vec![Update::NoAuto],
        ("stream_event", _) => piece(&v).into_iter().collect(),
        ("assistant", _) => parts().filter(|p| p["type"] == "tool_use").map(|p| Update::Step(step(p, folder))).collect(),
        ("user", _) => parts().filter(|p| p["type"] == "tool_result").map(|p| outcome(p, &v["tool_use_result"])).collect(),
        ("result", how) => {
            let failed = v["is_error"].as_bool().unwrap_or(false) || how != "success";
            vec![Update::Done { text: str_of(&v, "result").trim().to_string(), failed }]
        }
        _ => Vec::new(),
    }
}

/// Puts an update into the list of steps; whether it changed anything.
pub fn apply(steps: &mut Vec<Step>, u: Update) -> bool {
    match u {
        Update::Step(s) => {
            steps.push(s);
            true
        }
        Update::Outcome { id, state, meta, diff } => {
            let Some(s) = steps.iter_mut().rev().find(|s| s.id == id) else { return false };
            // The refusal comes first, then an answer that calls it an error.
            if !matches!(s.state, State::Refused | State::Declined) {
                s.state = state;
            }
            if !meta.is_empty() {
                s.meta = meta;
            }
            if let Some(d) = diff {
                s.diff = d;
            }
            true
        }
        Update::Session(_) | Update::Begins | Update::Writes(_) | Update::NoAuto | Update::Done { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recorded from Claude Code 2.1.358, cut down to what matters here.
    const TALK: &str = include_str!("talk.jsonl");

    fn told() -> (Vec<Step>, Vec<Update>) {
        let (mut steps, mut rest) = (Vec::new(), Vec::new());
        for u in TALK.lines().flat_map(|l| read(l, "/tmp/cc/proj")) {
            if !apply(&mut steps, u.clone()) {
                rest.push(u);
            }
        }
        (steps, rest)
    }

    #[test]
    fn a_real_conversation_becomes_steps() {
        let (steps, rest) = told();
        let short: Vec<_> = steps.iter().map(|s| (s.verb.as_str(), s.what.as_str(), s.state)).collect();
        assert_eq!(short, [
            ("Baca", "a.rs", State::Done),
            ("Cari", "slim", State::Failed),
            ("Edit", "a.rs", State::Done),
            ("Bash", "echo one; echo two; ls", State::Done),
            ("Bash", "touch zz && python3 -c \"print(1)\"", State::Refused),
            ("Tulis", "new.txt", State::Done),
        ]);
        assert_eq!(steps[0].meta, "6 baris");
        assert_eq!((steps[2].diff.added, steps[2].diff.removed), (2, 1));
        assert_eq!(steps[2].diff.lines[0], (Mark::Removed, "    if slim { return; }".into()));
        assert_eq!(steps[3].diff.lines.iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["one", "two", "a.rs"]);
        assert_eq!((steps[5].diff.added, steps[5].diff.removed), (2, 0));
        assert!(matches!(&rest[0], Update::Session(s) if s.len() == 36));
        assert_eq!(rest[1], Update::Done { text: "Sudah beres.\nPil digambar ulang.".into(), failed: false });
        assert_eq!(rest.len(), 2);
    }

    #[test]
    fn a_step_shows_its_change_before_it_is_answered() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"Edit","input":{"file_path":"D:\\Kerja\\App\\src\\a.rs","old_string":"a\nb\nc","new_string":"a\nx\ny\nc"}}]}}"#;
        let got = read(line, r"d:\kerja\app\");
        let Update::Step(s) = &got[0] else { panic!("{got:?}") };
        assert_eq!((s.what.as_str(), s.state), ("src/a.rs", State::Running));
        assert_eq!(s.diff.lines, [(Mark::Removed, "b".into()), (Mark::Added, "x".into()), (Mark::Added, "y".into())]);
    }

    #[test]
    fn words_come_piece_by_piece_but_not_a_helpers() {
        // As Claude Code 2.1.357 writes them.
        let start = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}},"parent_tool_use_id":null}"#;
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"beres.\n"}},"parent_tool_use_id":null}"#;
        assert_eq!(read(start, ""), [Update::Begins]);
        assert_eq!(read(delta, ""), [Update::Writes("beres.\n".into())]);
        assert!(read(&delta.replace("null", "\"toolu_1\""), "").is_empty());
        let tool = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{"}},"parent_tool_use_id":null}"#;
        assert!(read(tool, "").is_empty());
    }

    #[test]
    fn paths_elsewhere_stay_whole() {
        assert_eq!(short_path(r"D:\Appendix\a.rs", r"D:\App"), "D:/Appendix/a.rs");
        assert_eq!(short_path("a.rs", ""), "a.rs");
        assert_eq!(short_path("ü/a.rs", "a"), "ü/a.rs");
    }

    #[test]
    fn long_outputs_keep_their_end_and_nonsense_says_nothing() {
        let all: String = (0..500).map(|i| format!("{i}\\n")).collect();
        let line = format!(r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t","content":"{all}"}}]}},"tool_use_result":{{"stdout":""}}}}"#);
        let got = read(&line, "");
        let Update::Outcome { diff: Some(d), .. } = &got[0] else { panic!("{got:?}") };
        assert_eq!((d.lines.len(), d.lines.last().unwrap().1.as_str()), (MOST_LINES, "499"));
        for odd in ["", "warning: x", "[]", "{}", r#"{"type":"user","message":{"content":"hi"}}"#] {
            assert!(read(odd, "").is_empty(), "{odd}");
        }
    }
}
