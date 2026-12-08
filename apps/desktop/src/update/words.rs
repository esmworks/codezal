//! The words of the update card and of its line in the settings.

use crate::words::{pick, tr};

pub fn title() -> &'static str {
    pick("Yeni sürüm hazır", "A new version is out")
}

pub fn available(version: &str) -> String {
    if tr() {
        format!("Codezal {version} yayınlandı.")
    } else {
        format!("Codezal {version} is out.")
    }
}

pub fn download() -> &'static str {
    pick("İndir", "Download")
}

pub fn later() -> &'static str {
    pick("Sonra", "Later")
}

pub fn notes() -> &'static str {
    pick("Sürüm notları", "Release notes")
}

pub fn downloading() -> &'static str {
    pick("İndiriliyor…", "Downloading…")
}

pub fn ready() -> &'static str {
    pick(
        "İndirildi; yeniden başlatmaya hazır.",
        "Downloaded; ready to restart.",
    )
}

pub fn restart() -> &'static str {
    pick("Yeniden başlat", "Restart")
}

pub fn failed() -> &'static str {
    pick("Güncelleme başarısız", "The update failed")
}

pub fn retry() -> &'static str {
    pick("Yeniden dene", "Try again")
}

pub fn looking() -> &'static str {
    pick("Denetleniyor…", "Checking…")
}

pub fn up_to_date() -> &'static str {
    pick("Güncel", "Up to date")
}

pub fn not_yet() -> &'static str {
    pick("Henüz denetlenmedi", "Not checked yet")
}

pub fn disabled() -> &'static str {
    pick(
        "Geliştirme sürümünde güncelleme kapalı",
        "Updates are off in a development build",
    )
}

pub fn no_bundle() -> &'static str {
    pick(
        "Uygulama paketinden çalışmıyor",
        "Not running from an app bundle",
    )
}

pub fn no_app_in_image() -> &'static str {
    pick(
        "Disk görüntüsünde uygulama yok",
        "The disk image holds no app",
    )
}

pub fn other_signer() -> &'static str {
    pick(
        "İndirilen uygulamanın imzası bu uygulamanınkiyle eşleşmiyor",
        "The downloaded app is not signed by the same team as this one",
    )
}

pub fn section() -> &'static str {
    pick("Güncellemeler", "Updates")
}

pub fn check() -> &'static str {
    pick("Denetle", "Check")
}

pub fn auto() -> &'static str {
    pick(
        "Güncellemeleri kendiliğinden indir",
        "Download updates by themselves",
    )
}

pub fn auto_about() -> &'static str {
    pick(
        "Kapalıyken yeni sürüm yalnız duyurulur, indirmeyi sen başlatırsın. Kurulum yeniden başlatınca olur.",
        "When off, a new version is only announced and you start the download. It is put in place on restart.",
    )
}
