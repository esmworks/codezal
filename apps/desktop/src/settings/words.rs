//! The settings screen's words, Turkish when that is the locale and English otherwise, as the rest of the window.

pub(super) fn tr() -> bool {
    opencode_i18n::locale().id() == "tr"
}

pub(super) fn pick(tr_text: &'static str, en: &'static str) -> &'static str {
    if tr() { tr_text } else { en }
}

/// Upper case as the language writes it: Turkish keeps the dot on a capital i.
pub fn upper(text: &str) -> String {
    if tr() {
        text.replace('i', "İ").to_uppercase()
    } else {
        text.to_uppercase()
    }
}

pub fn settings() -> &'static str {
    pick("Ayarlar", "Settings")
}

pub fn settings_menu() -> &'static str {
    pick("Ayarlar…", "Settings…")
}

pub fn back() -> &'static str {
    pick("Uygulamaya dön", "Back to app")
}

pub fn search() -> &'static str {
    pick("Ayarlarda ara…", "Search settings…")
}

pub fn nothing_found() -> &'static str {
    pick("Eşleşen ayar yok.", "No matching settings.")
}

// Groups and pages.

pub fn group_prefs() -> &'static str {
    pick("Tercihler", "Preferences")
}

pub fn group_manage() -> &'static str {
    pick("Yönetim", "Manage")
}

pub fn group_archive() -> &'static str {
    pick("Arşiv", "Archive")
}

pub fn page_general() -> &'static str {
    pick("Genel", "General")
}

pub fn page_shortcuts() -> &'static str {
    pick("Klavye kısayolları", "Keyboard shortcuts")
}

pub fn page_personal() -> &'static str {
    pick("Kişiselleştirme", "Personalization")
}

pub fn page_model() -> &'static str {
    pick("Model", "Model")
}

pub fn page_connection() -> &'static str {
    pick("Bağlantı", "Connection")
}

pub fn page_diagnostics() -> &'static str {
    pick("Tanılama", "Diagnostics")
}

pub fn page_archive() -> &'static str {
    pick("Arşivlenmiş görevler", "Archived tasks")
}

/// Words a search also finds a page by, besides its name.
pub fn keywords(page: super::Page) -> &'static str {
    use super::Page::*;
    match page {
        General => pick(
            "tema görünüm açık koyu sistem dil başlangıç oturum açılış uyanık uyku bildirim haber başlık sohbet",
            "theme appearance light dark system language startup login awake sleep notification alert title chat",
        ),
        Shortcuts => pick("kısayol tuş klavye", "shortcut key keyboard hotkey"),
        Personal => pick(
            "talimat agents.md proje yapılandırma config selamlama öneri kart ana ekran",
            "instructions agents.md project configuration config greeting suggestion cards home",
        ),
        Model => pick(
            "model düşünme varsayılan seviye izin kip mod danışman",
            "model thinking default reasoning level permission mode advisor",
        ),
        Connection => pick(
            "sağlayıcı anahtar yedek api giriş çıkış anthropic openai openrouter web arama searxng",
            "provider key spare api login logout anthropic openai openrouter web search searxng",
        ),
        Services => pick(
            "servis mcp sunucu bağlayıcı araç",
            "service mcp server connector tool",
        ),
        Agents => pick("ajan alt ajan subagent görev", "agent subagent task"),
        Memory => super::memory::words::keywords(),
        Skills => super::skills::words::keywords(),
        Usage => super::usage::words::keywords(),
        Diagnostics => pick(
            "sürüm günlük klasör ev hata tur ayrıntı token süre güncelleme",
            "version log folder home debug turn details tokens timing update",
        ),
        Archive => pick(
            "arşiv geri al sil eski sohbet",
            "archive restore delete old chat",
        ),
    }
}

// General.

pub fn app() -> &'static str {
    pick("Uygulama", "App")
}

pub fn appearance() -> &'static str {
    pick("Görünüm", "Appearance")
}

pub fn appearance_about() -> &'static str {
    pick("Uygulamanın temasını seç", "Choose the app's theme")
}

