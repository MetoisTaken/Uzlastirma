use rusqlite::Connection;
use uzlastirma_persistence::Store;

#[test]
fn teklif_hedef_sorgusu_birlesik_indeksi_kullanir_ve_temp_btree_kurmaz() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("Veriler"), dir.path().join("Dosyalar")).unwrap();
    let connection = Connection::open(store.database_path()).unwrap();

    let plan: Vec<String> = {
        let mut statement = connection
            .prepare(
                "EXPLAIN QUERY PLAN SELECT Id, CaseId, RecipientPartyId, OfferDate, ResponseDate, Status, \
                    SelectedRoleCode, DocxPath, PdfPath, CreatedAt, UpdatedAt FROM Offers \
                 WHERE CaseId = ?1 AND RecipientPartyId = ?2 ORDER BY CreatedAt, rowid;",
            )
            .unwrap();
        let rows = statement
            .query_map(rusqlite::params!["case-id", "party-id"], |row| row.get::<_, String>(3))
            .unwrap();
        rows.map(|row| row.unwrap()).collect()
    };
    println!("HEDEF EXPLAIN: {}", plan.join(" | "));
    let joined = plan.join(" | ");
    assert!(
        joined.contains("IX_Offers_CaseId_RecipientPartyId_CreatedAt"),
        "hedefli birleşik indeks kullanılmalı: {joined}"
    );
    assert!(!joined.to_lowercase().contains("temp b-tree"), "sıralama için geçici B-tree kurulmamalı: {joined}");
    assert!(!joined.contains("SCAN Offers"), "dosyanın bütün teklifleri taranmamalı: {joined}");

    let list_plan: Vec<String> = {
        let mut statement = connection
            .prepare(
                "EXPLAIN QUERY PLAN SELECT Id, CaseId, RecipientPartyId, OfferDate, ResponseDate, Status, \
                    SelectedRoleCode, DocxPath, PdfPath, CreatedAt, UpdatedAt FROM Offers \
                 WHERE CaseId = ?1 ORDER BY CreatedAt, rowid;",
            )
            .unwrap();
        let rows = statement
            .query_map(rusqlite::params!["case-id"], |row| row.get::<_, String>(3))
            .unwrap();
        rows.map(|row| row.unwrap()).collect()
    };
    println!("LİSTE EXPLAIN: {}", list_plan.join(" | "));
    let list_joined = list_plan.join(" | ");
    assert!(list_joined.contains("IX_Offers_CaseId_CreatedAt"), "dosya listesi indeksi: {list_joined}");
    assert!(!list_joined.to_lowercase().contains("temp b-tree"), "liste sıralaması indeksten gelmeli: {list_joined}");

    let indexes: Vec<String> = {
        let mut statement = connection
            .prepare("SELECT name FROM sqlite_master WHERE type='index' AND tbl_name='Offers' ORDER BY name;")
            .unwrap();
        let rows = statement.query_map([], |row| row.get::<_, String>(0)).unwrap();
        rows.map(|row| row.unwrap()).collect()
    };
    assert!(!indexes.iter().any(|name| name == "IX_Offers_CaseId"), "eski tek kolon indeks kalmamalı: {indexes:?}");
    assert!(indexes.iter().any(|name| name == "IX_Offers_CaseId_CreatedAt"), "{indexes:?}");
    assert!(indexes.iter().any(|name| name == "IX_Offers_CaseId_RecipientPartyId_CreatedAt"), "{indexes:?}");
}

#[test]
fn hedefli_dosya_profil_ve_taraf_okumalari_tam_arsiv_taramaz() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path().join("Veriler"), dir.path().join("Dosyalar")).unwrap();
    let connection = Connection::open(store.database_path()).unwrap();

    let explain = |sql: &str, params: &[&str]| -> String {
        let mut statement = connection.prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        let rows = statement
            .query_map(rusqlite::params_from_iter(params.iter()), |row| row.get::<_, String>(3))
            .unwrap();
        let plan: Vec<String> = rows.map(|row| row.unwrap()).collect();
        plan.join(" | ")
    };

    let case_plan = explain("SELECT * FROM CaseFiles WHERE Id = ?1 LIMIT 1;", &["case-id"]);
    println!("DOSYA EXPLAIN: {case_plan}");
    assert!(case_plan.contains("SEARCH CaseFiles"), "dosya birincil anahtardan okunmalı: {case_plan}");
    assert!(!case_plan.contains("SCAN CaseFiles"), "bütün dosyalar taranmamalı: {case_plan}");

    let profile_plan = explain("SELECT * FROM MediatorProfiles WHERE Id = ?1 LIMIT 1;", &["profile-id"]);
    println!("PROFİL EXPLAIN: {profile_plan}");
    assert!(profile_plan.contains("SEARCH MediatorProfiles"), "profil anahtardan okunmalı: {profile_plan}");
    assert!(!profile_plan.contains("SCAN MediatorProfiles"), "profiller taranmamalı: {profile_plan}");

    let parties_plan = explain(
        "SELECT * FROM Parties WHERE CaseId = ?1 AND Id IN (?2, ?3) ORDER BY CreatedAt, rowid;",
        &["case-id", "party-1", "party-2"],
    );
    println!("HEDEFLİ TARAFLAR EXPLAIN: {parties_plan}");
    assert!(parties_plan.contains("SEARCH Parties"), "hedef taraflar indeksle aranmalı: {parties_plan}");
    assert!(!parties_plan.contains("SCAN Parties"), "bütün taraflar taranmamalı: {parties_plan}");
}
