//! Otomatik yedek zamanı, artık temizliği ve yarım kalan geri yükleme.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{Duration, Utc};
use uzlastirma_persistence::{BackupService, Store};

fn write(path: PathBuf, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn hidden(base: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(base)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with('.') && name != ".uzlastirma-storage-id")
        .collect();
    names.sort();
    names
}

#[test]
fn ileri_tarihli_yedek_kaydi_otomatik_yedegi_durdurmaz() {
    let dir = tempfile::tempdir().unwrap();
    let backups = dir.path().join("Yedekler");
    let now = Utc::now();
    write(dir.path().join("Veriler/kayit.txt"), "örnek");
    write(backups.join("last-auto-backup.txt"), &(now + Duration::days(365)).to_rfc3339());
    let service = BackupService::new(dir.path().join("Veriler"), &backups, None);
    assert!(service.create_automatic_backup_if_due(now).is_some_and(|result| result.succeeded));
    // Kayıt düzelir; haftalık aralık yeniden işler.
    assert!(service.create_automatic_backup_if_due(now + Duration::days(6)).is_none());
    assert!(service.create_automatic_backup_if_due(now + Duration::days(8)).is_some());
}

#[test]
fn geri_yukleme_artiklari_silinir_eski_kayitlar_asla_silinmez() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();
    write(base.join("Veriler/kayit.txt"), "örnek");
    fs::create_dir_all(base.join(".Belgeler/Dosyalar")).unwrap();
    for name in [
        ".uzlastirma-restore-payload-1", ".Veriler-restore-1", ".Belgeler/.Dosyalar-restore-1",
        ".Veriler-previous-1", ".Belgeler/.Dosyalar-previous-1", ".Baska-restore-1",
    ] {
        write(base.join(name).join("icerik.txt"), "gizli");
    }
    let service = BackupService::new(base.join("Veriler"), base.join("Yedekler"), Some(&base.join(".Belgeler/Dosyalar")));
    assert!(service.create_automatic_backup_if_due(Utc::now()).unwrap().succeeded);
    assert_eq!(hidden(base), [".Baska-restore-1", ".Belgeler", ".Veriler-previous-1"]);
    assert_eq!(hidden(&base.join(".Belgeler")), [".Dosyalar-previous-1"]);
}

#[test]
fn gizli_dosyalar_yedekten_geri_yuklemeyi_engellemez() {
    let dir = tempfile::tempdir().unwrap();
    let (data, docs) = (dir.path().join("Veriler"), dir.path().join("Dosyalar"));
    drop(Store::open_portable(dir.path()).unwrap());
    let files = [data.join(".uzlastirma-theme"), docs.join("belge.txt")];
    let fill = |text: &str| {
        for file in &files {
            write(file.clone(), text);
            uzlastirma_persistence::hide(file);
        }
    };
    fill("yedekteki");
    let service = BackupService::new(&data, data.join("backups"), Some(&docs));
    let backup = service.create_automatic_backup_if_due(Utc::now()).unwrap();
    assert!(backup.succeeded);
    fill("sonraki");
    let archive = fs::read_dir(data.join("backups"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|e| e == "zip"))
        .unwrap();
    let restored = service.restore(&archive, &data, Some(&docs));
    assert!(restored.succeeded, "{:?}", restored.errors);
    for file in &files {
        assert_eq!(fs::read_to_string(file).unwrap(), "yedekteki", "{}", file.display());
    }
}

/// Eski hâlinde bir belgesi olan kurulum; `Veriler` içindeki "surum" eski ile yeniyi ayırır.
fn installation() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    drop(Store::open_portable(dir.path()).unwrap());
    // Konum kimliği ilk açılışta oluşur; yarım kalan işlem ilk kurulum sanılmamalıdır.
    write(dir.path().join(".uzlastirma-storage-id"), "0123456789abcdef0123456789abcdef");
    write(dir.path().join("Veriler/surum"), "eski");
    write(dir.path().join("Dosyalar/surum"), "eski");
    dir
}

/// Geri yüklemenin yeni verileri hazırladığı klasör.
fn stage(base: &Path, name: &str) -> PathBuf {
    let stage = base.join(format!(".{name}-restore-1"));
    write(stage.join("surum"), "yeni");
    stage
}

fn version(base: &Path, name: &str) -> String {
    fs::read_to_string(base.join(name).join("surum")).unwrap()
}

/// Geri yüklemenin yeniden adlandırma sırası; `steps` tanesi yapılıp kesilir.
fn interrupted_after(steps: usize) -> tempfile::TempDir {
    let dir = installation();
    let base = dir.path();
    let (data, documents) = (stage(base, "Veriler"), stage(base, "Dosyalar"));
    fs::create_dir_all(data.join("data")).unwrap();
    fs::copy(base.join("Veriler/data/uzlastirma.db"), data.join("data/uzlastirma.db")).unwrap();
    let moves = [
        (base.join("Veriler"), base.join(".Veriler-previous-1")),
        (base.join("Dosyalar"), base.join(".Dosyalar-previous-1")),
        (data, base.join("Veriler")),
        (documents, base.join("Dosyalar")),
    ];
    for (from, to) in &moves[..steps] {
        fs::rename(from, to).unwrap();
    }
    dir
}

