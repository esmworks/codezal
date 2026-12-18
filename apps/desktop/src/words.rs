//! The window's own words, in the language the timeline and composer speak: Turkish when that is the locale,
//! English otherwise, so one screen never mixes the two.

pub(crate) fn tr() -> bool {
    opencode_i18n::locale().id() == "tr"
}

pub(crate) fn pick(tr_text: &'static str, en: &'static str) -> &'static str {
    if tr() { tr_text } else { en }
}

pub fn new_chat() -> &'static str {
    pick("Yeni sohbet", "New chat")
}

pub fn add_project() -> &'static str {
    pick("Proje ekle", "Add project")
}

pub fn drop_folder() -> &'static str {
    pick(
        "Proje olarak eklemek için bırak",
        "Drop to add as a project",
    )
}

pub fn show_more(n: usize) -> String {
    if tr() {
        format!("{n} sohbet daha göster")
    } else if n == 1 {
        "Show 1 more chat".into()
    } else {
        format!("Show {n} more chats")
    }
}

pub fn show_less() -> &'static str {
    pick("Gizle", "Show less")
}

pub fn no_chats() -> &'static str {
    pick("Henüz sohbet yok.", "No chats yet.")
}

pub fn what_now() -> &'static str {
    pick("Ne yapalım?", "What should we do?")
}

/// What an open chat's composer says while it is empty.
pub fn go_on() -> &'static str {
    pick(
        "Devam et… / komutlar, @ dosyalar",
        "Continue… / commands, @ files",
    )
}

pub fn copy_message() -> &'static str {
    pick("Mesajı kopyala", "Copy message")
}

pub fn rewind_here() -> &'static str {
    pick(
        "Buraya geri sar: sonraki mesajlar kaldırılır, metin yazma kutusuna döner",
        "Go back to here: the later messages are removed and the text returns to the composer",
    )
}

pub fn fork_after_reply() -> &'static str {
    pick(
        "Bu yanıttan dallan: bu yanıta kadarki konuşmayla yeni bir sohbet açılır",
        "Branch from this reply: a new chat opens with the conversation up to this reply",
    )
}

pub fn fork_here() -> &'static str {
    pick(
        "Buradan dallan: bu mesajdan önceki konuşmayla yeni bir sohbet açılır",
        "Branch from here: a new chat opens with the conversation before this message",
    )
}

pub fn cannot_rewind() -> &'static str {
    pick("Geri sarılamadı", "Could not go back")
}

pub fn cannot_fork() -> &'static str {
    pick("Dallanılamadı", "Could not branch")
}

pub fn environment() -> &'static str {
    pick("Ortam bilgisi", "Environment")
}

pub fn no_git() -> &'static str {
    pick("git yok", "no git")
}

pub fn open_in_terminal() -> &'static str {
    pick("Terminalde aç", "Open in terminal")
}

pub fn quota() -> &'static str {
    pick("Kota", "Quota")
}

pub fn five_hours() -> &'static str {
    pick("5 saat", "5 hours")
}

pub fn week() -> &'static str {
    pick("Hafta", "Week")
}

pub fn month() -> &'static str {
    pick("Ay", "Month")
}

/// A share written the way the language writes it: %18, 18%.
pub fn percent(n: u32) -> String {
    if tr() {
        format!("%{n}")
    } else {
        format!("{n}%")
    }
}

/// A limit window that is full, and when it opens again.
pub fn quota_full(window: &str) -> String {
    if tr() {
        format!("{window} doldu")
    } else {
        format!("{window} is used up")
    }
}

/// When a quota window starts over, beside the window's use.
pub fn quota_resets(at: &str) -> String {
    if tr() {
        format!("Sıfırlanma: {at}")
    } else {
        format!("Resets {at}")
    }
}

/// The mark beside a branch that belongs to a chat's own worktree.
pub fn worktree_badge() -> &'static str {
    pick("Çalışma ağacı", "Worktree")
}

pub fn copy_branch_name() -> &'static str {
    pick("Dal adını kopyala", "Copy branch name")
}

pub fn search() -> &'static str {
    pick("Ara", "Search")
}

pub fn search_chats() -> &'static str {
    pick("Sohbetlerde ara…", "Search chats…")
}

pub fn recent_chats() -> &'static str {
    pick("Son sohbetler", "Recent chats")
}

pub fn matching_chats() -> &'static str {
    pick("Sohbetler", "Chats")
}

