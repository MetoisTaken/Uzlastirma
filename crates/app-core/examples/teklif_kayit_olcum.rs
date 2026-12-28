//! Teklif kaydı/yayını maliyeti için tekrarlanabilir sentetik ölçüm.
//! CaseFiles satır sayısı artarken hedef teklif kaydının sabit kalmasını ölçer.
//! Kullanım: cargo run -p uzlastirma-app-core --example teklif_kayit_olcum --offline --locked -j 2

use std::path::Path;
use std::sync::Arc;

use uzlastirma_app_core::Controller;
use uzlastirma_domain::*;
use uzlastirma_persistence::Store;

fn main() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("app");
    let store = Arc::new(Store::new(base.join("Veriler"), base.join("Dosyalar")).unwrap());
    let templates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
    let mut c = Controller::new(store.clone(), templates);
    c.profile_form.full_name = "Örnek Uzlaştırmacı".into();
    c.profile_form.tc_kimlik_no = "01234567890".into();
    c.profile_form.registry_no = "12345".into();
    assert!(c.save_profile(), "{}", c.message);
    c.new_case();
    c.case_form.agency_name = "Örnek Kurum".into();
    c.case_form.conciliation_no = "2026/900".into();
    c.case_form.investigation_no = "2026/900".into();
    c.case_form.offense_summary = "Örnek suç".into();
    c.case_form.process_start_date_text = "11.11.2026".into();
    assert!(c.save_case(), "{}", c.message);
    let case_id = c.current_case.as_ref().unwrap().id;
    c.reset_party_form();
    c.party_form.role_index = PartyRoleCode::Musteki as usize;
    c.party_form.first_name = "Deniz".into();
    c.party_form.last_name = "Örnek".into();
    c.party_form.tc_kimlik_no = "10000000008".into();
    assert!(c.add_party(), "{}", c.message);
    assert!(c.generate_offers(), "{}", c.message);
    let record = c
        .store
        .list_documents(case_id)
        .unwrap()
        .into_iter()
        .find(|r| r.kind == "Teklif")
        .unwrap();
    let rec = record.recipient_party_id.unwrap();

    let db = rusqlite::Connection::open(store.database_path()).unwrap();
    let columns: String = db
        .prepare("SELECT name FROM pragma_table_info('CaseFiles') WHERE name<>'Id' ORDER BY cid")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .join(",");
    db.execute_batch("CREATE TEMP TABLE sample AS SELECT * FROM CaseFiles LIMIT 1")
        .unwrap();
    let mut prev = 0usize;
    for count in [1usize, 101, 1001, 3001] {
        if count > 1 {
            db.execute_batch(&format!(
                "WITH RECURSIVE seq(n) AS (VALUES({}+1) UNION ALL SELECT n+1 FROM seq WHERE n<{}) \
                 INSERT INTO CaseFiles(Id,{}) SELECT printf('00000000-0000-4000-8000-%012d',n), {} FROM seq,sample",
                prev, count - 1, columns, columns
            ))
            .unwrap();
            prev = count - 1;
        }
        let mut times = Vec::new();
        for _ in 0..7 {
            let start = std::time::Instant::now();
            store
                .save_offer_generation_document(
                    None,
                    None,
                    None,
                    None,
                    &record,
                    rec,
                    PartyRoleCode::Musteki,
                )
                .unwrap();
            times.push(start.elapsed().as_micros());
        }
        times.sort();
        println!(
            "{count} CaseFiles satırı, 7 çağrı ortancası {} µs; {times:?}",
            times[3]
        );
    }
}
