//! The words of the catalog of services on the Services page, apart from the rest of the settings' words.

use super::words::{pick, tr};

pub fn catalog() -> &'static str {
    pick("MCP destekleyen servisler", "Services with an MCP server")
}

pub fn catalog_search() -> &'static str {
    pick("Servislerde ara", "Search the services")
}

pub fn catalog_none() -> &'static str {
    pick(
        "Aramanıza uyan servis yok; adresini biliyorsanız aşağıdan ekleyin.",
        "No service matches; if you know its address, add it below.",
    )
}

pub fn featured() -> &'static str {
    pick("Öne çıkanlar", "Featured")
}

pub fn all() -> &'static str {
    pick("Tümü", "All")
}

pub fn service_added() -> &'static str {
    pick("Eklendi", "Added")
}

pub fn needs_app() -> &'static str {
    pick(
        "kendi OAuth uygulamanızı ister",
        "asks for an OAuth app of yours",
    )
}

pub fn own_app_about(redirect: &str) -> String {
    if tr() {
        format!(
            "Bu servis codezal'ın kendini kaydetmesine izin vermiyor. Servisin geliştirici sayfasında bir OAuth uygulaması oluşturun, yönlendirme adresi olarak tam olarak {redirect} yazın, sonra uygulamanın bilgilerini buraya girin."
        )
    } else {
        format!(
            "This service does not let codezal register itself. Make an OAuth app on the service's developer page, give it exactly {redirect} as its redirect address, then enter the app's details here."
        )
    }
}

pub fn open_app_page() -> &'static str {
    pick("Geliştirici sayfasını aç", "Open the developer page")
}

pub fn use_app_of(name: &str) -> String {
    if tr() {
        format!("{name} için girilen uygulamayı kullan")
    } else {
        format!("Use the app entered for {name}")
    }
}

pub fn client_id_hint() -> &'static str {
    "Client ID"
}

pub fn client_secret_hint() -> &'static str {
    "Client secret"
}

pub fn client_secret_optional_hint() -> &'static str {
    pick("Client secret (varsa)", "Client secret (if it has one)")
}

pub fn client_id_needed() -> &'static str {
    pick(
        "Önce uygulamanın Client ID'sini yazın.",
        "Type the app's client ID first.",
    )
}

pub fn client_secret_needed() -> &'static str {
    pick(
        "Bu servis uygulamanın Client secret'ını da ister.",
        "This service also needs the app's client secret.",
    )
}

pub fn needs_key() -> &'static str {
    pick("API anahtarı ister", "asks for an API key")
}

pub fn key_needed() -> &'static str {
    pick(
        "Önce servisin API anahtarını yazın.",
        "Type the service's API key first.",
    )
}

pub fn key_hint() -> &'static str {
    pick(
        "API anahtarı ya da erişim jetonu",
        "API key or access token",
    )
}

pub fn login_with(name: &str) -> String {
    if tr() {
        format!("giriş için terminalde: codezal mcp login {name}")
    } else {
        format!("to sign in, run in a terminal: codezal mcp login {name}")
    }
}

pub fn service_group(id: &str) -> &'static str {
    match id {
        "work" => pick("Çalışma", "Work"),
        "customers" => pick("Müşteri ve iletişim", "Customers and messaging"),
        "software" => pick("Yazılım ve web", "Software and web"),
        "creative" => pick("Tasarım ve medya", "Design and media"),
        _ => pick("Finans ve işletme", "Finance and business"),
    }
}

pub fn service_category(id: &str) -> &'static str {
    match id {
        "projects" => pick("Proje yönetimi", "Project management"),
        "docs" => pick("Belgeler ve dosyalar", "Documents and files"),
        "messaging" => pick("İletişim", "Messaging"),
        "meetings" => pick("Takvim ve toplantılar", "Calendar and meetings"),
        "design" => pick("Tasarım", "Design"),
        "dev" => pick("Geliştirme", "Development"),
        "monitoring" => pick("İzleme", "Monitoring"),
        "analytics" => pick("Analitik", "Analytics"),
        "sales" => pick("Satış ve CRM", "Sales and CRM"),
        "support" => pick("Müşteri desteği", "Customer support"),
        "marketing" => pick("Pazarlama", "Marketing"),
        "finance" => pick("Finans", "Finance"),
        "hr" => pick("İnsan kaynakları", "People"),
        "automation" => pick("Otomasyon", "Automation"),
        "web" => pick("Web ve arama", "Web and search"),
        _ => pick("Medya", "Media"),
    }
}