pub fn no_matching_chat() -> &'static str {
    pick("Bu başlıkta sohbet yok.", "No chat has that title.")
}

pub fn pick_project() -> &'static str {
    pick("Proje seç", "Select project")
}

/// The greeting for the hour of the day, with the person's first name when it is known.
pub fn greeting(hour: u32, name: Option<&str>) -> String {
    let part = match hour {
        0..6 => pick("İyi geceler", "Good night"),
        6..12 => pick("Günaydın", "Good morning"),
        12..18 => pick("İyi günler", "Good afternoon"),
        _ => pick("İyi akşamlar", "Good evening"),
    };
    match name {
        Some(n) => format!("{part}, {n}"),
        None => part.to_owned(),
    }
}

/// A suggestion under the composer: its label and the message it sends.
pub struct Suggestion {
    pub key: &'static str,
    pub label: &'static str,
    pub text: &'static str,
}

pub fn suggestions() -> [Suggestion; 2] {
    [
        Suggestion {
            key: "suggest-intro",
            label: pick("Projeyi tanı", "Get to know the project"),
            text: pick(
                "Bu projenin yapısını, çalıştırma/test komutlarını ve giriş noktalarını kısaca özetle.",
                "Briefly summarize this project's structure, run/test commands, and entry points.",
            ),
        },
        Suggestion {
            key: "suggest-tests",
            label: pick("Testleri koş", "Run the tests"),
            text: pick(
                "Testleri çalıştır; başarısız olanları kök nedeniyle düzelt ve yeniden koş.",
                "Run the tests; fix failures at the root cause and re-run.",
            ),
        },
    ]
}

pub fn stats(sessions: usize, projects: usize) -> String {
    if tr() {
        format!("{sessions} oturum · {projects} proje")
    } else {
        format!("{sessions} sessions · {projects} projects")
    }
}

/// How long ago, in a few characters: now, 5m, 3h, 2d, 4mo.
pub fn ago(secs: i64) -> String {
    let (now, min, hour, day, month) = if tr() {
        ("şimdi", "dk", "sa", "g", "ay")
    } else {
        ("now", "m", "h", "d", "mo")
    };
    let m = secs.max(0) / 60;
    if m < 1 {
        return now.into();
    }
    if m < 60 {
        return format!("{m}{min}");
    }
    let h = m / 60;
    if h < 24 {
        return format!("{h}{hour}");
    }
    let d = h / 24;
    if d < 30 {
        return format!("{d}{day}");
    }
    format!("{}{month}", d / 30)
}

// The right panel.

pub fn sidebar_toggle() -> &'static str {
    pick("Kenar çubuğu (⌘B)", "Sidebar (⌘B)")
}

pub fn panel_toggle() -> String {
    pick("Sağ panel (⌘G)", "Right panel (⌘G)").to_owned()
}

pub fn new_tab() -> &'static str {
    pick("Yeni sekme", "New tab")
}

pub fn close_tab(tab: &str) -> String {
    if tr() {
        format!("{tab} sekmesini kapat")
    } else {
        format!("Close {tab}")
    }
}

pub fn close_panel() -> &'static str {
    pick("Paneli kapat", "Close panel")
}

pub fn full_screen() -> &'static str {
    pick("Tam ekran", "Full screen")
}

pub fn shrink() -> &'static str {
    pick("Küçült", "Shrink")
}

pub fn tab_changes() -> &'static str {
    pick("Değişiklikler", "Changes")
}

pub fn tab_files() -> &'static str {
    pick("Dosyalar", "Files")
}

pub fn loading() -> &'static str {
    pick("Yükleniyor…", "Loading…")
}

pub fn not_git() -> &'static str {
    pick(
        "Bu klasör bir git deposu değil.",
        "This folder is not a git repository.",
    )
}

pub fn clean() -> &'static str {
    pick("Çalışma ağacı temiz.", "The working tree is clean.")
}

pub fn files_count(n: usize) -> String {
    if tr() {
        format!("{n} dosya")
    } else if n == 1 {
        "1 file".into()
    } else {
        format!("{n} files")
    }
}

pub fn refresh() -> &'static str {
    pick("Yenile", "Refresh")
}

pub fn discard_all() -> &'static str {
    pick("↺ Tümünü geri al", "↺ Discard all")
}

