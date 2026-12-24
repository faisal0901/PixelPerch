//! Google's Antigravity CLI (`agy`): what it says while it works
//! (`--output-format stream-json`, one JSON object a line), turned into the
//! same updates as Claude Code's, and the models it offers.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::stream::{Diff, Kind, Mark, State, Step, Update, short_path, str_of, tidy};

/// It can't ask anybody whether a command may run. Without this rule a command
/// ends the whole turn with no answer; with it, it goes on without.
pub const SETTINGS: &str = r#"{"permissions":{"deny":["command(*)"]}}"#;

/// A model as `agy models` lists it: one line for each effort.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Model {
    /// What `--model` gets.
    pub id: String,
    pub name: String,
    pub effort: String,
}

/// "gemini-4-hydrogen-low<tab>Gemini Hydrogen (Low)".
pub fn models(said: &str) -> Vec<Model> {
    said.lines()
        .filter_map(|l| {
            let (id, name) = l.split_once('\t')?;
            let (id, name) = (id.trim(), name.trim());
            // Only ever an id: it goes on a command line.
            let fit = !id.is_empty() && !id.starts_with('-') && id.chars().all(|c| c.is_ascii_alphanumeric() || "-._".contains(c));
            let (name, effort) = name.strip_suffix(')').and_then(|n| n.rsplit_once(" (")).unwrap_or((name, ""));
            (fit && !name.is_empty()).then(|| Model { id: id.into(), name: name.into(), effort: effort.into() })
        })
        .collect()
}

/// What `agy usage` says is left ("99%"), of the tightest limit.
pub fn left(said: &str) -> Option<String> {
    said.lines()
        .flat_map(|l| l.split('\t'))
        .filter_map(|p| p.trim().strip_suffix('%')?.parse::<f32>().ok())
        .min_by(f32::total_cmp)
        .map(|p| format!("{p}%"))
}

/// The task as it goes in, one line of JSON.
pub fn input(prompt: &str) -> String {
    format!("{}\n", serde_json::json!({"event": "user", "message": {"content": prompt}}))
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or_default()
}

fn step(name: &str, p: &Value, id: String, folder: &str) -> Step {
    let any = |keys: &[&str]| keys.iter().map(|k| str_of(p, k)).find(|v| !v.is_empty()).unwrap_or_default().to_string();
    let file = || short_path(&any(&["Path", "AbsolutePath", "TargetFile", "DirectoryPath", "SearchPath", "SearchDirectory"]), folder);
    let words = |keys: &[&str]| tidy(first_line(&any(keys)));
    let (kind, verb, what) = match name {
        "read_file" | "view_file" => (Kind::Read, "Baca", file()),
        "edit_file" | "replace_file_content" | "multi_replace_file_content" | "sed_file" | "notebook_edit" => (Kind::Edit, "Edit", file()),
        "write_file" | "write_to_file" => (Kind::Edit, "Tulis", file()),
        "list_dir" => (Kind::Search, "Lihat", file()),
        "grep_search" | "find_by_name" => (Kind::Search, "Cari", words(&["Query", "Pattern"])),
        "run_command" => (Kind::Command, "Perintah", words(&["CommandLine"])),
        "search_web" => (Kind::Web, "Web", words(&["query", "Query"])),
        "read_url_content" | "read_browser_page" | "open_browser_url" => (Kind::Web, "Web", words(&["Url", "url"])),
        other => (Kind::Other, other, String::new()),
    };
    Step { id, kind, verb: verb.into(), what, meta: String::new(), diff: Diff::default(), state: State::Running }
}

/// Reads one run, line by line.
#[derive(Default)]
pub struct Reader {
    /// The step whose words are coming.
    speaking: Option<u64>,
    begun: BTreeSet<u64>,
}

impl Reader {
    /// What one line says. Lines of other kinds, and those that aren't JSON, say nothing.
    pub fn read(&mut self, line: &str, folder: &str) -> Vec<Update> {
        let Ok(v) = serde_json::from_str::<Value>(line) else { return Vec::new() };
        match str_of(&v, "event") {
            "init" => vec![Update::Session(str_of(&v, "conversation_id").into())],
            "step_update" => self.step_update(&v["step_update"], folder),
            "result" => vec![result(&v["result"])],
            _ => Vec::new(),
        }
    }

    fn step_update(&mut self, s: &Value, folder: &str) -> Vec<Update> {
        let Some(n) = s["step_index"].as_u64() else { return Vec::new() };
        match str_of(s, "step_type") {
            "agent_response" => {
                let words = str_of(s, "text_delta");
                if words.is_empty() {
                    return Vec::new();
                }
                let more = Update::Writes(words.into());
                if self.speaking.replace(n) == Some(n) { vec![more] } else { vec![Update::Begins, more] }
            }
            "tool" => {
                let (info, id) = (&s["tool_info"], format!("agy-{n}"));
                let mut out = Vec::new();
                if self.begun.insert(n) {
                    out.push(Update::Step(step(str_of(s, "tool_name"), &info["parameters"], id.clone(), folder)));
                }
                let why = str_of(&info["error"], "message");
                let state = match str_of(s, "state") {
                    "DONE" => State::Done,
                    "ERROR" if why.to_lowercase().contains("permission") => State::Refused,
                    "ERROR" => State::Failed,
                    _ => return out,
                };
                // "8 lines, 104 bytes"
                let lines = str_of(info, "output").split_once(" lines").and_then(|(n, _)| n.parse::<u64>().ok());
                let mut diff = Diff::default();
                if state == State::Failed {
                    diff.lines.push((Mark::Plain, tidy(first_line(why))));
                }
                out.push(Update::Outcome { id, state, meta: lines.map(|n| format!("{n} baris")).unwrap_or_default(), diff: (!diff.lines.is_empty()).then_some(diff) });
                out
            }
            _ => Vec::new(),
        }
    }
}

