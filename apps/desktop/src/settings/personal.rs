//! Personalization: the instructions codezal adds to every session, the settings files it reads, and what the
//! home screen shows. The global instructions are edited here; other files open in the person's editor, since
//! codezal reads them as they are written and a rewrite here would lose their layout.

use std::path::{Path, PathBuf};

use rune::{El, TextEdit, Tx, col, row, text_input};
use session_view::palette::Pal;

use super::view::{button, line, note, section, style, toggle, value};
use super::words;
use crate::host::Host;

#[derive(Default)]
pub struct State {
    pub edit: TextEdit,
    /// What the file held when it was read or last written.
    saved: String,
    /// The file the global instructions are written to; none while another file stands in for it.
    target: Option<PathBuf>,
    /// `~/.claude/CLAUDE.md`, read by codezal while there is no global file of its own.
    stand_in: Option<PathBuf>,
    pub error: Option<String>,
}

impl State {
    fn dirty(&self) -> bool {
        self.target.is_some() && self.edit.text != self.saved
    }
}

fn global_file() -> Option<PathBuf> {
    crate::sidebar::saved::home().map(|h| h.join("AGENTS.md"))
}

fn claude_file() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".claude").join("CLAUDE.md"))
}

/// Reads the global instructions as codezal finds them: its own file, else Claude's, which then stands in.
pub fn enter(s: &mut Host) {
    let st = &mut s.settings.personal;
    if st.dirty() {
        return;
    }
    st.error = None;
    let own = global_file();
    let stand_in = claude_file().filter(|f| f.is_file());
    if own.as_deref().is_some_and(Path::is_file) || stand_in.is_none() {
        let text = own
            .as_deref()
            .and_then(|f| std::fs::read_to_string(f).ok())
            .unwrap_or_default();
        st.edit = TextEdit::new(text.clone());
        st.saved = text;
        st.target = own;
        st.stand_in = None;
    } else {
        st.target = None;
        st.stand_in = stand_in;
    }
}

/// Keeps what was typed before the page is left.
pub fn leave(s: &mut Host) {
    if s.settings.personal.dirty() {
        write(s);
    }
}

fn write(s: &mut Host) {
    let st = &mut s.settings.personal;
    let Some(path) = st.target.clone() else {
        return;
    };
    let text = st.edit.text.clone();
    let r = (|| -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("md.tmp");
        std::fs::write(&tmp, &text)?;
        std::fs::rename(&tmp, &path)
    })();
    match r {
        Ok(()) => {
            st.saved = text;
            st.error = None;
        }
        Err(e) => st.error = Some(format!("{}: {e}", path.display())),
    }
}

/// Opens a file in the editor the system picks for it, making it first when it is not there yet.
fn open_file(s: &mut Host, path: &Path, empty: &str, tx: &mut Tx) {
    if !path.exists() {
        let made = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(path, empty));
        if let Err(e) = made {
            s.settings.personal.error = Some(format!("{}: {e}", path.display()));
            tx.instant();
            return;
        }
    }
    let _ = tx.open_path(path);
    tx.instant();
}

/// The project's instruction file: its `AGENTS.md`, else its `CLAUDE.md`; `AGENTS.md` when it has neither.
fn project_file(cwd: &str) -> (PathBuf, bool) {
    let dir = Path::new(cwd);
    let agents = dir.join("AGENTS.md");
    if agents.is_file() {
        return (agents, true);
    }
    let claude = dir.join("CLAUDE.md");
    if claude.is_file() {
        return (claude, true);
    }
    (agents, false)
}

fn home_display(path: &Path) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let shown = path.display().to_string();
    match shown.strip_prefix(&home) {
        Some(rest) if !home.is_empty() => format!("~{rest}"),
        _ => shown,
    }
}

fn file_button(p: &Pal, key: &str, path: PathBuf, exists: bool, empty: &'static str) -> El {
    let label = if exists {
        words::open()
    } else {
        words::create()
    };
    button(p, key, label).on_press_tx(move |s: &mut Host, tx: &mut Tx| {
        open_file(s, &path, empty, tx);
    })
}