pub fn confirm_discard() -> &'static str {
    pick(
        "Geri alınsın mı? Bu geri alınamaz",
        "Discard? This can't be undone",
    )
}

pub fn files() -> &'static str {
    pick("Dosyalar", "Files")
}

pub fn search_files() -> &'static str {
    pick("Dosya, klasör…", "File, folder…")
}

pub fn recent() -> &'static str {
    pick("Son kullanılanlar", "Recent")
}

pub fn no_results() -> &'static str {
    pick("Sonuç yok", "No results")
}

pub fn list_cut(n: usize) -> String {
    if tr() {
        format!("Yalnız ilk {n} dosya listelendi.")
    } else {
        format!("Only the first {n} files are listed.")
    }
}

pub fn read_failed() -> &'static str {
    pick(
        "Dosya okunamadı. Silinmiş ya da taşınmış olabilir.",
        "The file could not be read. It may have been deleted or moved.",
    )
}

pub fn open_default() -> &'static str {
    pick("Aç", "Open")
}

pub fn reveal() -> &'static str {
    pick("Finder'da göster", "Show in Finder")
}

pub fn copy_path() -> &'static str {
    pick("Yolu kopyala", "Copy path")
}

pub fn file_cut() -> String {
    pick(
        "Dosya kısaltıldı (512 KB).",
        "The file was cut short (512 KB).",
    )
    .to_owned()
}

pub fn tab_background() -> &'static str {
    pick("Arka plan işleri", "Background")
}

pub fn running() -> &'static str {
    pick("Çalışıyor", "Running")
}

pub fn compacted() -> &'static str {
    pick("Sohbet özetlendi", "The conversation was summarized")
}

pub fn finished() -> &'static str {
    pick("Bitti", "Finished")
}

pub fn stop() -> &'static str {
    pick("Durdur", "Stop")
}

pub fn cancel() -> &'static str {
    pick("İptal", "Cancel")
}

pub fn back() -> &'static str {
    pick("Geri", "Back")
}

pub fn waiting() -> &'static str {
    pick("sırada", "waiting")
}

pub fn working() -> &'static str {
    pick("çalışıyor", "working")
}

pub fn done() -> &'static str {
    pick("bitti", "done")
}

pub fn failed() -> &'static str {
    pick("başarısız", "failed")
}

pub fn calls(n: usize) -> String {
    if tr() {
        format!("{n} çağrı")
    } else if n == 1 {
        "1 call".into()
    } else {
        format!("{n} calls")
    }
}

pub fn no_output() -> &'static str {
    pick("Henüz çıktı yok.", "No output yet.")
}

pub fn no_chat_yet() -> &'static str {
    pick(
        "Bir sohbet açıldığında arka planda çalışan komutlar ve alt ajanlar burada görünür.",
        "Commands and subagents running in the background show here once a chat is open.",
    )
}

pub fn nothing_background() -> &'static str {
    pick(
        "Bu sohbette arka planda çalışan komut ya da alt ajan yok.",
        "Nothing runs in the background in this chat.",
    )
}

/// A span of seconds in a few characters: 12 sn, 3 dk 4 sn, 2 sa 5 dk.
pub fn duration(secs: f64) -> String {
    let (s_, m_, h_) = if tr() {
        ("sn", "dk", "sa")
    } else {
        ("s", "m", "h")
    };
    let t = secs.max(0.0).round() as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 {
        format!("{h} {h_} {m} {m_}")
    } else if m > 0 {
        format!("{m} {m_} {s} {s_}")
    } else {
        format!("{s} {s_}")
    }
}

/// A size in bytes, with a decimal comma in Turkish.
pub fn bytes(n: u64) -> String {
    let f = |v: f64, unit: &str| {
        let s = format!("{v:.1} {unit}");
        if tr() { s.replace('.', ",") } else { s }
    };
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => f(n as f64 / 1024.0, "KB"),
        _ => f(n as f64 / 1_048_576.0, "MB"),
    }
}

pub fn alarm_in(secs: f64) -> String {
    if tr() {
        format!("Uyandırma {} sonra", duration(secs))
    } else {
        format!("Wake-up in {}", duration(secs))
    }
}

pub fn tab_terminal() -> &'static str {
    "Terminal"
}

pub fn terminal(n: u32) -> String {
    format!("Terminal {n}")
}

pub fn clear() -> &'static str {
    pick("Temizle", "Clear")
}