fn result(r: &Value) -> Update {
    let text = str_of(r, "response").trim();
    if str_of(r, "status") != "SUCCESS" {
        let why = str_of(r, "error").trim();
        return Update::Done { text: if why.is_empty() { "Antigravity berhenti tanpa jawaban." } else { why }.into(), failed: true };
    }
    // It calls it a success when it gave up over a permission.
    if text.is_empty() && r["denied_actions"].as_array().is_some_and(|d| !d.is_empty()) {
        return Update::Done { text: "Antigravity berhenti karena butuh izin yang belum bisa diberikan di sini.".into(), failed: true };
    }
    Update::Done { text: text.into(), failed: false }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::stream::apply;

    /// Recorded from Antigravity CLI 1.6.3, cut down to what matters here.
    const TALK: &str = include_str!("agy.jsonl");

    fn told(lines: &str, folder: &str) -> (Vec<Step>, Vec<Update>) {
        let (mut reader, mut steps, mut rest) = (Reader::default(), Vec::new(), Vec::new());
        for u in lines.lines().flat_map(|l| reader.read(l, folder)) {
            if !apply(&mut steps, u.clone()) {
                rest.push(u);
            }
        }
        (steps, rest)
    }

    #[test]
    fn a_real_conversation_becomes_steps_and_words() {
        let (steps, rest) = told(TALK, r"C:\work\proj");
        let short: Vec<_> = steps.iter().map(|s| (s.verb.as_str(), s.what.as_str(), s.meta.as_str(), s.state)).collect();
        assert_eq!(short, [
            ("Baca", "src/a.rs", "8 baris", State::Done),
            ("Perintah", "git --version", "", State::Refused),
            ("Edit", "src/a.rs", "", State::Done),
            ("Tulis", "notes.txt", "", State::Done),
        ]);
        assert_eq!(rest[0], Update::Session("507642bd-b794-44ea-b761-473adf6dc1d1".into()));
        assert_eq!(rest.iter().filter(|u| **u == Update::Begins).count(), 1);
        let words: String = rest.iter().filter_map(|u| if let Update::Writes(w) = u { Some(w.as_str()) } else { None }).collect();
        let Some(Update::Done { text, failed: false }) = rest.last() else { panic!("{rest:?}") };
        assert_eq!(words.trim(), text);
    }

    #[test]
    fn an_end_without_an_answer_says_why() {
        let end = |r: &str| Reader::default().read(&format!(r#"{{"event":"result","result":{r}}}"#), "").remove(0);
        assert_eq!(end(r#"{"status":"ERROR","response":"","error":"No quota."}"#), Update::Done { text: "No quota.".into(), failed: true });
        assert!(matches!(end(r#"{"status":"SUCCESS","response":"","denied_actions":[{"action":"command"}]}"#), Update::Done { failed: true, .. }));
        assert_eq!(end(r#"{"status":"SUCCESS","response":"ok\n","denied_actions":[{"action":"command"}]}"#), Update::Done { text: "ok".into(), failed: false });
        for odd in ["", "warning", "[]", "{}", r#"{"event":"step_update","step_update":{}}"#] {
            assert!(Reader::default().read(odd, "").is_empty(), "{odd}");
        }
    }

    #[test]
    fn its_models_are_read_with_their_efforts() {
        let all = models("Fetching…\ngemini-4-hydrogen-low\tGemini Hydrogen (Low)\nplain-1.5\tPlain\n--evil\tEvil (Low)\na b\tSpace (Low)\n");
        let short: Vec<_> = all.iter().map(|m| (m.id.as_str(), m.name.as_str(), m.effort.as_str())).collect();
        assert_eq!(short, [("gemini-4-hydrogen-low", "Gemini Hydrogen", "Low"), ("plain-1.5", "Plain", "")]);
        assert_eq!(left("Gemini Models\tWeekly Limit Remaining\t99%\t2026-12-31T19:10:08Z\nGemini Models\tFive Hour\t42.5%\tx"), Some("42.5%".into()));
        assert_eq!(left("nothing"), None);
    }

    #[test]
    fn a_task_is_one_line_whatever_is_in_it() {
        let line = input("satu\n\"dua\" \\ tiga");
        assert_eq!(line.matches('\n').count(), 1);
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["message"]["content"], "satu\n\"dua\" \\ tiga");
    }
}
