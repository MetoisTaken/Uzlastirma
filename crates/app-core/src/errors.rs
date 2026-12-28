//! Kullanıcının çözebileceği hata nedenlerini tek yerde eşler ve teknik ayrıntıyı
//! kişisel veri taşımayan bir günlük satırına yazar.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

const LOG_NAME: &str = "hata-gunlugu.txt";
const LOG_LIMIT: u64 = 256 * 1024;

/// Teknik hata metnini kullanıcının anlayacağı kısa nedene çevirir.
pub(crate) fn failure_reason(detail: &str) -> Option<&'static str> {
    let text = detail.to_lowercase();
    // Windows iletileri sistem dilinde gelir; numara dilden bağımsızdır.
    let code = text.split("os error ").nth(1).and_then(|rest| {
        rest.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u32>().ok()
    });
    match code {
        Some(39 | 112) => return Some("Diskte yer kalmadı."),
        Some(32 | 33) => return Some("Dosya başka bir programda açık."),
        Some(5 | 19) => return Some("Dosyaya yazma izni yok veya dosya salt okunur."),
        _ => {}
    }
    if text.contains("diskte yer kalmadı")
        || text.contains("yeterli yer yok")
        || text.contains("disk full")
        || text.contains("no space")
        || text.contains("database or disk is full")
    {
        return Some("Diskte yer kalmadı.");
    }
    if text.contains("kayıt dosyası") && (text.contains("kilitli") || text.contains("kullanıyor") || text.contains("locked") || text.contains("busy")) {
        return Some("Kayıt dosyası kilitli.");
    }
    if text.contains("dosya açık veya salt okunur") {
        return Some("Dosya başka bir programda açık veya salt okunur.");
    }
    if text.contains("başka bir programda açık")
        || text.contains("başka bir program")
        || text.contains("sharing violation")
        || text.contains("lock violation")
        || text.contains("used by another process")
        || text.contains("kullanımda")
    {
        return Some("Dosya başka bir programda açık.");
    }
    if text.contains("yazma izni yok")
        || text.contains("salt okunur")
        || text.contains("readonly")
        || text.contains("read-only")
        || text.contains("permission denied")
        || text.contains("access denied")
        || text.contains("erişim engellendi")
    {
        return Some("Dosyaya yazma izni yok veya dosya salt okunur.");
    }
    None
}

/// Hatanın bizim yazdığımız açıklaması. Kural: açıklama Türkçe tam cümledir, teknik ayrıntı
/// yalnız sondaki parantezde durur ("Disk okunamadı. (disk I/O error)"). Buna uymayan metin
/// sistemden veya kitaplıktan gelmiştir ve gösterilmez.
pub(crate) fn explanation(detail: &str) -> Option<&str> {
    if detail.contains("os error") {
        return None;
    }
    let text = match detail.find(". (") {
        Some(index) => &detail[..=index],
        None => detail.trim_end(),
    };
    let sentence = text.ends_with('.') && !text.starts_with(char::is_lowercase);
    let turkish = text.contains(['ı', 'ğ', 'ş', 'ç', 'ö', 'ü', 'İ', 'Ş', 'Ç', 'Ö', 'Ü']);
    (sentence && turkish && !text.contains(['\\', '/', '(', '"', '\n'])).then_some(text)
}

pub(crate) fn failure_message(label: &str, detail: &str) -> String {
    let label = label.trim_end_matches('.');
    match explanation(detail).or_else(|| failure_reason(detail)) {
        Some(reason) => format!("{label}. {reason}"),
        None => format!("{label}."),
    }
}

/// Teknik ayrıntıyı tarih ve işlem adıyla `hata-gunlugu.txt` dosyasına ekler.
/// Dosya adları, uzun sayılar, T.C./telefon/IBAN benzeri değerler ve yollar yazılmaz.
pub(crate) fn log_failure(base_dir: &Path, operation: &str, detail: &str) {
    let path = base_dir.join(LOG_NAME);
    let reason = failure_reason(detail);
    let detail = sanitize(detail);
    let line = match reason {
        Some(reason) => format!(
            "{} · {} · {} · {}\r\n",
            chrono::Local::now().format("%d.%m.%Y %H:%M:%S"),
            operation,
            reason,
            detail
        ),
        None => format!(
            "{} · {} · {}\r\n",
            chrono::Local::now().format("%d.%m.%Y %H:%M:%S"),
            operation,
            detail
        ),
    };
    let too_big = fs::metadata(&path)
        .map(|meta| meta.len().saturating_add(line.len() as u64) > LOG_LIMIT)
        .unwrap_or(false);
    if too_big {
        let _ = fs::write(&path, []);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = file.write_all(line.as_bytes());
    }
}