pub fn restart() -> &'static str {
    pick("Yeniden başlat", "Restart")
}

pub fn shell_exited() -> &'static str {
    pick(
        "Kabuk kapandı. Yeniden başlatmak için bir tuşa basın.",
        "The shell exited. Press a key to start it again.",
    )
}

pub fn shell_failed() -> &'static str {
    pick("Kabuk başlatılamadı", "The shell could not start")
}

pub fn tab_browser() -> &'static str {
    pick("Tarayıcı", "Browser")
}

pub fn address() -> &'static str {
    pick("Adres", "Address")
}

pub fn address_hint() -> &'static str {
    pick(
        "Adres ya da arama (ör. localhost:3000)",
        "Address or search (e.g. localhost:3000)",
    )
}

pub fn forward() -> &'static str {
    pick("İleri", "Forward")
}

#[cfg(target_os = "macos")]
pub fn browser_hint() -> &'static str {
    pick(
        "Bir adres yazın: geliştirme sunucunuz (localhost:3000) ya da herhangi bir sayfa.",
        "Type an address: your dev server (localhost:3000) or any page.",
    )
}

/// Where the window holds no web view (Windows, Linux): what the tab says before an address is typed.
#[cfg(not(target_os = "macos"))]
pub fn browser_outside_hint() -> &'static str {
    pick(
        "Bu sistemde sayfa pencerenin içinde gösterilemiyor. Bir adres yazın (localhost:3000 ya da herhangi bir sayfa); varsayılan tarayıcınızda açılır.",
        "Pages can't be shown inside the window on this system. Type an address (localhost:3000 or any page) and it opens in your default browser.",
    )
}

#[cfg(not(target_os = "macos"))]
pub fn browser_opened_outside(url: &str) -> String {
    if tr() {
        format!(
            "{url} varsayılan tarayıcınızda açıldı. Bu sistemde sayfa pencerenin içinde gösterilemiyor."
        )
    } else {
        format!(
            "{url} opened in your default browser. Pages can't be shown inside the window on this system."
        )
    }
}

#[cfg(not(target_os = "macos"))]
pub fn browser_not_opened(url: &str) -> String {
    if tr() {
        format!("{url} açılamadı: tarayıcıya yalnızca http ve https adresleri gönderilir.")
    } else {
        format!("{url} could not be opened: only http and https addresses go to the browser.")
    }
}

#[cfg(target_os = "macos")]
pub fn browser_unavailable() -> &'static str {
    pick(
        "Sayfa yalnızca açık bir pencerede gösterilebilir.",
        "A page can only be shown in an open window.",
    )
}

pub fn preview() -> &'static str {
    pick("Önizleme", "Preview")
}

pub fn source() -> &'static str {
    pick("Kaynak", "Source")
}

pub fn commit() -> &'static str {
    "Commit"
}

pub fn commit_now() -> &'static str {
    pick("Commit at", "Commit")
}

pub fn committing() -> &'static str {
    pick("Commit atılıyor…", "Committing…")
}

pub fn commit_message() -> &'static str {
    pick("Commit mesajı", "Commit message")
}

pub fn committed(id: &str, message: &str) -> String {
    if tr() {
        format!("Commit atıldı: {id} {message}")
    } else {
        format!("Committed {id} {message}")
    }
}

pub fn more() -> &'static str {
    pick("Diğer işlemler", "More")
}

pub fn pinned() -> &'static str {
    pick("Sabitlenenler", "Pinned")
}

pub fn archived(n: usize) -> String {
    if tr() {
        format!("Arşiv ({n})")
    } else {
        format!("Archive ({n})")
    }
}

pub fn pin() -> &'static str {
    pick("Sabitle", "Pin")
}

pub fn unpin() -> &'static str {
    pick("Sabitlemeyi kaldır", "Unpin")
}

pub fn unpin_all() -> &'static str {
    pick("Hepsinin sabitlemesini kaldır", "Unpin all")
}

pub fn rename() -> &'static str {
    pick("Yeniden adlandır", "Rename")
}

pub fn archive() -> &'static str {
    pick("Arşivle", "Archive")
}

pub fn unarchive() -> &'static str {
    pick("Arşivden çıkar", "Unarchive")
}

pub fn delete_chat() -> &'static str {
    pick("Sohbeti sil…", "Delete chat…")
}

pub fn delete_chats(n: usize) -> String {
    if tr() {
        format!("{n} sohbeti sil…")
    } else {
        format!("Delete {n} chats…")
    }
}