pub fn theme_name(t: super::prefs::Theme) -> &'static str {
    use super::prefs::Theme::*;
    match t {
        Light => pick("Açık", "Light"),
        Dark => pick("Koyu", "Dark"),
        System => pick("Sistem", "System"),
    }
}

pub fn startup() -> &'static str {
    pick("Başlangıçta çalıştır", "Open at login")
}

pub fn startup_about() -> &'static str {
    pick(
        "Oturum açtığında uygulamayı otomatik başlat",
        "Start the app when you log in",
    )
}

pub fn startup_unbundled() -> &'static str {
    pick(
        "Yalnızca paketlenmiş uygulamada kullanılabilir",
        "Available only in the packaged app",
    )
}

pub fn startup_approval() -> &'static str {
    pick(
        "Sistem Ayarları → Giriş Öğeleri'nde onay bekliyor",
        "Waiting for approval in System Settings → Login Items",
    )
}

pub fn keep_awake() -> &'static str {
    pick("Bilgisayarı uyanık tut", "Keep the computer awake")
}

pub fn keep_awake_about() -> &'static str {
    pick(
        "Ajan çalışırken sistem boşta uyumasın; ekran yine kapanabilir, kapağı kapatmak uyutur",
        "Don't let the system idle-sleep while the agent works; the display can still turn off, and closing the lid still sleeps",
    )
}

pub fn notify() -> &'static str {
    pick("Bildirimler", "Notifications")
}

pub fn notify_about() -> &'static str {
    pick(
        "Bir sohbetin turu bitince ya da onay beklediğinde haber ver; pencere öndeyse köşede, arkadaysa sistem bildirimiyle",
        "Tell me when a chat's turn ends or it waits for approval: in the window's corner when it is in front, as a system notification when it is not",
    )
}

pub fn language() -> &'static str {
    pick("Dil", "Language")
}

pub fn language_about() -> &'static str {
    pick("Uygulama dilini seç", "Choose the app's language")
}

pub fn language_system() -> &'static str {
    pick("Sistem dili", "System language")
}

// Shortcuts.

pub fn shortcuts_window() -> &'static str {
    pick("Pencere", "Window")
}

pub fn shortcuts_chat() -> &'static str {
    pick("Sohbet", "Chat")
}

pub fn new_chat() -> &'static str {
    pick("Yeni sohbet", "New chat")
}

pub fn add_project() -> &'static str {
    pick("Proje ekle", "Add project")
}

pub fn search_chats() -> &'static str {
    pick("Sohbetlerde ara", "Search chats")
}

pub fn open_settings() -> &'static str {
    pick("Ayarlar", "Settings")
}

pub fn sidebar() -> &'static str {
    pick("Kenar çubuğunu aç / kapat", "Open or close the sidebar")
}

pub fn find_in_chat() -> &'static str {
    pick("Sohbette bul", "Find in chat")
}

pub fn side_panel() -> &'static str {
    pick("Sağ paneli aç / kapat", "Open or close the side panel")
}

pub fn show_changes() -> &'static str {
    pick("Değişiklikler", "Changes")
}

pub fn terminal() -> &'static str {
    pick("Terminal", "Terminal")
}

pub fn send() -> &'static str {
    pick("Gönder", "Send")
}

pub fn newline() -> &'static str {
    pick("Satır ekle", "New line")
}

pub fn shortcuts_fixed() -> &'static str {
    pick(
        "Kısayollar şimdilik değiştirilemiyor.",
        "Shortcuts can't be changed yet.",
    )
}

// Personalization.

pub fn instructions() -> &'static str {
    pick("Talimatlar", "Instructions")
}

pub fn global_instructions() -> &'static str {
    pick("Genel talimatlar", "Global instructions")
}

pub fn global_instructions_about(path: &str) -> String {
    if tr() {
        format!("Her yeni oturumun başına eklenir; {path} dosyasında durur. Kısa tut.")
    } else {
        format!("Added to the start of every new session; kept in {path}. Keep it short.")
    }
}

pub fn instructions_placeholder() -> &'static str {
    pick(
        "Örn. Bana Türkçe cevap ver. Testleri yalnızca değişen dosyalar için çalıştır.",
        "E.g. Answer in English. Run tests only for the files you change.",
    )
}