const EXTENSIONS: [&str; 7] = [".docx", ".pdf", ".zip", ".db", ".json", ".txt", ".tmp"];

/// Yol ve belge adı boşluk içerebilir; ileti parçalarına ayrılıp ad geçen parçadaki yer bütün
/// olarak gizlenir. Nerede bittiği anlaşılmıyorsa parçanın sonuna kadar gizlenir.
fn hide_paths(detail: &str) -> String {
    let mut output = String::new();
    let mut rest = detail;
    while !rest.is_empty() {
        let end = segment_end(rest);
        output.push_str(&hide_segment(&rest[..end]));
        let next = rest[end..].chars().next().map_or(0, char::len_utf8);
        output.push_str(&rest[end..end + next]);
        rest = &rest[end + next..];
    }
    output
}

/// Parçanın bittiği yer: ayraç, ": ", " (os error" veya yol dışında cümle sonu.
fn segment_end(text: &str) -> usize {
    for (index, c) in text.char_indices() {
        let rest = &text[index..];
        let sentence = (rest.starts_with(". ") || rest.starts_with(", ")) && !is_path(&text[..index]);
        if "|\";<>\n".contains(c) || rest.starts_with(": ") || rest.starts_with(" (os error") || sentence {
            return index;
        }
    }
    text.len()
}

/// "I/O" veya "2026/15" yol değildir; eğik çizginin iki yanında da en az iki harf aranır.
fn is_path(text: &str) -> bool {
    let letters = |mut chars: Box<dyn Iterator<Item = char> + '_>| (0..2).all(|_| chars.next().is_some_and(char::is_alphabetic));
    text.contains('\\') || text.contains(":/") || text.match_indices('/').any(|(index, _)| {
        letters(Box::new(text[..index].chars().rev())) && letters(Box::new(text[index + 1..].chars()))
    })
}

fn hide_segment(segment: &str) -> String {
    // Türkçe büyük İ küçülünce bayt sayısı değişir; yer hesabı için yalnız ASCII küçültülür.
    let lower = segment.to_ascii_lowercase();
    let name_end = EXTENSIONS
        .iter()
        .filter_map(|ext| lower.rfind(ext).map(|index| index + ext.len()))
        .max();
    if !is_path(segment) && name_end.is_none() {
        return segment.to_string();
    }
    let drive = segment.find(":\\").and_then(|index| {
        let start = index.checked_sub(1)?;
        segment.is_char_boundary(start).then_some(start)
    });
    let start = drive.or_else(|| segment.find("\\\\")).unwrap_or_else(|| segment.len() - segment.trim_start().len());
    let end = name_end.filter(|end| *end > start).unwrap_or(segment.len());
    format!("{}[gizli]{}", &segment[..start], &segment[end..])
}

/// Günlük veya çökme kaydına yazılacak teknik ayrıntıdaki yol, dosya adı, T.C., telefon,
/// IBAN ve e-posta benzeri kişisel verileri `[gizli]` ile maskeler.
pub fn sanitize_log_detail(detail: &str) -> String {
    sanitize(detail)
}

