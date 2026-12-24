//! Whose agent works, and with which model: Claude Code's own, and those the
//! user's Antigravity account offers.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use super::agy::{self, Model};
use super::run::{self, News};
use crate::events::{AppEvent, EventSender};
use crate::net;
use crate::ui::brand::Brand;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Claude,
    Agy,
}

impl Engine {
    /// The program, for when something is wrong with it.
    pub fn program(self) -> &'static str {
        match self {
            Engine::Claude => "Claude Code",
            Engine::Agy => "Antigravity",
        }
    }

    /// Who is talked to.
    pub fn name(self) -> &'static str {
        match self {
            Engine::Claude => "Claude",
            Engine::Agy => "Gemini",
        }
    }

    pub fn brand(self) -> Brand {
        match self {
            Engine::Claude => Brand::Claude,
            Engine::Agy => Brand::Gemini,
        }
    }
}

/// How hard it thinks, by the names both use, and a word about each.
const EFFORTS: [(&str, &str); 4] = [("Low", "paling cepat"), ("Medium", "seimbang"), ("High", "lebih teliti"), ("XHigh", "paling teliti")];
/// (what `--model` gets, its name)
const CLAUDE: [(&str, &str); 4] = [("opus", "Claude Opus"), ("sonnet", "Claude Sonnet"), ("haiku", "Claude Haiku"), ("fable", "Claude Fable")];
/// What Claude Code itself is set to.
const OWN: &str = "Bawaan";

/// A model with one effort, as it is run.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub engine: Engine,
    pub model: String,
    /// Empty when the model's own, or part of its name.
    pub effort: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    pub name: String,
    pub about: &'static str,
    pub pick: Pick,
}

/// A row of the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Title(String),
    Note(String),
    /// With one level there is nothing more to pick.
    Model { name: String, levels: Vec<Level> },
    /// Claude with a team; the levels are who can lead.
    Team { about: String, levels: Vec<Level> },
}

/// The row for a team of `members`, led by `lead`.
pub fn team(lead: &str, members: usize) -> Line {
    let level = |id: &str, name: &str, about| Level { name: name.into(), about, pick: Pick { engine: Engine::Claude, model: id.into(), effort: String::new() } };
    let name = if lead == "sonnet" { "Sonnet" } else { "Opus" };
    Line::Team { about: format!("{name} + {members} agent"), levels: vec![level("opus", "Claude Opus", "teliti"), level("sonnet", "Claude Sonnet", "cepat")] }
}

fn about(effort: &str) -> &'static str {
    EFFORTS.iter().find(|e| e.0 == effort).map_or("", |e| e.1)
}

/// The list: what Antigravity offers (`offered`, `None` when it isn't on this
/// PC; `note` says why it is empty or how much is left), then Claude Code's.
/// In a conversation `only` its own: another program doesn't know it.
pub fn lines(offered: Option<&[Model]>, note: &str, only: Option<Engine>) -> Vec<Line> {
    let mut out = Vec::new();
    if let Some(offered) = offered.filter(|_| only != Some(Engine::Claude)) {
        // Whoever picks one should know where the files go.
        out.push(Line::Title("Antigravity · file dikirim ke Google".into()));
        let mut names: Vec<&str> = offered.iter().map(|m| m.name.as_str()).collect();
        let mut seen = std::collections::HashSet::new();
        names.retain(|n| seen.insert(*n));
        for name in names {
            let level = |m: &Model| Level { name: m.effort.clone(), about: about(&m.effort), pick: Pick { engine: Engine::Agy, model: m.id.clone(), effort: String::new() } };
            let mut levels: Vec<Level> = offered.iter().filter(|m| m.name == name).map(level).collect();
            levels.sort_by_key(|l| EFFORTS.iter().position(|e| e.0 == l.name).unwrap_or(EFFORTS.len()));
            out.push(Line::Model { name: name.into(), levels });
        }
        if !note.is_empty() {
            out.push(Line::Note(note.into()));
        }
    }
    if only != Some(Engine::Agy) {
        out.push(Line::Title("Claude Code".into()));
        let pick = |model: &str, effort: &str| Pick { engine: Engine::Claude, model: model.into(), effort: effort.to_lowercase() };
        for (id, name) in CLAUDE {
            out.push(Line::Model { name: name.into(), levels: EFFORTS.iter().map(|(e, about)| Level { name: (*e).into(), about, pick: pick(id, e) }).collect() });
        }
        out.push(Line::Model { name: OWN.into(), levels: vec![Level { name: String::new(), about: "ikut setelan Claude", pick: pick("", "") }] });
    }
    out
}