pub fn project_instructions() -> &'static str {
    pick("Proje talimatları", "Project instructions")
}

pub fn project_instructions_about(path: &str) -> String {
    if tr() {
        format!("{path} içindeki AGENTS.md (yoksa CLAUDE.md) okunur")
    } else {
        format!("Read from AGENTS.md (else CLAUDE.md) in {path}")
    }
}

pub fn configuration() -> &'static str {
    pick("Yapılandırma", "Configuration")
}

pub fn global_config() -> &'static str {
    pick("Genel ayar dosyası", "Global settings file")
}

pub fn global_config_about() -> &'static str {
    pick(
        "Sağlayıcılar, izinler, MCP sunucuları ve hook'lar; değişiklik yeni başlatmada geçerli olur",
        "Providers, permissions, MCP servers and hooks; changes apply from the next start",
    )
}

pub fn project_config() -> &'static str {
    pick("Proje ayar dosyası", "Project settings file")
}

pub fn project_config_about(path: &str) -> String {
    if tr() {
        format!("{path}: bu projede model, düşünme ve izin kipi")
    } else {
        format!("{path}: model, thinking and permission mode for this project")
    }
}

pub fn behavior() -> &'static str {
    pick("Ana ekran", "Home screen")
}

pub fn greet() -> &'static str {
    pick("Selamlama göster", "Show a greeting")
}

pub fn greet_about() -> &'static str {
    pick(
        "Ana ekranda günün saatine göre selam",
        "Greet by the time of day on the home screen",
    )
}

pub fn cards() -> &'static str {
    pick("Öneri kartları", "Suggestion cards")
}

pub fn cards_about() -> &'static str {
    pick(
        "Ana ekranda hazır görev şablonları",
        "Ready-made tasks on the home screen",
    )
}

// Model.

pub fn defaults() -> &'static str {
    pick("Yeni sohbetler için", "For new chats")
}

pub fn model() -> &'static str {
    pick("Model", "Model")
}

pub fn model_about() -> &'static str {
    pick(
        "Yeni sohbetlerin kullandığı model; açık sohbetler kendi modeliyle sürer",
        "The model new chats use; open chats keep their own",
    )
}

pub fn thinking() -> &'static str {
    pick("Düşünme seviyesi", "Thinking level")
}

pub fn thinking_about() -> &'static str {
    pick(
        "Model yanıt vermeden önce ne kadar düşünsün",
        "How much the model thinks before it answers",
    )
}

pub fn loading() -> &'static str {
    pick("Yükleniyor…", "Loading…")
}

pub fn no_models() -> &'static str {
    pick(
        "Kullanılabilir model yok; önce Bağlantı'dan bir sağlayıcı bağla.",
        "No models available; connect a provider under Connection first.",
    )
}

// Connection.

pub fn providers() -> &'static str {
    pick("Sağlayıcılar", "Providers")
}

pub fn connect() -> &'static str {
    pick("Bağlan", "Connect")
}

pub fn disconnect() -> &'static str {
    pick("Bağlantıyı kes", "Disconnect")
}

pub fn disconnect_all() -> &'static str {
    pick("Yedeklerle birlikte kes", "Disconnect with spares")
}

pub fn add_spare() -> &'static str {
    pick("Yedek ekle", "Add spare")
}

pub fn spare_placeholder() -> &'static str {
    pick(
        "Yedek anahtar: limit dolunca sırayla denenir",
        "Spare key, tried in turn when the limit is reached",
    )
}

pub fn spare_key(n: usize) -> String {
    if tr() {
        format!("Yedek anahtar {n}")
    } else {
        format!("Spare key {n}")
    }
}

pub fn spares(n: usize) -> String {
    match (tr(), n) {
        (true, _) => format!("{n} yedek"),
        (false, 1) => "1 spare".to_owned(),
        (false, _) => format!("{n} spares"),
    }
}

pub fn save() -> &'static str {
    pick("Kaydet", "Save")
}

pub fn cancel() -> &'static str {
    pick("Vazgeç", "Cancel")
}

pub fn checking() -> &'static str {
    pick("Denetleniyor…", "Checking…")
}

