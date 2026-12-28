use std::collections::{HashMap, HashSet};

use chrono::Utc;
use rusqlite::{params, Connection};
use uuid::Uuid;

use uzlastirma_domain::{CaseFile, CaseStatus, Party};
use uzlastirma_uyap::mapper::turkish_lower;
use uzlastirma_uyap::{map_disbursement, map_snapshot, DisbursementRecord, UyapSnapshot, UyapSyncSummary};

use crate::schema::sqlite_message;
use crate::store::{rfc3339, save_case_tx, save_party_tx, uid, Store};

fn fill_if_blank(target: &mut String, incoming: &str) -> bool {
    if target.trim().is_empty() && !incoming.trim().is_empty() {
        *target = incoming.trim().to_string();
        true
    } else {
        false
    }
}

fn fill_opt<T: Copy>(target: &mut Option<T>, incoming: Option<T>) -> bool {
    if target.is_none() && incoming.is_some() {
        *target = incoming;
        true
    } else {
        false
    }
}

fn parse_manual_fields(raw: Option<String>) -> HashSet<String> {
    raw.as_deref()
        .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

fn save_profile_tx(tx: &Connection, profile: &uzlastirma_domain::MediatorProfile) -> Result<(), String> {
    tx.execute(
        "INSERT INTO MediatorProfiles (Id, TcKimlikNo, FullName, RegistryNo, Phone, Email, BankName, Iban, Address, CreatedAt, UpdatedAt) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11) \
         ON CONFLICT(Id) DO UPDATE SET TcKimlikNo = excluded.TcKimlikNo, FullName = excluded.FullName, \
            RegistryNo = excluded.RegistryNo, Phone = excluded.Phone, Email = excluded.Email, BankName = excluded.BankName, \
            Iban = excluded.Iban, Address = excluded.Address, UpdatedAt = excluded.UpdatedAt;",
        params![
            profile.id.to_string(),
            profile.tc_kimlik_no,
            profile.full_name,
            profile.registry_no,
            profile.phone,
            profile.email,
            profile.bank_name,
            profile.iban,
            profile.address,
            rfc3339(profile.created_at),
            rfc3339(profile.updated_at),
        ],
    )
    .map_err(sqlite_message)?;
    Ok(())
}

type CaseUyapMeta = (HashMap<String, Uuid>, HashMap<Uuid, HashSet<String>>);

fn load_case_uyap_meta(tx: &Connection) -> Result<CaseUyapMeta, String> {
    let mut stmt = tx
        .prepare("SELECT Id, UyapDosyaId, ManuallyEditedFields FROM CaseFiles;")
        .map_err(sqlite_message)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(sqlite_message)?;
    let mut by_uyap_id = HashMap::new();
    let mut manual_fields = HashMap::new();
    for row in rows {
        let (id_str, uyap_id, manual_str) = row.map_err(sqlite_message)?;
        let id = uid(&id_str);
        if id == Uuid::nil() {
            continue;
        }
        if let Some(u) = uyap_id {
            let trimmed = u.trim();
            if !trimmed.is_empty() {
                by_uyap_id.insert(trimmed.to_string(), id);
            }
        }
        let parsed = parse_manual_fields(manual_str);
        if !parsed.is_empty() {
            manual_fields.insert(id, parsed);
        }
    }
    Ok((by_uyap_id, manual_fields))
}

type PartyUyapMeta = (HashMap<String, Uuid>, HashMap<Uuid, HashSet<String>>);

fn load_party_uyap_meta(tx: &Connection, case_id: Uuid) -> Result<PartyUyapMeta, String> {
    let mut stmt = tx
        .prepare(
            "SELECT Id, UyapKisiKurumNo, ManuallyEditedFields FROM Parties WHERE CaseId = ?1;",
        )
        .map_err(sqlite_message)?;
    let rows = stmt
        .query_map(params![case_id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(sqlite_message)?;
    let mut by_kisi_no = HashMap::new();
    let mut manual_fields = HashMap::new();
    for row in rows {
        let (id_str, kisi_no, manual_str) = row.map_err(sqlite_message)?;
        let id = uid(&id_str);
        if id == Uuid::nil() {
            continue;
        }
        if let Some(k) = kisi_no {
            let trimmed = k.trim();
            if !trimmed.is_empty() {
                by_kisi_no.insert(trimmed.to_string(), id);
            }
        }
        let parsed = parse_manual_fields(manual_str);
        if !parsed.is_empty() {
            manual_fields.insert(id, parsed);
        }
    }
    Ok((by_kisi_no, manual_fields))
}

fn set_case_uyap_meta(
    tx: &Connection,
    case_id: Uuid,
    uyap_dosya_id: Option<&str>,
    uyap_birim_id: Option<&str>,
    synced_at: Option<&str>,
) -> Result<(), String> {
    tx.execute(
        "UPDATE CaseFiles SET UyapDosyaId = COALESCE(?2, UyapDosyaId), \
         UyapBirimId = COALESCE(?3, UyapBirimId), UyapSyncedAt = COALESCE(?4, UyapSyncedAt) WHERE Id = ?1;",
        params![case_id.to_string(), uyap_dosya_id, uyap_birim_id, synced_at],
    )
    .map_err(sqlite_message)?;
    Ok(())
}

fn set_party_uyap_meta(
    tx: &Connection,
    party_id: Uuid,
    uyap_kisi_kurum_no: Option<&str>,
) -> Result<(), String> {
    if let Some(kisi_no) = uyap_kisi_kurum_no {
        tx.execute(
            "UPDATE Parties SET UyapKisiKurumNo = COALESCE(?2, UyapKisiKurumNo) WHERE Id = ?1;",
            params![party_id.to_string(), kisi_no],
        )
        .map_err(sqlite_message)?;
    }
    Ok(())
}

fn normalize_case_no(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn find_matching_case_index(
    cases: &[CaseFile],
    by_uyap_id: &HashMap<String, Uuid>,
    uyap_dosya_id: Option<&str>,
    incoming: &CaseFile,
) -> Option<usize> {
    if let Some(uid_key) = uyap_dosya_id {
        if let Some(existing_id) = by_uyap_id.get(uid_key) {
            if let Some(idx) = cases.iter().position(|c| c.id == *existing_id) {
                return Some(idx);
            }
        }
    }

    let target_no = normalize_case_no(&incoming.conciliation_no);
    if target_no.is_empty() {
        return None;
    }
    let target_agency = uzlastirma_domain::canonical_agency_key(&incoming.agency_name);
    cases.iter().position(|existing| {
        if normalize_case_no(&existing.conciliation_no) != target_no {
            return false;
        }
        let existing_agency = uzlastirma_domain::canonical_agency_key(&existing.agency_name);
        existing_agency.is_empty() || target_agency.is_empty() || existing_agency == target_agency
    })
}

fn find_matching_party_index(
    parties: &[Party],
    by_kisi_no: &HashMap<String, Uuid>,
    kisi_no: Option<&str>,
    incoming: &Party,
    remapped_represented: Option<Uuid>,
) -> Option<usize> {
    if let Some(k) = kisi_no {
        if let Some(existing_id) = by_kisi_no.get(k) {
            if let Some(idx) = parties.iter().position(|p| p.id == *existing_id) {
                return Some(idx);
            }
        }
    }
    let tc = incoming.tc_kimlik_no.trim();
    if !tc.is_empty() {
        if let Some(idx) = parties
            .iter()
            .position(|p| !p.tc_kimlik_no.trim().is_empty() && p.tc_kimlik_no.trim() == tc)
        {
            return Some(idx);
        }
    }
    let target_name = turkish_lower(&incoming.full_name());
    if !target_name.is_empty() {
        if let Some(idx) = parties.iter().position(|p| {
            turkish_lower(&p.full_name()) == target_name && p.role_code == incoming.role_code
        }) {
            return Some(idx);
        }
    }
    // Bağlı kanuni temsilcide (veli/vasi) kullanıcı ad/soyad yazım hatasını düzelttiyse
    // aynı temsil edilen çocuğun tek mevcut temsilcisiyle eşleştir — mükerrer vasi oluşturma.
    if incoming.is_legal_representative {
        if let Some(rep_id) = remapped_represented {
            let matching_reps: Vec<usize> = parties
                .iter()
                .enumerate()
                .filter(|(_, p)| p.is_legal_representative && p.represented_party_id == Some(rep_id))
                .map(|(i, _)| i)
                .collect();
            if matching_reps.len() == 1 {
                return Some(matching_reps[0]);
            }
        }
    }
    None
}

impl Store {
    /// UYAP Uzlaştırmacı Portalı'ndan çekilen verileri tek SQLite işleminde
    /// mükerrer oluşturmadan ve kullanıcının yerel düzenlemelerini alan bazında
    /// koruyarak birleştirir.
    pub fn apply_uyap_sync(&self, snapshot: &UyapSnapshot) -> Result<UyapSyncSummary, String> {
        let mapped = map_snapshot(snapshot);
        let now = Utc::now();
        let synced_at = rfc3339(now);
        let mut summary = UyapSyncSummary {
            cases_skipped: mapped.skipped_rejected,
            incoming_count: mapped.incoming_count,
            warnings: mapped.warnings,
            ..UyapSyncSummary::default()
        };

        let _guard = self.lock();
        self.with_write(|connection| {
            let tx = connection.transaction().map_err(sqlite_message)?;

        // 1) Uzlaştırmacı profili (dolu alanlar asla ezilmez)
        if mapped.profile.has_identity {
            match Self::read_profile(&tx)? {
                None => {
                    let mut profile = mapped.profile.profile.clone();
                    profile.created_at = now;
                    profile.updated_at = now;
                    save_profile_tx(&tx, &profile)?;
                    summary.profile_created = true;
                }
                Some(mut existing) => {
                    let inc = &mapped.profile.profile;
                    let mut changed = false;
                    changed |= fill_if_blank(&mut existing.full_name, &inc.full_name);
                    changed |= fill_if_blank(&mut existing.tc_kimlik_no, &inc.tc_kimlik_no);
                    changed |= fill_if_blank(&mut existing.registry_no, &inc.registry_no);
                    changed |= fill_if_blank(&mut existing.phone, &inc.phone);
                    changed |= fill_if_blank(&mut existing.email, &inc.email);
                    changed |= fill_if_blank(&mut existing.bank_name, &inc.bank_name);
                    changed |= fill_if_blank(&mut existing.iban, &inc.iban);
                    changed |= fill_if_blank(&mut existing.address, &inc.address);
                    if changed {
                        existing.updated_at = now;
                        save_profile_tx(&tx, &existing)?;
                        summary.profile_updated = true;
                    }
                }
            }
        }

        // 2) Dosyalar ve taraflar
        let mut existing_cases = Self::read_cases(&tx)?;
        let (mut by_uyap_id, case_manual_fields) = load_case_uyap_meta(&tx)?;
        let empty_set: HashSet<String> = HashSet::new();

        for mapped_case in &mapped.cases {
            let uyap_dosya_id = mapped_case.uyap_dosya_id.as_deref();
            let uyap_birim_id = mapped_case.uyap_birim_id.as_deref();

            let target_case_id = if let Some(idx) = find_matching_case_index(
                &existing_cases,
                &by_uyap_id,
                uyap_dosya_id,
                &mapped_case.case_file,
            ) {
                let existing = &mut existing_cases[idx];
                let inc = &mapped_case.case_file;
                let edited = case_manual_fields.get(&existing.id).unwrap_or(&empty_set);
                let field_locked = |name: &str| edited.contains(name);

                let mut changed = false;

                if !field_locked("agency_name") {
                    changed |= fill_if_blank(&mut existing.agency_name, &inc.agency_name);
                }
                if !field_locked("conciliation_no") {
                    changed |= fill_if_blank(&mut existing.conciliation_no, &inc.conciliation_no);
                }
                if !field_locked("prosecution_no") {
                    changed |= fill_if_blank(&mut existing.prosecution_no, &inc.prosecution_no);
                }
                if !field_locked("assignment_date") {
                    changed |= fill_opt(&mut existing.assignment_date, inc.assignment_date);
                }
                if !field_locked("documents_received_date") {
                    changed |= fill_opt(
                        &mut existing.documents_received_date,
                        inc.documents_received_date,
                    );
                }
                if !field_locked("process_start_date") {
                    changed |= fill_opt(&mut existing.process_start_date, inc.process_start_date);
                }
                if !field_locked("result") {
                    changed |= fill_if_blank(&mut existing.result, &inc.result);
                }

                // 1. ek süre (kullanıcı elle dokunmadıysa UYAP onaylı ek süreyi / boş tarihi tamamla)
                if !field_locked("extension1") {
                    if !existing.extension1_enabled && inc.extension1_enabled {
                        existing.extension1_enabled = true;
                        existing.extension1_days = inc.extension1_days;
                        existing.extension1_date = inc.extension1_date;
                        changed = true;
                    } else if existing.extension1_enabled {
                        changed |= fill_opt(&mut existing.extension1_date, inc.extension1_date);
                    }
                }

                // 2. ek süre (1. ek süre varken sonradan UYAP'ta 2. ek süre onaylanırsa da aktar!)
                if !field_locked("extension2") && existing.extension1_enabled {
                    if !existing.extension2_enabled && inc.extension2_enabled {
                        existing.extension2_enabled = true;
                        existing.extension2_days = inc.extension2_days;
                        existing.extension2_date = inc.extension2_date;
                        changed = true;
                    } else if existing.extension2_enabled {
                        changed |= fill_opt(&mut existing.extension2_date, inc.extension2_date);
                    }
                }

                // Çöpe atılmış veya kullanıcı tarafından elle yeniden açılmış dosyalara dokunma;
                // açık dosya UYAP'ta kapanmışsa kapalıya çek.
                if !field_locked("status")
                    && mapped_case.is_closed_on_uyap
                    && existing.status == CaseStatus::Open
                    && existing.closed_at.is_none()
                {
                    existing.status = CaseStatus::Closed;
                    existing.closed_at = Some(now);
                    changed = true;
                }

                if changed {
                    existing.updated_at = now;
                    save_case_tx(&tx, existing)?;
                    summary.cases_updated += 1;
                }
                set_case_uyap_meta(
                    &tx,
                    existing.id,
                    uyap_dosya_id,
                    uyap_birim_id,
                    Some(&synced_at),
                )?;

                if let Some(uid_key) = uyap_dosya_id {
                    by_uyap_id.insert(uid_key.to_string(), existing.id);
                }
                existing.id
            } else {
                let mut new_case = mapped_case.case_file.clone();
                new_case.updated_at = now;
                save_case_tx(&tx, &new_case)?;
                set_case_uyap_meta(
                    &tx,
                    new_case.id,
                    uyap_dosya_id,
                    uyap_birim_id,
                    Some(&synced_at),
                )?;
                if let Some(uid_key) = uyap_dosya_id {
                    by_uyap_id.insert(uid_key.to_string(), new_case.id);
                }
                let id = new_case.id;
                let is_closed = new_case.status == CaseStatus::Closed;
                existing_cases.push(new_case);
                summary.cases_added += 1;
                if is_closed {
                    summary.closed_cases_added += 1;
                }
                id
            };

            if mapped_case.parties.is_empty() {
                continue;
            }

            // 3) Bu dosyanın taraflarını eşle ve alan bazında birleştir.
            let mut existing_parties = Self::read_parties(&tx, Some(target_case_id))?;
            let (mut by_kisi_no, party_manual_fields) = load_party_uyap_meta(&tx, target_case_id)?;

            // Önce temsil edilen asıl tarafları eşle, sonra kanuni temsilcileri eşlerken
            // çözülmüş `represented_party_id` bilgisinden yararlan.
            let mut id_remap: HashMap<Uuid, Uuid> = HashMap::new();
            let mut resolved_targets: Vec<(Option<usize>, Uuid)> =
                vec![(None, Uuid::nil()); mapped_case.parties.len()];

            for pass in 0..2 {
                for (i, mp) in mapped_case.parties.iter().enumerate() {
                    let is_rep = mp.party.is_legal_representative;
                    if (pass == 0 && is_rep) || (pass == 1 && !is_rep) {
                        continue;
                    }
                    let remapped_represented = mp
                        .party
                        .represented_party_id
                        .and_then(|id| id_remap.get(&id).copied());
                    let existing_idx = find_matching_party_index(
                        &existing_parties,
                        &by_kisi_no,
                        mp.uyap_kisi_kurum_no.as_deref(),
                        &mp.party,
                        remapped_represented,
                    );
                    let final_id = match existing_idx {
                        Some(idx) => existing_parties[idx].id,
                        None => mp.party.id,
                    };
                    id_remap.insert(mp.party.id, final_id);
                    resolved_targets[i] = (existing_idx, final_id);
                }
            }

            for (mp, (existing_idx, final_id)) in
                mapped_case.parties.iter().zip(resolved_targets.into_iter())
            {
                let remapped_rep = mp
                    .party
                    .legal_representative_id
                    .and_then(|id| id_remap.get(&id).copied())
                    .filter(|id| *id != final_id);
                let remapped_represented = mp
                    .party
                    .represented_party_id
                    .and_then(|id| id_remap.get(&id).copied())
                    .filter(|id| *id != final_id);

                if let Some(idx) = existing_idx {
                    let existing = &mut existing_parties[idx];
                    let edited = party_manual_fields.get(&existing.id).unwrap_or(&empty_set);
                    let p_locked = |name: &str| edited.contains(name);

                    let mut changed = false;
                    if !p_locked("tc_kimlik_no") {
                        changed |= fill_if_blank(&mut existing.tc_kimlik_no, &mp.party.tc_kimlik_no);
                    }
                    if !p_locked("phone") {
                        changed |= fill_if_blank(&mut existing.phone, &mp.party.phone);
                    }
                    if !p_locked("turkey_address") {
                        changed |=
                            fill_if_blank(&mut existing.turkey_address, &mp.party.turkey_address);
                    }
                    if !p_locked("legal_representative_id")
                        && existing.legal_representative_id.is_none()
                        && remapped_rep.is_some()
                    {
                        existing.legal_representative_id = remapped_rep;
                        changed = true;
                    }
                    if !p_locked("represented_party_id")
                        && existing.represented_party_id.is_none()
                        && remapped_represented.is_some()
                    {
                        existing.represented_party_id = remapped_represented;
                        changed = true;
                    }
                    if changed {
                        existing.updated_at = now;
                        save_party_tx(&tx, existing)?;
                        summary.parties_updated += 1;
                    }
                    set_party_uyap_meta(&tx, existing.id, mp.uyap_kisi_kurum_no.as_deref())?;
                    if let Some(k) = &mp.uyap_kisi_kurum_no {
                        by_kisi_no.insert(k.clone(), existing.id);
                    }
                } else {
                    let mut party = mp.party.clone();
                    party.id = final_id;
                    party.case_id = target_case_id;
                    party.legal_representative_id = remapped_rep;
                    party.represented_party_id = remapped_represented;
                    party.created_at = now;
                    party.updated_at = now;
                    save_party_tx(&tx, &party)?;
                    set_party_uyap_meta(&tx, party.id, mp.uyap_kisi_kurum_no.as_deref())?;
                    if let Some(k) = &mp.uyap_kisi_kurum_no {
                        by_kisi_no.insert(k.clone(), party.id);
                    }
                    existing_parties.push(party);
                    summary.parties_added += 1;
                }
            }
        }

        // 4) Reddiyat kayıtları (tutar/vergi düzeltmelerini mükerrer açmadan yerinde günceller).
        if !snapshot.disbursements.is_empty() {
            #[derive(PartialEq, Eq)]
            struct DisbSnap {
                status: String,
                year: i32,
                fee: i64,
                expense: i64,
                gross: i64,
                inc_tax: i64,
                stamp_tax: i64,
                net: i64,
            }

            let mut existing_disb: HashMap<String, DisbSnap> = HashMap::new();
            {
                let mut stmt = tx
                    .prepare(
                        "SELECT DedupKey, StatusText, PeriodYear, FeeKurus, ExpenseKurus, GrossKurus, \
                         IncomeTaxKurus, StampTaxKurus, NetKurus FROM UyapDisbursements;",
                    )
                    .map_err(sqlite_message)?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            DisbSnap {
                                status: row.get(1)?,
                                year: row.get(2)?,
                                fee: row.get(3)?,
                                expense: row.get(4)?,
                                gross: row.get(5)?,
                                inc_tax: row.get(6)?,
                                stamp_tax: row.get(7)?,
                                net: row.get(8)?,
                            },
                        ))
                    })
                    .map_err(sqlite_message)?;
                for row in rows {
                    let (k, v) = row.map_err(sqlite_message)?;
                    existing_disb.insert(k, v);
                }
            }

            let mut seen_batch = HashSet::new();
            for raw in &snapshot.disbursements {
                let Some(rec) = map_disbursement(raw, &synced_at) else {
                    continue;
                };
                if !seen_batch.insert(rec.dedup_key.clone()) {
                    continue;
                }
                match existing_disb.get(&rec.dedup_key) {
                    None => {
                        tx.execute(
                            "INSERT INTO UyapDisbursements \
                             (DedupKey, AgencyName, UnitName, DosyaNo, PeriodYear, FeeKurus, ExpenseKurus, GrossKurus, IncomeTaxKurus, StampTaxKurus, NetKurus, StatusText, SyncedAt) \
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13);",
                            params![
                                rec.dedup_key,
                                rec.agency_name,
                                rec.unit_name,
                                rec.dosya_no,
                                rec.period_year,
                                rec.fee_kurus,
                                rec.expense_kurus,
                                rec.gross_kurus,
                                rec.income_tax_kurus,
                                rec.stamp_tax_kurus,
                                rec.net_kurus,
                                rec.status_text,
                                rec.synced_at,
                            ],
                        )
                        .map_err(sqlite_message)?;
                        existing_disb.insert(
                            rec.dedup_key.clone(),
                            DisbSnap {
                                status: rec.status_text,
                                year: rec.period_year,
                                fee: rec.fee_kurus,
                                expense: rec.expense_kurus,
                                gross: rec.gross_kurus,
                                inc_tax: rec.income_tax_kurus,
                                stamp_tax: rec.stamp_tax_kurus,
                                net: rec.net_kurus,
                            },
                        );
                        summary.disbursements_added += 1;
                    }
                    Some(prev) => {
                        let next_year = if rec.period_year > 0 {
                            rec.period_year
                        } else {
                            prev.year
                        };
                        let next = DisbSnap {
                            status: rec.status_text.clone(),
                            year: next_year,
                            fee: rec.fee_kurus,
                            expense: rec.expense_kurus,
                            gross: rec.gross_kurus,
                            inc_tax: rec.income_tax_kurus,
                            stamp_tax: rec.stamp_tax_kurus,
                            net: rec.net_kurus,
                        };
                        if *prev != next {
                            tx.execute(
                                "UPDATE UyapDisbursements SET StatusText = ?2, PeriodYear = ?3, \
                                 FeeKurus = ?4, ExpenseKurus = ?5, GrossKurus = ?6, \
                                 IncomeTaxKurus = ?7, StampTaxKurus = ?8, NetKurus = ?9, SyncedAt = ?10 \
                                 WHERE DedupKey = ?1;",
                                params![
                                    rec.dedup_key,
                                    rec.status_text,
                                    next_year,
                                    rec.fee_kurus,
                                    rec.expense_kurus,
                                    rec.gross_kurus,
                                    rec.income_tax_kurus,
                                    rec.stamp_tax_kurus,
                                    rec.net_kurus,
                                    rec.synced_at,
                                ],
                            )
                            .map_err(sqlite_message)?;
                            existing_disb.insert(rec.dedup_key.clone(), next);
                            summary.disbursements_updated += 1;
                        }
                    }
                }
            }
        }

        tx.commit().map_err(sqlite_message)?;
        Ok(summary)
        })
    }

    /// Kayıtlı tüm UYAP reddiyat satırlarını okur.
    pub fn list_disbursements(&self) -> Result<Vec<DisbursementRecord>, String> {
        let _guard = self.lock();
        self.with_read(|connection| {
            let mut stmt = connection
                .prepare(
                    "SELECT DedupKey, AgencyName, UnitName, DosyaNo, PeriodYear, FeeKurus, ExpenseKurus, \
                     GrossKurus, IncomeTaxKurus, StampTaxKurus, NetKurus, StatusText, SyncedAt \
                     FROM UyapDisbursements ORDER BY PeriodYear DESC, DosyaNo DESC;",
                )
                .map_err(sqlite_message)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(DisbursementRecord {
                        dedup_key: row.get(0)?,
                        agency_name: row.get(1)?,
                        unit_name: row.get(2)?,
                        dosya_no: row.get(3)?,
                        period_year: row.get(4)?,
                        fee_kurus: row.get(5)?,
                        expense_kurus: row.get(6)?,
                        gross_kurus: row.get(7)?,
                        income_tax_kurus: row.get(8)?,
                        stamp_tax_kurus: row.get(9)?,
                        net_kurus: row.get(10)?,
                        status_text: row.get(11)?,
                        synced_at: row.get(12)?,
                    })
                })
                .map_err(sqlite_message)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row.map_err(sqlite_message)?);
            }
            Ok(out)
        })
    }
}