#[test]
fn her_adimda_kesilen_geri_yukleme_iki_klasoru_de_eski_haline_dondurur() {
    for steps in 1..=3 {
        let dir = interrupted_after(steps);
        let base = dir.path();
        Store::open_portable(base).unwrap_or_else(|error| panic!("{steps}. adım: {error}"));
        assert_eq!((version(base, "Veriler"), version(base, "Dosyalar")), ("eski".into(), "eski".into()), "{steps}. adım");
        assert!(!hidden(base).iter().any(|name| name.contains("previous")), "{steps}. adım: {:?}", hidden(base));
        // Yerine konmuş yeni veri silinmez, ayrı adla durur.
        let kept = hidden(base).into_iter().find(|name| name.starts_with(".Veriler-yarim-"));
        assert_eq!(kept.is_some(), steps == 3, "{steps}. adım: {:?}", hidden(base));
        if let Some(kept) = kept {
            assert_eq!(version(base, &kept), "yeni");
        }
    }
}

#[test]
fn kurtarma_da_yarida_kalirsa_sonraki_acilis_tamamlar() {
    // Üçüncü adımda kesilen işlemin kurtarması: yeni veri kenara alındı, belgeler geri kondu.
    for documents_returned in [false, true] {
        let dir = interrupted_after(3);
        let base = dir.path();
        fs::rename(base.join("Veriler"), base.join(".Veriler-yarim-1")).unwrap();
        if documents_returned {
            fs::rename(base.join(".Dosyalar-previous-1"), base.join("Dosyalar")).unwrap();
        }
        Store::open_portable(base).unwrap();
        assert_eq!((version(base, "Veriler"), version(base, "Dosyalar")), ("eski".into(), "eski".into()));
    }
}

#[test]
fn tamamlanmis_geri_yuklemenin_eski_kopyasi_kullanilmaz() {
    let dir = interrupted_after(4);
    let base = dir.path();
    Store::open_portable(base).unwrap();
    assert_eq!((version(base, "Veriler"), version(base, "Dosyalar")), ("yeni".into(), "yeni".into()));
    assert_eq!(hidden(base), [".Dosyalar-previous-1", ".Veriler-previous-1"]);
}

#[test]
fn belirsiz_durumda_hicbir_klasore_dokunulmaz_ve_yer_bildirilir() {
    type Setup = fn(&Path);
    let cases: [(&str, usize, Setup, &[&str]); 6] = [
        // Tamamlanmış işlemin silinemeyen eski kopyası, sonradan kaybolan kayıtların yerine geçmez.
        ("tamamlanmış işlemin artığı", 4, |b| {
            fs::remove_dir_all(b.join(".Dosyalar-previous-1")).unwrap();
            fs::remove_dir_all(b.join("Veriler")).unwrap();
        }, &[".Veriler-previous-1"]),
        ("iki aday", 1, |b| write(b.join(".Veriler-previous-2/surum"), "başka"), &[".Veriler-previous-1", ".Veriler-previous-2"]),
        ("iki belge adayı", 2, |b| write(b.join(".Dosyalar-previous-2/surum"), "başka"), &[".Dosyalar-previous-1", ".Dosyalar-previous-2"]),
        // Belgeler yerinde ama eski kopyası da var: hangisinin eski kayıtlarla eş olduğu bilinemez.
        ("yerindeki belgenin kopyası", 1, |b| write(b.join(".Dosyalar-previous-1/surum"), "başka"), &[".Veriler-previous-1", ".Dosyalar-previous-1"]),
        // Belgeleri bekleyen hazır kopya yok: Veriler'in yeni mi eski mi olduğu bilinemez.
        ("hazır kopya yok", 3, |b| fs::remove_dir_all(b.join(".Dosyalar-restore-1")).unwrap(), &[".Veriler-previous-1", ".Dosyalar-previous-1"]),
        ("boş Veriler", 1, |b| fs::create_dir(b.join("Veriler")).unwrap(), &[".Veriler-previous-1"]),
    ];
    for (name, steps, setup, places) in cases {
        let dir = interrupted_after(steps);
        let base = dir.path();
        setup(base);
        let before = (hidden(base), base.join("Veriler").exists(), base.join("Dosyalar").exists());
        let error = Store::open_portable(base).err().unwrap_or_else(|| panic!("{name}: açılmamalıydı"));
        for place in places {
            assert!(error.contains(place), "{name}: {error}");
        }
        assert_eq!((hidden(base), base.join("Veriler").exists(), base.join("Dosyalar").exists()), before, "{name}");
    }
}

#[test]
fn yalniz_belgeler_yerine_konamadiysa_eski_belgeler_geri_gelir() {
    let dir = installation();
    let base = dir.path();
    fs::rename(base.join("Dosyalar"), base.join(".Dosyalar-previous-1")).unwrap();
    Store::open_portable(base).unwrap();
    assert_eq!((version(base, "Veriler"), version(base, "Dosyalar")), ("eski".into(), "eski".into()));
}