pub fn delete() -> &'static str {
    pick("Sil", "Delete")
}

pub fn remove() -> &'static str {
    pick("Kaldır", "Remove")
}

pub fn confirm_delete_chat(title: &str) -> String {
    if tr() {
        format!("“{title}” kalıcı olarak silinecek. Bu geri alınamaz.")
    } else {
        format!("“{title}” will be deleted for good. This cannot be undone.")
    }
}

pub fn confirm_delete_chats(n: usize) -> String {
    if tr() {
        format!("{n} sohbet kalıcı olarak silinecek. Bu geri alınamaz.")
    } else {
        format!("{n} chats will be deleted for good. This cannot be undone.")
    }
}

pub fn picked(n: usize) -> String {
    if tr() {
        format!("{n} sohbet seçili")
    } else {
        format!("{n} chats picked")
    }
}

pub fn clear_picks() -> &'static str {
    pick("Seçimi bırak", "Clear selection")
}

pub fn new_chat_here() -> &'static str {
    pick("Yeni sohbet", "New chat")
}

pub fn move_up() -> &'static str {
    pick("Yukarı taşı", "Move up")
}

pub fn move_down() -> &'static str {
    pick("Aşağı taşı", "Move down")
}

pub fn fold() -> &'static str {
    pick("Katla", "Collapse")
}

pub fn unfold() -> &'static str {
    pick("Aç", "Expand")
}

pub fn open_terminal() -> &'static str {
    pick("Terminalde aç", "Open in terminal")
}

pub fn remove_folder() -> &'static str {
    pick("Listeden kaldır…", "Remove from list…")
}

pub fn confirm_remove_folder(name: &str) -> String {
    if tr() {
        format!("“{name}” listeden kaldırılacak. Sohbetleri silinmez, Arşiv'e taşınır.")
    } else {
        format!(
            "“{name}” will leave the list. Its chats are not deleted; they move to the archive."
        )
    }
}

/// Why auto mode asks about a call, as the agent gave it, under the question.
pub fn ask_reason(reason: &str) -> String {
    format!(
        "{} {}",
        pick("Neden soruluyor:", "Why it asks:"),
        reason.trim()
    )
}

/// The permission mode's name, by codezal's id for it.
pub fn mode_name(id: &str) -> String {
    match id {
        "full-access" => pick("Tam erişim", "Full access").into(),
        "sandbox" => pick("Kum havuzu", "Sandbox").into(),
        "auto" => pick("Otomatik", "Auto").into(),
        "ask" => pick("Sor", "Ask").into(),
        "plan" => pick("Plan", "Plan").into(),
        other => other.into(),
    }
}

/// How hard the model thinks, by codezal's name for the level.
pub fn thinking_level(id: &str) -> String {
    match id {
        "default" => pick("Varsayılan", "Default").into(),
        "low" => pick("Düşük", "Low").into(),
        "medium" => pick("Orta", "Medium").into(),
        "high" => pick("Yüksek", "High").into(),
        "xhigh" => pick("Çok yüksek", "Extra high").into(),
        "max" => pick("Maks", "Max").into(),
        other => other.into(),
    }
}

pub fn open_folder() -> &'static str {
    pick("Klasör aç…", "Open folder…")
}

pub fn no_models() -> &'static str {
    pick("Model yok", "No model")
}

pub fn search_models() -> &'static str {
    pick("Model ara…", "Search models…")
}

pub fn recent_models() -> &'static str {
    pick("Son kullanılan", "Recent")
}

pub fn manage_models() -> &'static str {
    pick("Modelleri yönet", "Manage models")
}

pub fn providers_connected(n: usize) -> String {
    if tr() {
        format!("{n} sağlayıcı bağlı")
    } else if n == 1 {
        "1 provider connected".into()
    } else {
        format!("{n} providers connected")
    }
}

pub fn no_images() -> &'static str {
    pick("Bu ajan resim almıyor", "This agent takes no pictures")
}

pub fn pick_images() -> &'static str {
    pick("Resim ekle", "Add pictures")
}

pub fn images() -> &'static str {
    pick("Resimler", "Pictures")
}

pub fn wait_for_turn() -> &'static str {
    pick(
        "Bu tur bitince başka bir ajana geçilebilir",
        "Another agent can take over once this turn is over",
    )
}

