//! Agents: the subagents the model can hand a task to in the open folder, as codezal finds them, with the file
//! that defines each one opened for editing. A definition is a Markdown file under `.agents/agents` or
//! `.claude/agents` in the project or the home folder; the built-in ones have none.

use rune::{El, Tx};
use serde_json::Value;
use session_view::palette::Pal;

use super::calls::Call;
use super::view::{button, line, note, section, value};
use super::words;
use crate::host::Host;

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub name: String,
    pub description: String,
    pub model: Option<String>,
    pub tools: Option<Vec<String>>,
    /// Its file; none for a built-in one.
    pub path: Option<String>,
}

#[derive(Default)]
pub struct State {
    pub list: Vec<Agent>,
    pub loading: bool,
    pub error: Option<String>,
}

pub fn agents(v: &Value) -> Vec<Agent> {
    v["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            Some(Agent {
                name: a["name"].as_str()?.to_owned(),
                description: a["description"].as_str().unwrap_or_default().to_owned(),
                model: a["model"].as_str().map(str::to_owned),
                tools: a["tools"].as_array().map(|t| {
                    t.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                }),
                path: a["path"].as_str().map(str::to_owned),
            })
        })
        .collect()
}

pub fn enter(s: &mut Host) {
    s.settings.subagents.loading = true;
    let cwd = s.cwd.clone();
    super::call(s, Call::Agents { cwd });
}

pub fn listed(s: &mut Host, r: Result<Value, String>) {
    let st = &mut s.settings.subagents;
    st.loading = false;
    match r {
        Ok(v) => {
            st.list = agents(&v);
            st.error = None;
        }
        Err(e) => st.error = Some(e),
    }
}

fn agent_row(p: &Pal, a: &Agent) -> El {
    let mut about = vec![a.description.clone()];
    if let Some(m) = &a.model {
        about.push(words::agent_model(m));
    }
    if let Some(t) = &a.tools {
        about.push(words::agent_tools(&t.join(", ")));
    }
    let control = match a.path.clone() {
        Some(path) => button(p, &format!("agent-open-{}", a.name), words::open()).on_press_tx(
            move |_s: &mut Host, tx: &mut Tx| {
                let _ = tx.open_path(std::path::Path::new(&path));
            },
        ),
        None => value(p, words::built_in()),
    };
    line(
        p,
        &format!("agent-{}", a.name),
        &a.name,
        Some(&about.join(" · ")),
        control,
    )
}

pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let st = &s.settings.subagents;
    let mut out = Vec::new();
    if st.list.is_empty() {
        out.push(note(p, if st.loading { words::loading() } else { "—" }));
    } else {
        let rows = st.list.iter().map(|a| agent_row(p, a)).collect();
        out.push(section(p, "agents", words::subagents(), rows));
    }
    if let Some(e) = &st.error {
        out.push(
            rune::text(e.clone())
                .font(super::view::style(13.0, 400.0))
                .color(p.danger),
        );
    }
    out.push(note(p, words::subagents_about()));
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn the_agents_are_read_with_their_files_and_the_built_in_ones_without() {
        let v = json!({"agents": [
            {"name": "explore", "description": "Looks around", "model": null, "tools": ["read", "grep"], "path": null},
            {"name": "mine", "description": "Mine", "model": "fake::m", "tools": null, "path": "/p/.agents/agents/mine.md"},
            {"description": "no name"}
        ]});
        let list = super::agents(&v);
        assert_eq!(list.len(), 2);
        assert!(list[0].path.is_none());
        assert_eq!(
            list[0].tools.as_deref(),
            Some(&["read".to_owned(), "grep".to_owned()][..])
        );
        assert_eq!(list[1].model.as_deref(), Some("fake::m"));
    }
}
