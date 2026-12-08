//! The words of the skills page.

use crate::words::pick;

pub fn title() -> &'static str {
    pick("Beceriler", "Skills")
}

pub fn keywords() -> &'static str {
    pick("beceri skill komut skill.md", "skill command skill.md")
}

pub fn about() -> &'static str {
    pick(
        "Beceriler belirli işler için talimat klasörleridir (SKILL.md). Açık olanların adı ve açıklaması ajanın \
         istemine girer, ajan iş uyunca dosyayı okur; /skill:ad ile doğrudan da çalıştırılır. Kapalı bir beceri \
         diskte kalır ama ne önerilir ne çalışır.",
        "Skills are folders of instructions for particular tasks (SKILL.md). The names and descriptions of those \
         turned on go in the agent's prompt, and it reads one when a task fits; /skill:name runs one directly. A \
         skill turned off stays on disk but is neither offered nor run.",
    )
}

pub fn scope_title(scope: &str) -> &'static str {
    match scope {
        "project" => pick("Bu projenin becerileri", "This project's skills"),
        "codezal" => pick("Codezal becerileri", "Codezal's skills"),
        _ => pick("Kullanıcı becerileri", "Your other skills"),
    }
}

pub fn command_only() -> &'static str {
    pick("yalnızca /skill: ile", "only with /skill:")
}

pub fn reveal() -> &'static str {
    pick("Göster", "Reveal")
}

pub fn open_folder() -> &'static str {
    pick("Beceri klasörünü aç", "Open the skills folder")
}

pub fn none() -> &'static str {
    pick(
        "Bu klasör için beceri bulunamadı. Codezal'ın beceri klasörüne bir SKILL.md içeren klasör ekle.",
        "No skill was found for this folder. Add a folder holding a SKILL.md to Codezal's skills folder.",
    )
}
