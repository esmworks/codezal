//! Skills: the skills Codezal's agent finds for the open folder, as it lists them (`_codezal/skills/list`), each to
//! turn on or off (`_codezal/skills/set`) and to show in Finder.

use rune::{El, Tx, row, text};
use serde_json::Value;
use session_view::palette::Pal;

use super::calls::Call;
use super::view::{button, line, note, section, style, toggle};
use crate::host::Host;

pub mod words;

const SCOPES: [&str; 3] = ["project", "codezal", "user"];

#[derive(Clone, Debug, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: String,
    pub scope: String,
    pub enabled: bool,
    pub command_only: bool,
}

#[derive(Default)]
pub struct State {
    pub list: Vec<Skill>,
    /// Codezal's own skills folder.
    pub dir: String,
    pub loading: bool,
    pub error: Option<String>,
}

/// A field of an answer; null when it is missing.
fn at<'a>(v: &'a Value, k: &str) -> &'a Value {
    v.get(k).unwrap_or(&Value::Null)
}

pub fn skills(v: &Value) -> Vec<Skill> {
    at(v, "skills")
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let text = |k: &str| at(s, k).as_str().unwrap_or_default().to_owned();
            Some(Skill {
                name: at(s, "name").as_str()?.to_owned(),
                description: text("description"),
                path: text("path"),
                scope: text("scope"),
                enabled: at(s, "enabled").as_bool() != Some(false),
                command_only: at(s, "commandOnly").as_bool() == Some(true),
            })
        })
        .collect()
}

pub fn enter(s: &mut Host) {
    s.settings.skills.loading = true;
    let cwd = s.cwd.clone();
    super::call(s, Call::SkillsList { cwd });
}

pub fn listed(s: &mut Host, r: Result<Value, String>) {
    let st = &mut s.settings.skills;
    st.loading = false;
    match r {
        Ok(v) => {
            st.list = skills(&v);
            st.dir = at(&v, "dir").as_str().unwrap_or_default().to_owned();
            st.error = None;
        }
        Err(e) => st.error = Some(e),
    }
}

/// A skill was turned on or off: the list is read again, as the agent keeps it.
pub fn changed(s: &mut Host, r: Result<Value, String>) {
    match r {
        Ok(_) => enter(s),
        Err(e) => s.settings.skills.error = Some(e),
    }
}

fn flip(s: &mut Host, name: &str, enabled: bool) {
    if let Some(k) = s.settings.skills.list.iter_mut().find(|k| k.name == name) {
        k.enabled = enabled;
    }
    super::call(
        s,
        Call::SkillsSet {
            name: name.to_owned(),
            enabled,
        },
    );
}

fn skill_row(p: &Pal, k: &Skill) -> El {
    let mut about = k.description.clone();
    if k.command_only {
        about = if about.is_empty() {
            words::command_only().to_owned()
        } else {
            format!("{about} · {}", words::command_only())
        };
    }
    let (name, on) = (k.name.clone(), k.enabled);
    let folder = std::path::Path::new(&k.path)
        .parent()
        .map(std::path::Path::to_path_buf);
    let controls = row()
        .gap(10.0)
        .center_y()
        .child(
            button(p, &format!("skill-reveal-{}", k.name), words::reveal()).on_press_tx(
                move |_s: &mut Host, tx: &mut Tx| {
                    if let Some(f) = &folder {
                        let _ = tx.open_path(f);
                    }
                },
            ),
        )
        .child(toggle(
            p,
            &format!("skill-{}", k.name),
            on,
            true,
            move |s: &mut Host, tx: &mut Tx| {
                flip(s, &name, !on);
                tx.instant();
            },
        ));
    line(
        p,
        &format!("skill-{}", k.name),
        &format!("/skill:{}", k.name),
        (!about.is_empty()).then_some(about.as_str()),
        controls,
    )
}

pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let st = &s.settings.skills;
    let mut out = vec![note(p, words::about())];
    for scope in SCOPES {
        let rows: Vec<El> = st
            .list
            .iter()
            .filter(|k| {
                k.scope == scope || (scope == "user" && !SCOPES.contains(&k.scope.as_str()))
            })
            .map(|k| skill_row(p, k))
            .collect();
        if !rows.is_empty() {
            out.push(section(
                p,
                &format!("skills-{scope}"),
                words::scope_title(scope),
                rows,
            ));
        }
    }
    if st.list.is_empty() {
        out.push(note(
            p,
            if st.loading {
                super::words::loading()
            } else {
                words::none()
            },
        ));
    }
    let dir = st.dir.clone();
    if !dir.is_empty() {
        out.push(row().child(
            button(p, "skills-open-folder", words::open_folder()).on_press_tx(
                move |s: &mut Host, tx: &mut Tx| {
                    let path = std::path::Path::new(&dir);
                    match std::fs::create_dir_all(path) {
                        Ok(()) => {
                            let _ = tx.open_path(path);
                        }
                        Err(e) => s.settings.skills.error = Some(format!("{dir}: {e}")),
                    }
                    tx.instant();
                },
            ),
        ));
    }
    if let Some(e) = &st.error {
        out.push(text(e.clone()).font(style(13.0, 400.0)).color(p.danger));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn skills_are_read_with_their_state_and_a_flip_shows_at_once() {
        let v = json!({"dir": "/h/skills", "skills": [
            {"name": "deploy", "description": "Ship", "path": "/p/.agents/skills/deploy/SKILL.md",
             "scope": "project", "enabled": false, "commandOnly": false},
            {"name": "notes", "description": "", "path": "/h/skills/notes/SKILL.md", "scope": "codezal",
             "enabled": true, "commandOnly": true},
            {"description": "no name"}
        ]});
        let mut s = Host::for_test("/p");
        listed(&mut s, Ok(v));
        let st = &s.settings.skills;
        assert_eq!((st.list.len(), st.dir.as_str()), (2, "/h/skills"));
        assert!(!st.list[0].enabled && st.list[1].command_only);
        flip(&mut s, "deploy", true);
        assert!(s.settings.skills.list[0].enabled);
    }
}
