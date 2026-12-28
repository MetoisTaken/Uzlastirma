use slint::{Model, ModelRc, SharedString};
use uzlastirma_app_core::Controller;
use uzlastirma_domain::REPORT_RESULT_OPTIONS;

// Seçimi zorunlu olmayan açılır kutular. Slint'in ComboBox'ı liste yenilenince "seçim yok"
// değerini (-1) ilk seçeneğe çevirir; kullanıcı seçmeden ilk kişi veya kurum seçilmiş olurdu.
// Bu yüzden ilk satır yönlendirme metnidir ve 0 "seçilmedi" anlamına gelir.

pub(crate) fn choice_row(position: Option<usize>) -> i32 {
    position.map_or(0, |index| index as i32 + 1)
}

pub(crate) fn chosen(row: i32) -> Option<usize> {
    usize::try_from(row).ok()?.checked_sub(1)
}

/// Seçili satırın metni; seçim yoksa boş.
pub(crate) fn chosen_text(options: ModelRc<SharedString>, row: i32) -> String {
    chosen(row)
        .and_then(|index| options.row_data(index + 1))
        .map(|text| text.to_string())
        .unwrap_or_default()
}

/// Hazır sonuçlar ve varsa dosyada kayıtlı olan listede bulunmayan sonuç. Listeye eklenmezse
/// eski sürümde elle yazılmış sonuç ilk kayıtta silinirdi.
pub(crate) fn result_options_for(c: &Controller) -> Vec<String> {
    let mut options: Vec<String> = REPORT_RESULT_OPTIONS.iter().map(|s| s.to_string()).collect();
    let saved = c
        .current_case
        .as_ref()
        .map(|case| case.result.trim())
        .unwrap_or_default();
    for value in [saved, c.case_form.report_result.trim()] {
        if !value.is_empty() && !options.iter().any(|option| option == value) {
            options.push(value.to_string());
        }
    }
    options
}