/// The name and the effort of `pick`, as they stand on the button.
pub fn named(pick: &Pick, offered: &[Model]) -> (String, String) {
    match pick.engine {
        Engine::Agy => offered.iter().find(|m| m.id == pick.model).map_or_else(|| (pick.model.clone(), String::new()), |m| (m.name.clone(), m.effort.clone())),
        Engine::Claude => (
            CLAUDE.iter().find(|m| m.0 == pick.model).map_or(OWN, |m| m.1).into(),
            EFFORTS.iter().find(|e| e.0.eq_ignore_ascii_case(&pick.effort)).map_or("", |e| e.0).into(),
        ),
    }
}

/// What `agy <what>` prints, if it answers in time.
fn asked(what: &str) -> Result<String, String> {
    const PATIENCE: Duration = Duration::from_secs(25);
    let program = run::program(Engine::Agy).ok_or("Antigravity belum terpasang")?;
    let says = |e: &dyn std::fmt::Display| format!("agy nggak bisa dijalankan: {e}");
    let mut child = Command::new(program)
        .arg(what)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .map_err(|e| says(&e))?;
    let out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut said = Vec::new();
        if let Some(o) = out {
            let _ = o.take(100_000).read_to_end(&mut said);
        }
        String::from_utf8_lossy(&said).into_owned()
    });
    let since = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(how)) if how.success() => return Ok(reader.join().unwrap_or_default()),
            Ok(Some(_)) => return Err("Cek login dengan menjalankan \"agy\" di terminal".into()),
            Ok(None) if since.elapsed() < PATIENCE => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let _ = child.kill();
                return Err("Antigravity nggak menjawab".into());
            }
            Err(e) => return Err(says(&e)),
        }
    }
}

/// Asks Antigravity what the account offers and how much of it is left;
/// `News::Models` tells.
pub fn ask(tx: EventSender) {
    net::spawn("agy-models", move || {
        let usage = std::thread::spawn(|| asked("usage").ok().as_deref().and_then(agy::left));
        let models = asked("models").map(|said| agy::models(&said));
        tx.send(AppEvent::Agent(News::Models { models, left: usage.join().ok().flatten() }));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered() -> Vec<Model> {
        agy::models("g-h-high\tGemini Hydrogen (High)\ng-h-xhigh\tGemini Hydrogen (XHigh)\ng-h-low\tGemini Hydrogen (Low)\ng-n-medium\tGemini Neon (Medium)")
    }

    fn names(l: &[Line]) -> Vec<String> {
        l.iter()
            .map(|l| match l {
                Line::Title(t) => format!("[{}]", t.split(' ').next().unwrap()),
                Line::Note(n) => format!("({n})"),
                Line::Team { about, .. } => about.clone(),
                Line::Model { name, levels } => format!("{name} {}", levels.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join("/")),
            })
            .collect()
    }

    #[test]
    fn a_model_is_one_row_with_its_efforts_in_order() {
        let all = names(&lines(Some(&offered()), "Sisa 99%", None));
        assert_eq!(all[..5], ["[Antigravity]", "Gemini Hydrogen Low/High/XHigh", "Gemini Neon Medium", "(Sisa 99%)", "[Claude]"]);
        assert_eq!(all[5], "Claude Opus Low/Medium/High/XHigh");
        assert_eq!(all.last().unwrap(), "Bawaan ");
    }

    #[test]
    fn a_conversation_only_offers_its_own_and_a_pc_without_agy_none_of_it() {
        assert_eq!(names(&lines(Some(&offered()), "", Some(Engine::Agy))).len(), 3);
        assert_eq!(names(&lines(Some(&offered()), "", Some(Engine::Claude)))[0], "[Claude]");
        assert_eq!(names(&lines(None, "", None))[0], "[Claude]");
        assert_eq!(names(&lines(Some(&[]), "Memuat…", None))[..2], ["[Antigravity]", "(Memuat…)"]);
    }

    #[test]
    #[ignore = "asks the Antigravity account of this PC what it offers"]
    fn live_offer() {
        let (tx, rx) = EventSender::new(Default::default());
        ask(tx);
        println!("{:?}", rx.recv_timeout(Duration::from_secs(40)).unwrap());
    }

    #[test]
    fn the_button_says_what_is_picked() {
        let of = |engine, model: &str, effort: &str| named(&Pick { engine, model: model.into(), effort: effort.into() }, &offered());
        assert_eq!(of(Engine::Agy, "g-h-low", ""), ("Gemini Hydrogen".into(), "Low".into()));
        assert_eq!(of(Engine::Agy, "gone", ""), ("gone".into(), String::new()));
        assert_eq!(of(Engine::Claude, "opus", "xhigh"), ("Claude Opus".into(), "XHigh".into()));
        assert_eq!(of(Engine::Claude, "sonnet", ""), ("Claude Sonnet".into(), String::new()));
        assert_eq!(of(Engine::Claude, "", ""), ("Bawaan".into(), String::new()));
    }
}