pub fn key_placeholder() -> &'static str {
    pick("API anahtarını yapıştır", "Paste the API key")
}

pub fn active() -> &'static str {
    pick("Etkin", "Active")
}

/// Where a provider's key comes from.
pub fn key_source(source: &str, env: &str) -> String {
    match source {
        "saved" => pick("Anahtar kayıtlı", "Key saved").to_owned(),
        "env" => {
            if tr() {
                format!("Anahtar {env} ortam değişkeninden")
            } else {
                format!("Key from the {env} environment variable")
            }
        }
        "client" => pick("Anahtar bu oturumdan", "Key from this session").to_owned(),
        "free" => pick("Anahtar gerekmiyor", "Needs no key").to_owned(),
        _ => pick("Bağlı değil", "Not connected").to_owned(),
    }
}

// Connection › Subscriptions.

pub fn subscriptions() -> &'static str {
    pick("Abonelikler", "Subscriptions")
}

pub fn other_agents() -> &'static str {
    pick("Diğer ajanlar", "Other agents")
}

pub fn use_it() -> &'static str {
    pick("Varsayılan yap", "Make default")
}

pub fn in_use() -> &'static str {
    pick("Varsayılan", "Default")
}

pub fn signs_in_with(via: &str) -> String {
    if tr() {
        format!("{via} ile oturum açar; kendi aboneliğin kullanılır")
    } else {
        format!("Signs in with {via}; your own subscription is used")
    }
}

pub fn not_installed(via: &str, install: &str, sign_in: &str) -> String {
    if tr() {
        format!("{via} kurulu değil. Kurmak için: {install}, sonra bir kez {sign_in} ile oturum aç")
    } else {
        format!(
            "{via} is not installed. Install it with: {install}, then sign in once with {sign_in}"
        )
    }
}

pub fn agent_of_config() -> &'static str {
    pick(
        "Yapılandırma dosyasındaki bir ajan",
        "An agent of the config file",
    )
}

pub fn program_missing() -> &'static str {
    pick("Programı bulunamadı", "Its program is not found")
}

pub fn codezal_own() -> &'static str {
    pick(
        "Kendi sağlayıcılarıyla, API anahtarlarınla",
        "Its own providers, with your API keys",
    )
}

pub fn default_agent() -> &'static str {
    pick(
        "Yeni sohbetler varsayılan ajanla başlar; ana ekranın model listesinde seçilen ajan da varsayılan olur. Her sohbet başladığı ajanda kalır.",
        "New chats start on the default agent; one picked in the home screen's model list becomes the default too. Each chat stays on the agent it started on.",
    )
}

// Connection › Other provider.

pub fn other_provider() -> &'static str {
    pick("Başka sağlayıcı", "Other provider")
}

pub fn other_address() -> &'static str {
    pick("Kendi adresin", "Your own address")
}

pub fn other_about() -> &'static str {
    pick(
        "OpenAI ya da Anthropic uyumlu bir API: vLLM, Ollama, LM Studio, ağ geçitleri",
        "An OpenAI or Anthropic compatible API: vLLM, Ollama, LM Studio, gateways",
    )
}

pub fn add() -> &'static str {
    pick("Ekle", "Add")
}

pub fn api_kind() -> &'static str {
    pick("API türü", "Kind of API")
}

pub fn openai_compatible() -> &'static str {
    pick("OpenAI uyumlu", "OpenAI compatible")
}

pub fn anthropic_compatible() -> &'static str {
    pick("Anthropic uyumlu", "Anthropic compatible")
}

pub fn address() -> &'static str {
    pick("Adres", "Address")
}

pub fn name() -> &'static str {
    pick("Ad", "Name")
}

pub fn other_name_hint() -> &'static str {
    pick("Listelerde görünen adı", "The name the lists give it")
}

pub fn api_key() -> &'static str {
    pick("API anahtarı", "API key")
}

pub fn other_key_hint() -> &'static str {
    pick(
        "İstemiyorsa boş bırak; yerel sunucu çoğu zaman istemez",
        "Leave empty if it asks for none; a local server often doesn't",
    )
}

