//! The words of the memory page.

use crate::words::{pick, tr};

pub fn title() -> &'static str {
    pick("Bellek", "Memory")
}

pub fn keywords() -> &'static str {
    pick(
        "bellek hafıza not hatırla memory.md",
        "memory note remember memory.md",
    )
}

pub fn about() -> &'static str {
    pick(
        "Ajan oturumlar arasında hatırlaması gerekenleri not olarak saklar. Her oturumun istemine iki dizin (MEMORY.md) \
         girer; ajan ilgili notu gerektiğinde okur, ona bir şey hatırlamasını söylediğinde ya da ileride işe \
         yarayacak bir şey anlattığında not yazar. Bu notları Codezal'ın kendi ajanı da Claude gibi öteki ACP \
         ajanları da kullanır; öteki ajan, oturuma ek istem kabul ediyorsa notları oradan alır.",
        "The agent keeps what it should remember across sessions as notes. Every session's prompt gets both \
         indexes (MEMORY.md); the agent reads a note when it is relevant, and writes one when you ask it to remember \
         something or tell it something worth keeping. Codezal's own agent and other ACP agents such as Claude use \
         the same notes; another agent gets them when it takes an added system prompt for a session.",
    )
}

pub fn off() -> &'static str {
    pick(
        "Bellek yapılandırmada kapalı (\"memory\": false); notlar isteme girmiyor.",
        "Memory is off in the configuration (\"memory\": false); the notes stay out of the prompt.",
    )
}

pub fn global() -> &'static str {
    pick("Genel", "Global")
}

pub fn project() -> &'static str {
    pick("Proje", "Project")
}

pub fn global_about() -> &'static str {
    pick(
        "Her projede geçerli notlar: sen, çalışma biçimin, tercihlerin.",
        "Notes for every project: you, how you work, your preferences.",
    )
}

pub fn project_about(name: &str) -> String {
    if tr() {
        format!("Yalnızca {name} projesinde geçerli notlar.")
    } else {
        format!("Notes for the {name} project only.")
    }
}

pub fn search() -> &'static str {
    pick("Notlarda ara", "Search the notes")
}

pub fn add() -> &'static str {
    pick("Not ekle", "Add a note")
}

pub fn open_folder() -> &'static str {
    pick("Klasörü aç", "Open the folder")
}

pub fn empty() -> &'static str {
    pick("Henüz not yok.", "No notes yet.")
}

pub fn none_found() -> &'static str {
    pick("Aramayla eşleşen not yok.", "No note matches the search.")
}

pub fn count(n: usize) -> String {
    if tr() {
        format!("{n} not")
    } else if n == 1 {
        "1 note".into()
    } else {
        format!("{n} notes")
    }
}

pub fn kind(kind: &str) -> &'static str {
    match kind {
        "user" => pick("Kullanıcı", "User"),
        "feedback" => pick("Geri bildirim", "Feedback"),
        "project" => pick("Proje", "Project"),
        "reference" => pick("Kaynak", "Reference"),
        _ => pick("Türsüz", "No type"),
    }
}

pub fn name() -> &'static str {
    pick("Ad", "Name")
}

pub fn description() -> &'static str {
    pick("Tek satırlık açıklama", "One-line description")
}

pub fn body() -> &'static str {
    pick("Not", "Note")
}

pub fn delete_confirm() -> &'static str {
    pick("Silmeyi onayla", "Confirm delete")
}

pub fn edit() -> &'static str {
    pick("Düzenle", "Edit")
}

pub fn need_name() -> &'static str {
    pick("Nota bir ad ver.", "Give the note a name.")
}