fn sanitize(detail: &str) -> String {
    let detail = hide_paths(detail);
    let mut parts = Vec::new();
    for token in detail.split_whitespace() {
        let lower = token.to_lowercase();
        let digits = token.chars().filter(|c| c.is_ascii_digit()).count();
        let secret = token.contains('/')
            || token.contains('\\')
            || token.contains('@')
            || digits >= 7
            || (lower.starts_with("tr") && digits >= 10)
            || EXTENSIONS.iter().any(|ext| lower.contains(ext));
        if secret {
            parts.push("[gizli]");
        } else {
            parts.push(token);
        }
    }
    parts.join(" ").chars().take(400).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nedenler_tek_yerde_eslenir_ve_gizli_bilgi_yazilmaz() {
        assert_eq!(
            failure_reason("Diskte yer kalmadı. (disk full)"),
            Some("Diskte yer kalmadı.")
        );
        assert_eq!(
            failure_reason("Kayıt dosyasına yazma izni yok. (readonly database)"),
            Some("Dosyaya yazma izni yok veya dosya salt okunur.")
        );
        assert_eq!(
            failure_reason("Teklif-Formu-Ayşe-Deneme.docx başka bir programda açık. Kapatıp yeniden deneyin."),
            Some("Dosya başka bir programda açık.")
        );
        assert_eq!(
            failure_reason("Kayıt dosyasını başka bir program kullanıyor. (database is locked)"),
            Some("Kayıt dosyası kilitli.")
        );
        assert_eq!(
            failure_message("Dosya kaydedilemedi", "Diskte yer kalmadı."),
            "Dosya kaydedilemedi. Diskte yer kalmadı."
        );
        assert_eq!(
            failure_reason("İşlem dosyaya erişemiyor. (os error 32)"),
            Some("Dosya başka bir programda açık.")
        );
        assert_eq!(failure_reason("Ağ yolu bulunamadı. (os error 53)"), None);
        assert_eq!(failure_reason("disk I/O error"), None);
        let clean = sanitize(
            "C:\\Gizli\\Teklif-Formu-Ayşe-Deneme.docx 12345678901 TR330006100519786457841326 disk dolu",
        );
        assert!(!clean.contains("Ayşe"));
        assert!(!clean.contains("12345678901"));
        assert!(!clean.contains("TR330"));
        assert!(clean.contains("disk dolu"));
    }

    #[test]
    fn gunluk_256_kb_uzayinca_eskisi_atilir() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(LOG_NAME);
        std::fs::write(&path, vec![b'x'; (LOG_LIMIT as usize) + 1]).unwrap();
        log_failure(dir.path(), "Dosya kaydetme", "Diskte yer kalmadı.");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("xxxx"));
        assert!(text.contains("Dosya kaydetme"));
        assert!(text.contains("Diskte yer kalmadı."));
        assert!(text.len() < 1024);
    }

    #[test]
    fn bosluklu_yol_ve_belge_adi_butunuyle_gizlenir() {
        for (detail, kept) in [
            (r"C:\Users\Ali Can Veli\Belgeler: Erişim engellendi. (os error 5)", "Erişim engellendi. (os error 5)"),
            (r"C:\Users\Ali Can Veli (os error 3)", "(os error 3)"),
            (r"C:\Dosyalar\Av. Ali Can Veli\Rapor (1).docx açılamadı", "açılamadı"),
            (r"\\sunucu\ortak\Ali Can Veli oluşturulamadı: disk dolu", "disk dolu"),
            (r"Yazılamadı: Dosyalar\Ali Can Veli\Teklif.pdf açılamadı", "Yazılamadı: [gizli] açılamadı"),
            ("Teklif-Formu-Ali Can Veli.docx başka bir programda açık.", "başka bir programda açık."),
            ("Belge kaydedilemedi. Teklif-Formu-Ali Can Veli.docx: disk dolu", "Belge kaydedilemedi. [gizli]: disk dolu"),
            ("Dosyalar/Ali Can Veli/Teklif Formu.docx bulunamadı", "bulunamadı"),
        ] {
            let clean = sanitize(detail);
            for name in ["Ali", "Can", "Veli"] {
                assert!(!clean.contains(name), "{detail} -> {clean}");
            }
            assert!(clean.contains(kept), "{detail} -> {clean}");
        }
        assert_eq!(sanitize("Kayıt dosyası kilitli. (database is locked)"), "Kayıt dosyası kilitli. (database is locked)");
        assert_eq!(sanitize("Yazılamadı: disk I/O error"), "Yazılamadı: disk [gizli] error");
    }

    #[test]
    fn kendi_aciklamamiz_gorunur_teknik_ayrinti_gorunmez() {
        for (detail, shown) in [
            ("Silinecek dosya bulunamadı.", Some("Silinecek dosya bulunamadı.")),
            ("Disk okunamadı veya diske yazılamadı. (disk I/O error)", Some("Disk okunamadı veya diske yazılamadı.")),
            ("no such table: Parties", None),
            ("FOREIGN KEY constraint failed", None),
            ("Erişim engellendi. (os error 5)", None),
            (r"C:\Belgeler\Ali oluşturulamadı.", None),
            (r"Şablon bulunamadı: C:\Belgeler\Şablon.docx", None),
            ("expected value at line 1 column 1", None),
        ] {
            assert_eq!(explanation(detail), shown, "{detail}");
        }
        assert_eq!(failure_message("Taraf silinemedi", "no such table: Parties"), "Taraf silinemedi.");
    }

    /// Kayıt ve yedek katmanının yazdığı her hata metni ekranda gösterilebilecek biçimdedir.
    #[test]
    fn kaynaktaki_her_hata_metni_gosterilebilir() {
        let mut count = 0;
        for source in [
            include_str!("../../persistence/src/store.rs"),
            include_str!("../../persistence/src/paths.rs"),
            include_str!("../../persistence/src/backup.rs"),
        ] {
            for text in source.split("Err(\"").skip(1).filter_map(|rest| rest.split('"').next()) {
                assert_eq!(explanation(text), Some(text));
                count += 1;
            }
        }
        assert!(count > 30, "{count}");
    }
}