pub fn other_about_check() -> &'static str {
    pick(
        "Adres, /chat ya da /messages'tan önceki kısımdır. Sağlayıcı modellerini söyleyene dek hiçbir şey kaydedilmez.",
        "The address is the part before /chat or /messages. Nothing is kept until the provider answers with its models.",
    )
}

pub fn address_scheme() -> &'static str {
    pick(
        "Adres https:// ya da http:// ile başlayan tam bir adres olmalı",
        "The address is a whole one, starting with https:// or http://",
    )
}

pub fn asking_models(address: &str) -> String {
    if tr() {
        format!("{address} adresine modelleri soruluyor…")
    } else {
        format!("Asking {address} for its models…")
    }
}

pub fn added(name: &str) -> String {
    if tr() {
        format!("{name} eklendi")
    } else {
        format!("{name} was added")
    }
}

pub fn remove() -> &'static str {
    pick("Kaldır", "Remove")
}

pub fn remove_confirm() -> &'static str {
    pick("Anahtarıyla kaldır", "Remove with its key")
}

pub fn remove_in_use(name: &str) -> String {
    if tr() {
        format!("{name} kaldırılamadı: modeli kullanımda; önce başka bir model seç")
    } else {
        format!("{name} was not removed: its model is in use; choose another model first")
    }
}

pub fn removed(name: &str) -> String {
    if tr() {
        format!("{name} ve anahtarı kaldırıldı")
    } else {
        format!("Removed {name} and its key")
    }
}

pub fn keys_file() -> &'static str {
    pick("Anahtar dosyası", "Key file")
}

pub fn keys_file_about(path: &str) -> String {
    if tr() {
        format!(
            "Kaydedilen anahtarlar {path} dosyasında, yalnızca senin okuyabileceğin biçimde durur"
        )
    } else {
        format!("Saved keys are kept in {path}, readable only by you")
    }
}

// Diagnostics.

pub fn environment() -> &'static str {
    pick("Ortam", "Environment")
}

pub fn agent_version() -> &'static str {
    pick("codezal sürümü", "codezal version")
}

pub fn window_version() -> &'static str {
    pick("Masaüstü sürümü", "Desktop version")
}

pub fn agent_program() -> &'static str {
    pick("codezal programı", "codezal program")
}

pub fn home_folder() -> &'static str {
    pick("codezal klasörü", "codezal folder")
}

pub fn home_folder_about() -> &'static str {
    pick(
        "Oturumlar, ayarlar ve anahtarlar burada",
        "Sessions, settings and keys live here",
    )
}

pub fn agent_log() -> &'static str {
    pick("Ajan günlüğü", "Agent log")
}

pub fn agent_log_about() -> &'static str {
    pick(
        "Pencerenin codezal ile konuşmasının kaydı",
        "What the window and codezal said to each other",
    )
}

pub fn open() -> &'static str {
    pick("Aç", "Open")
}

pub fn create() -> &'static str {
    pick("Oluştur", "Create")
}

pub fn reveal() -> &'static str {
    pick("Finder'da göster", "Show in Finder")
}

pub fn unknown() -> &'static str {
    pick("Bilinmiyor", "Unknown")
}

// Archive.

pub fn archived_chats() -> &'static str {
    pick("Arşivlenmiş sohbetler", "Archived chats")
}

pub fn archive_empty() -> &'static str {
    pick("Arşivde sohbet yok.", "No chats in the archive.")
}

pub fn restore() -> &'static str {
    pick("Geri al", "Restore")
}

pub fn delete() -> &'static str {
    pick("Sil", "Delete")
}

// Services.

pub fn page_services() -> &'static str {
    pick("Servisler", "Services")
}

pub fn servers() -> &'static str {
    pick("MCP sunucuları", "MCP servers")
}

pub fn no_servers() -> &'static str {
    pick(
        "Bu klasörde kullanılan MCP sunucusu yok.",
        "No MCP servers are used in this folder.",
    )
}

pub fn named_in(from: &str) -> String {
    if tr() {
        format!("tanım: {from}")
    } else {
        format!("named in {from}")
    }
}