pub fn offers_no_models() -> &'static str {
    pick(
        "Bu ajan model seçeneği sunmuyor; kendi seçtiği modelle çalışır.",
        "This agent offers no choice of model; it works with the one it picks.",
    )
}

/// The row of an agent whose models are not known yet: picking it starts the new chat there, which lists them.
pub fn start_with(agent: &str) -> String {
    if tr() {
        format!("{agent} ile başla")
    } else {
        format!("Start with {agent}")
    }
}

pub fn loading_models() -> &'static str {
    pick("Modeller alınıyor…", "Getting the models…")
}

pub fn no_matching_model() -> &'static str {
    pick("Eşleşen model yok.", "No model matches.")
}

/// A context window's size in tokens, short: `1,0M`, `202,8K`, `128K`.
pub fn tokens(n: u64) -> String {
    let (value, unit) = if n >= 1_000_000 {
        (n as f64 / 1_000_000.0, "M")
    } else if n >= 1_000 {
        (n as f64 / 1_000.0, "K")
    } else {
        return n.to_string();
    };
    let shown = if unit == "K" && value.fract() == 0.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    };
    let shown = if tr() { shown.replace('.', ",") } else { shown };
    format!("{shown}{unit}")
}

pub fn reply() -> &'static str {
    pick("Yanıtla", "Reply")
}

pub fn reply_tip() -> &'static str {
    pick(
        "Seçili metni alıntılayıp yanıtla",
        "Reply quoting the selected text",
    )
}

pub fn turn_done() -> &'static str {
    pick("Yanıt hazır.", "The answer is ready.")
}

pub fn turn_failed(why: &str) -> String {
    if tr() {
        format!("Tur hatayla bitti: {why}")
    } else {
        format!("The turn failed: {why}")
    }
}

pub fn chat_asks() -> &'static str {
    pick(
        "Onayını ya da cevabını bekliyor.",
        "Waiting for your approval or answer.",
    )
}

pub fn a_chat() -> &'static str {
    pick("Sohbet", "Chat")
}

pub fn dismiss() -> &'static str {
    pick("Kapat", "Dismiss")
}

pub fn open_in(app: &str) -> String {
    if tr() {
        format!("Klasörü aç: {app}")
    } else {
        format!("Open the folder in {app}")
    }
}

pub fn open_in_pick() -> &'static str {
    pick(
        "Hangi uygulamada açılacağını seç",
        "Pick the app to open it in",
    )
}

pub fn open_in_failed(app: &str) -> String {
    if tr() {
        format!("{app} açılamadı")
    } else {
        format!("Could not open {app}")
    }
}

pub fn context_used(used: &str, size: &str, percent: u64) -> String {
    if tr() {
        format!("Bağlam: {used} / {size} token (%{percent})")
    } else {
        format!("Context: {used} / {size} tokens ({percent}%)")
    }
}

/// The composer's context reading, beside its ring.
pub fn context_percent(percent: u32) -> String {
    if tr() {
        format!("Bağlam {}", self::percent(percent))
    } else {
        format!("Context {}", self::percent(percent))
    }
}

pub fn commands() -> &'static str {
    pick("Komutlar", "Commands")
}

pub fn mode_switched(name: &str) -> String {
    if tr() {
        format!("İzin modu: {name}")
    } else {
        format!("Permission mode: {name}")
    }
}

pub fn thinking_switched(name: &str) -> String {
    if tr() {
        format!("Düşünme: {name}")
    } else {
        format!("Thinking: {name}")
    }
}

pub fn running_in_background(n: usize) -> String {
    if tr() {
        format!("{n} arka planda")
    } else {
        format!("{n} in the background")
    }
}

pub fn welcome_title() -> &'static str {
    pick("Codezal'a hoş geldin", "Welcome to Codezal")
}

pub fn welcome_reach() -> &'static str {
    pick(
        "Ajan bu bilgisayarda senin izinlerinle çalışır: komut çalıştırır, dosyaları okur ve değiştirir. Ne kadarını \
         sormadan yapacağını yazma alanındaki izin modundan seçersin.",
        "The agent works on this computer with your permissions: it runs commands and reads and changes files. How \
         much it does without asking is set by the permission mode in the composer.",
    )
}

pub fn welcome_keys() -> &'static str {
    pick(
        "⌘N yeni sohbet · ⌘K ara · ⌘F sohbette bul · ⌘, ayarlar",
        "⌘N new chat · ⌘K search · ⌘F find in chat · ⌘, settings",
    )
}