fn instructions(s: &Host, p: &Pal) -> El {
    let st = &s.settings.personal;
    let mut rows = Vec::new();
    if let Some(stand_in) = &st.stand_in {
        rows.push(line(
            p,
            "global-instructions",
            words::global_instructions(),
            Some(&words::global_instructions_about(&home_display(stand_in))),
            file_button(p, "open-global-instructions", stand_in.clone(), true, ""),
        ));
    } else {
        let shown = st.target.as_deref().map(home_display).unwrap_or_default();
        let mut editor = col()
            .w_full()
            .px(18.0)
            .py(14.0)
            .gap(10.0)
            .child(
                col()
                    .gap(2.0)
                    .child(
                        rune::text(words::global_instructions().to_owned())
                            .font(style(14.0, 500.0))
                            .color(p.text),
                    )
                    .child(note(p, words::global_instructions_about(&shown))),
            )
            .child(
                text_input(&st.edit, style(13.0, 400.0).lh(19.0))
                    .key("global-instructions")
                    .label(words::global_instructions())
                    .placeholder(words::instructions_placeholder(), p.faint)
                    .color(p.text)
                    .on_edit(|s: &mut Host| &mut s.settings.personal.edit)
                    // Return breaks the line here; the text is kept with the button or on leaving the page.
                    .on_submit(|s: &mut Host, tx: &mut Tx| {
                        s.settings.personal.edit.insert("\n");
                        tx.instant();
                    })
                    .on_focus_change(|s: &mut Host, focused: bool, tx: &mut Tx| {
                        if !focused && s.settings.personal.dirty() {
                            write(s);
                            tx.instant();
                        }
                    })
                    .w_full()
                    .min_h(96.0)
                    .padding(10.0)
                    .radius(9.0)
                    .fill(p.bg_base)
                    .border(1.0, p.border),
            );
        if st.dirty() {
            editor = editor.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .justify_end()
                    .child(button(p, "instructions-undo", words::cancel()).on_press_tx(
                        |s: &mut Host, tx: &mut Tx| {
                            let st = &mut s.settings.personal;
                            st.edit = TextEdit::new(st.saved.clone());
                            tx.instant();
                        },
                    ))
                    .child(button(p, "instructions-save", words::save()).on_press_tx(
                        |s: &mut Host, tx: &mut Tx| {
                            write(s);
                            tx.instant();
                        },
                    )),
            );
        }
        rows.push(editor.key("row-global-instructions"));
    }
    let (project, exists) = project_file(&s.cwd);
    rows.push(line(
        p,
        "project-instructions",
        words::project_instructions(),
        Some(&words::project_instructions_about(&home_display(
            Path::new(&s.cwd),
        ))),
        file_button(p, "open-project-instructions", project, exists, ""),
    ));
    section(p, "instructions", words::instructions(), rows)
}

fn configuration(s: &Host, p: &Pal) -> El {
    let mut rows = Vec::new();
    if let Some(home) = crate::sidebar::saved::home() {
        let global = home.join("config.json");
        let exists = global.is_file();
        rows.push(line(
            p,
            "global-config",
            words::global_config(),
            Some(words::global_config_about()),
            file_button(p, "open-global-config", global, exists, "{}\n"),
        ));
    }
    let project = Path::new(&s.cwd).join(".codezal").join("config.json");
    let shown = home_display(&project);
    let control = if project.is_file() {
        file_button(p, "open-project-config", project, true, "")
    } else {
        value(p, "—")
    };
    rows.push(line(
        p,
        "project-config",
        words::project_config(),
        Some(&words::project_config_about(&shown)),
        control,
    ));
    section(p, "configuration", words::configuration(), rows)
}

fn home_screen(s: &Host, p: &Pal) -> El {
    let prefs = &s.settings.prefs;
    let (greet, cards) = (prefs.greet, prefs.cards);
    section(
        p,
        "home-screen",
        words::behavior(),
        vec![
            line(
                p,
                "greet",
                words::greet(),
                Some(words::greet_about()),
                toggle(p, "greet", greet, true, move |s: &mut Host, tx: &mut Tx| {
                    super::set_prefs(s, tx, |prefs| prefs.greet = !greet);
                }),
            ),
            line(
                p,
                "cards",
                words::cards(),
                Some(words::cards_about()),
                toggle(p, "cards", cards, true, move |s: &mut Host, tx: &mut Tx| {
                    super::set_prefs(s, tx, |prefs| prefs.cards = !cards);
                }),
            ),
        ],
    )
}

pub fn view(s: &Host, p: &Pal) -> Vec<El> {
    let mut out = vec![instructions(s, p), configuration(s, p), home_screen(s, p)];
    if let Some(e) = &s.settings.personal.error {
        out.push(
            rune::text(e.clone())
                .font(style(13.0, 400.0))
                .color(p.danger),
        );
    }
    out
}
