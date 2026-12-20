//! The words of the screens that speak to a new user, in English and Bahasa Indonesia.
//! The language is the `lang=id|en` setting; English when it is missing or unknown.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Id,
}

impl Lang {
    /// `"id"` or `"en"`; anything else is English.
    pub fn parse(code: &str) -> Lang {
        if code.trim() == "id" {
            Lang::Id
        } else {
            Lang::En
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Id => "id",
        }
    }
}

/// key, English, Bahasa Indonesia.
pub const TABLE: &[(&str, &str, &str)] = &[
    ("welcome.title", "Welcome to MooLux", "Selamat datang di MooLux"),
    ("welcome.intro", "A few quick choices to make this computer yours.", "Beberapa pilihan singkat agar komputer ini terasa milik Anda."),
    ("page.language", "Language", "Bahasa"),
    ("page.keyboard", "Keyboard", "Papan ketik"),
    ("page.wifi", "WiFi", "WiFi"),
    ("page.look", "Look", "Tampilan"),
    ("page.start", "Start", "Mulai"),
    ("language.ask", "Which language do you prefer?", "Bahasa apa yang Anda pilih?"),
    ("keyboard.ask", "Which keyboard layout do you type with?", "Tata letak papan ketik apa yang Anda pakai?"),
    ("wifi.ask", "Join a WiFi network (optional)", "Sambungkan ke jaringan WiFi (opsional)"),
    ("wifi.hint", "With a network cable, or to do it later, just press Next.", "Dengan kabel jaringan, atau untuk nanti, cukup tekan Lanjut."),
    ("wifi.now", "Now", "Saat ini"),
    ("wifi.none", "not connected", "tidak tersambung"),
    ("wifi.choose", "Choose a network...", "Pilih jaringan..."),
    ("look.layout", "Desktop layout", "Tata letak desktop"),
    ("look.classic", "Classic", "Klasik"),
    ("look.modern", "Modern", "Modern"),
    ("look.theme", "Theme", "Tema"),
    ("look.dark", "Dark", "Gelap"),
    ("look.light", "Light", "Terang"),
    ("start.ask", "How do you want to begin?", "Bagaimana Anda ingin memulai?"),
    ("start.try", "Try MooLux", "Coba MooLux"),
    ("start.install", "Install MooLux", "Pasang MooLux"),
    ("start.try.hint", "Nothing is changed on the computer's disks.", "Tidak ada yang diubah pada disk komputer."),
    ("start.install.hint", "Opens the guided installer.", "Membuka pemasang terpandu."),
    ("start.done", "Start using MooLux", "Mulai memakai MooLux"),
    ("start.done.hint", "Every choice here can be changed later in Settings.", "Semua pilihan di sini bisa diubah nanti di Pengaturan."),
    ("start.browser", "Get a full web browser", "Pasang peramban lengkap"),
    ("start.browser.hint", "Opens Software at Chromium; one more click installs it.", "Membuka Software di Chromium; satu klik lagi untuk memasangnya."),
    ("nav.next", "Next", "Lanjut"),
    ("nav.back", "Back", "Kembali"),
];

/// The text for `key` in `lang`; the key itself when it is unknown (so a gap shows up).
pub fn tr(lang: Lang, key: &str) -> &str {
    match TABLE.iter().find(|e| e.0 == key) {
        Some(e) if lang == Lang::Id => e.2,
        Some(e) => e.1,
        None => key,
    }
}

/// The language set in the user's settings text (`lang=id` on a line).
pub fn from_settings(text: &str) -> Lang {
    text.lines().find_map(|l| l.strip_prefix("lang=")).map_or(Lang::En, Lang::parse)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_exists_in_both_languages_and_keys_are_unique() {
        for (i, (key, en, id)) in TABLE.iter().enumerate() {
            assert!(!en.is_empty() && !id.is_empty(), "{} is empty", key);
            assert!(TABLE[i + 1..].iter().all(|e| e.0 != *key), "{} twice", key);
        }
        assert_eq!(tr(Lang::Id, "nav.next"), "Lanjut");
        assert_eq!(tr(Lang::En, "nav.next"), "Next");
        assert_eq!(tr(Lang::Id, "no.such.key"), "no.such.key");
    }

    #[test]
    fn the_language_comes_from_the_setting() {
        assert_eq!(from_settings("theme=dark\nlang=id\n"), Lang::Id);
        assert_eq!(from_settings("lang=en\n"), Lang::En);
        assert_eq!(from_settings("lang=xx\n"), Lang::En);
        assert_eq!(from_settings(""), Lang::En);
        assert_eq!(Lang::parse("id").code(), "id");
    }
}