pub fn welcome_connect() -> &'static str {
    pick("Bağlantıyı ayarla", "Set up a connection")
}

pub fn welcome_done() -> &'static str {
    pick("Anladım", "Got it")
}

pub fn first_output_after(ms: i64) -> String {
    let secs = opencode_i18n::fraction_digits(ms as f64 / 1000.0, 1, 1);
    if tr() {
        format!("İlk çıktı {secs} sn")
    } else {
        format!("First output {secs} s")
    }
}

pub fn tool_calls(n: usize) -> String {
    if tr() {
        format!("{n} araç çağrısı")
    } else if n == 1 {
        "1 tool call".to_owned()
    } else {
        format!("{n} tool calls")
    }
}

/// The turn's tokens: what it sent, summed over its requests, the part of that read from the cache, and what came
/// back.
pub fn tokens_used(input: u64, output: u64, cached: u64) -> String {
    let n = |v: u64| opencode_i18n::integer(v as i64);
    match (tr(), cached > 0) {
        (true, true) => format!(
            "{} girdi ({} önbellekten) · {} çıktı token",
            n(input),
            n(cached),
            n(output)
        ),
        (true, false) => format!("{} girdi · {} çıktı token", n(input), n(output)),
        (false, true) => format!(
            "{} in ({} cached) · {} out tokens",
            n(input),
            n(cached),
            n(output)
        ),
        (false, false) => format!("{} in · {} out tokens", n(input), n(output)),
    }
}

pub fn goal_running() -> &'static str {
    pick("Hedef çalışıyor", "Goal in progress")
}

pub fn goal_paused() -> &'static str {
    pick("Hedef duraklatıldı", "Goal paused")
}

pub fn goal_step(n: u64, max: u64) -> String {
    if tr() {
        format!("{n}/{max} iterasyon")
    } else {
        format!("iteration {n} of {max}")
    }
}

pub fn goal_pause() -> &'static str {
    pick("Duraklat", "Pause")
}

pub fn goal_resume() -> &'static str {
    pick("Devam", "Resume")
}

pub fn goal_stop() -> &'static str {
    pick("Durdur", "Stop")
}

pub fn goal_went_on(step: &str) -> String {
    if tr() {
        format!("Hedefe devam ediliyor ({step})")
    } else {
        format!("Going on toward the goal ({step})")
    }
}

pub fn goal_ended(how: &str) -> &'static str {
    match how {
        "done" => pick("Hedef tamamlandı.", "Goal reached."),
        "blocked" => pick(
            "Hedef durdu: kullanıcı girdisi bekleniyor.",
            "Goal stopped: it needs your input.",
        ),
        "maxIter" => pick(
            "Hedef iterasyon sınırına ulaştı ve durduruldu.",
            "Goal reached its iteration limit and was stopped.",
        ),
        _ => pick("Hedef durduruldu.", "Goal stopped."),
    }
}

pub fn side_chat() -> &'static str {
    pick("Yan sohbet", "Side chat")
}

pub fn side_chat_tip() -> &'static str {
    pick(
        "Ana işi bölmeden seçili metin hakkında ayrı sor",
        "Ask about the selected text apart, without interrupting the work",
    )
}

pub fn side_open() -> &'static str {
    pick("Yan sohbet aç", "Open a side chat")
}

pub fn side_read_only() -> &'static str {
    pick(
        "Salt okunur · ana işi etkilemez",
        "Read-only · leaves the work alone",
    )
}

pub fn side_promote() -> &'static str {
    pick("Ayrı sohbet olarak aç", "Open as a chat of its own")
}

pub fn close() -> &'static str {
    pick("Kapat", "Close")
}

pub fn side_empty() -> &'static str {
    pick(
        "Bu sohbetin şimdiye kadarki bağlamı yan sohbette. Ana işi bölmeden sor; dosya değiştirmez, komut çalıştırmaz.",
        "The side chat has this chat's context so far. Ask without interrupting the work; it changes no file and \
         runs no command.",
    )
}

pub fn side_thinking() -> &'static str {
    pick("Yanıtlanıyor…", "Answering…")
}

pub fn side_placeholder() -> &'static str {
    pick(
        "Ana işi bölmeden sor…",
        "Ask without interrupting the work…",
    )
}