pub fn sets_values(names: &str) -> String {
    if tr() {
        format!("ayarlar: {names} (değerleri gösterilmez)")
    } else {
        format!("sets {names} (values not shown)")
    }
}

pub fn signed_in() -> &'static str {
    pick("giriş yapıldı", "signed in")
}

pub fn not_used(why: &str) -> String {
    if tr() {
        format!("kullanılmıyor: {why}")
    } else {
        format!("not used: {why}")
    }
}

pub fn sign_out() -> &'static str {
    pick("Çıkış yap", "Sign out")
}

pub fn server_remove_confirm() -> &'static str {
    pick("Eminim, kaldır", "Yes, remove")
}

pub fn add_server() -> &'static str {
    pick("Başka bir sunucu ekle", "Add another server")
}

pub fn server_name() -> &'static str {
    pick("Ad", "Name")
}

pub fn server_target() -> &'static str {
    pick("Program ya da adres", "Program or address")
}

pub fn server_target_hint() -> &'static str {
    pick(
        "npx -y @modelcontextprotocol/server-filesystem . ya da https://…/mcp",
        "npx -y @modelcontextprotocol/server-filesystem . or https://…/mcp",
    )
}

pub fn server_values() -> &'static str {
    pick("Değişkenler ya da başlıklar", "Variables or headers")
}

pub fn server_values_hint() -> &'static str {
    pick(
        "AD=değer, AD2=değer (isteğe bağlı)",
        "NAME=value, NAME2=value (optional)",
    )
}

pub fn server_needs_name() -> &'static str {
    pick("Sunucuya bir ad verin.", "Give the server a name.")
}

pub fn server_needs_target() -> &'static str {
    pick(
        "Bir program ya da https:// ile başlayan bir adres yazın.",
        "Type a program, or an address starting with https://.",
    )
}

pub fn server_bad_values() -> &'static str {
    pick(
        "Değişkenleri AD=değer biçiminde, virgülle ayırarak yazın.",
        "Write the values as NAME=value, separated by commas.",
    )
}

pub fn adding() -> &'static str {
    pick("Ekleniyor…", "Adding…")
}

pub fn server_added() -> &'static str {
    pick(
        "Sunucu eklendi; yeni sohbetlerde başlar.",
        "The server was added; new chats start it.",
    )
}

pub fn servers_about() -> &'static str {
    pick(
        "Buradan eklenenler codezal'ın mcp.json dosyasında durur ve yeni sohbetlerde başlar. Giriş isteyen bir sunucu için terminalde codezal mcp login <ad> çalıştırın.",
        "Servers added here are kept in codezal's mcp.json and start in new chats. For a server that asks you to sign in, run codezal mcp login <name> in a terminal.",
    )
}

// Agents.

pub fn page_agents() -> &'static str {
    pick("Ajanlar", "Agents")
}

pub fn subagents() -> &'static str {
    pick("Alt ajanlar", "Subagents")
}

pub fn agent_model(model: &str) -> String {
    format!("model: {model}")
}

pub fn agent_tools(tools: &str) -> String {
    if tr() {
        format!("araçlar: {tools}")
    } else {
        format!("tools: {tools}")
    }
}

pub fn built_in() -> &'static str {
    pick("Yerleşik", "Built in")
}

pub fn subagents_about() -> &'static str {
    pick(
        "Model bir işi bu ajanlardan birine verebilir. Yeni bir ajan, projenin ya da ev klasörünüzün .agents/agents (ya da .claude/agents) klasörüne konan, açıklaması olan bir Markdown dosyasıdır.",
        "The model can hand a task to one of these agents. A new one is a Markdown file with a description, put in .agents/agents (or .claude/agents) in the project or your home folder.",
    )
}

pub fn replies() -> &'static str {
    pick("Yanıtlar", "Replies")
}

pub fn details() -> &'static str {
    pick("Tur ayrıntıları", "Turn details")
}

pub fn details_about() -> &'static str {
    pick(
        "Her bitmiş turun altında ilk çıktıya kadar geçen süre, araç çağrıları ve ajanın saydığı tokenlar yazar.",
        "Under each finished turn: the time to its first output, its tool calls and the tokens the agent counted.",
    )
}
