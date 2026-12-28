#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum ProcessType {
    #[default]
    Investigation = 0,
    Prosecution = 1,
}

impl ProcessType {
    pub fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::Prosecution,
            _ => Self::Investigation,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum CaseStatus {
    #[default]
    Open = 0,
    Closed = 1,
    Archived = 2,
    TrashedOpen = 3,
    TrashedClosed = 4,
    TrashedArchived = 5,
}

impl CaseStatus {
    pub fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::Closed,
            2 => Self::Archived,
            3 => Self::TrashedOpen,
            4 => Self::TrashedClosed,
            5 => Self::TrashedArchived,
            _ => Self::Open,
        }
    }

    pub fn is_trashed(self) -> bool {
        matches!(self, Self::TrashedOpen | Self::TrashedClosed | Self::TrashedArchived)
    }

    pub fn from_trash(self) -> Self {
        match self {
            Self::TrashedOpen => Self::Open,
            Self::TrashedClosed => Self::Closed,
            Self::TrashedArchived => Self::Archived,
            other => other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum OfferStatus {
    #[default]
    Draft = 0,
    Accepted = 1,
    Rejected = 2,
    NoResponse = 3,
    Unreachable = 4,
}

impl OfferStatus {
    pub fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::Accepted,
            2 => Self::Rejected,
            3 => Self::NoResponse,
            4 => Self::Unreachable,
            _ => Self::Draft,
        }
    }
}

pub const REPORT_RESULT_PARTIAL: &str = "KISMİ UZLAŞMA SAĞLANMIŞTIR.";
pub const REPORT_RESULT_WITHOUT_PERFORMANCE: &str = "UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.";
pub const REPORT_RESULT_WITH_PERFORMANCE: &str = "UZLAŞMA EDİMLİ SAĞLANMIŞTIR.";
/// Genel "teklif aşamasında sonlandırıldı" sonucu. Ret sebebi değildir.
pub const REPORT_RESULT_OFFER_STAGE_ENDED: &str = "UZLAŞMA TEKLİF AŞAMASINDA SONLANDIRILMIŞTIR.";
/// Genel "uzlaşma sağlanamadı" sonucu. Ulaşılamama sebebi değildir.
pub const REPORT_RESULT_NO_AGREEMENT: &str = "UZLAŞMA SAĞLANAMAMIŞTIR.";
pub const REPORT_RESULT_OPTIONS: [&str; 5] = [
    REPORT_RESULT_PARTIAL,
    REPORT_RESULT_WITHOUT_PERFORMANCE,
    REPORT_RESULT_WITH_PERFORMANCE,
    REPORT_RESULT_OFFER_STAGE_ENDED,
    REPORT_RESULT_NO_AGREEMENT,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum ReportType {
    #[default]
    WithoutPerformance = 0,
    WithPerformance = 1,
    NoAgreement = 2,
    OfferStageEnded = 3,
}

impl ReportType {
    pub fn from_i32(value: i32) -> Self {
        match value {
            1 => Self::WithPerformance,
            2 => Self::NoAgreement,
            3 => Self::OfferStageEnded,
            _ => Self::WithoutPerformance,
        }
    }

    /// Maps the five user-facing result texts to persisted type codes. Unknown/custom
    /// texts return `None` so callers keep the stored/provided code. Partial compromise
    /// does not by itself determine performance; filled obligations decide whether it
    /// is stored as with-performance or without-performance.
    pub fn from_result_text(text: &str, has_performance_items: bool) -> Option<Self> {
        let text = text.trim();
        if text == REPORT_RESULT_PARTIAL {
            Some(if has_performance_items {
                Self::WithPerformance
            } else {
                Self::WithoutPerformance
            })
        } else if text == REPORT_RESULT_WITHOUT_PERFORMANCE {
            Some(Self::WithoutPerformance)
        } else if text == REPORT_RESULT_WITH_PERFORMANCE {
            Some(Self::WithPerformance)
        } else if text == REPORT_RESULT_OFFER_STAGE_ENDED {
            Some(Self::OfferStageEnded)
        } else if text == REPORT_RESULT_NO_AGREEMENT {
            Some(Self::NoAgreement)
        } else {
            None
        }
    }

    /// Result text determines the semantic type; custom text keeps the stored type.
    pub fn resolve(text: &str, stored: Self, has_performance_items: bool) -> Self {
        Self::from_result_text(text, has_performance_items).unwrap_or(stored)
    }

    /// Performance rows are rendered only for reports that actually declare
    /// performance. Saved rows are never deleted when a non-performance result is
    /// selected; they are simply omitted from that output with a notice.
    pub fn includes_performance(self) -> bool {
        self == Self::WithPerformance
    }
}

/// Persisted role codes. Existing numeric slots are stable; only append.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(i32)]
pub enum PartyRoleCode {
    #[default]
    Sanik = 0,
    Supheli = 1,
    SupheliMusteki = 2,
    AdliSurectekiCocuk = 3,
    SaniginKanuniTemsilcisi = 4,
    AdliSurectekiCocugunKanuniTemsilcisi = 5,
    SuphelininKanuniTemsilcisi = 6,
    Katilan = 7,
    Magdur = 8,
    Musteki = 9,
    MustekiSupheli = 10,
    MustekiKanuniTemsilcisi = 11,
    MagdurunKanuniTemsilcisi = 12,
    SuctanZararGoren = 13,
    SuctanZararGoreninKanuniTemsilcisi = 14,
    Mudafi = 15,
    Vekil = 16,
    Tercuman = 17,
    Alacakli = 18,
    KatilaninKanuniTemsilcisi = 19,
    Borclu = 20,
    BorclununKanuniTemsilcisi = 21,
}

impl PartyRoleCode {
    pub const ALL: [PartyRoleCode; 22] = [
        Self::Sanik,
        Self::Supheli,
        Self::SupheliMusteki,
        Self::AdliSurectekiCocuk,
        Self::SaniginKanuniTemsilcisi,
        Self::AdliSurectekiCocugunKanuniTemsilcisi,
        Self::SuphelininKanuniTemsilcisi,
        Self::Katilan,
        Self::Magdur,
        Self::Musteki,
        Self::MustekiSupheli,
        Self::MustekiKanuniTemsilcisi,
        Self::MagdurunKanuniTemsilcisi,
        Self::SuctanZararGoren,
        Self::SuctanZararGoreninKanuniTemsilcisi,
        Self::Mudafi,
        Self::Vekil,
        Self::Tercuman,
        Self::Alacakli,
        Self::KatilaninKanuniTemsilcisi,
        Self::Borclu,
        Self::BorclununKanuniTemsilcisi,
    ];

    pub fn from_i32(value: i32) -> Self {
        Self::ALL.get(value.max(0) as usize).copied().unwrap_or(Self::Sanik)
    }

    pub fn label(self) -> &'static str {
        PartyRoles::LABELS[self as usize]
    }
}

pub struct PartyRoles;

impl PartyRoles {
    pub const LABELS: [&'static str; 22] = [
        "Sanık",
        "Şüpheli",
        "Şüpheli - Müşteki",
        "Adli Süreçteki Çocuk",
        "Sanığın Kanuni Temsilcisi",
        "Adli Süreçteki Çocuğun Kanuni Temsilcisi",
        "Şüphelinin Kanuni Temsilcisi",
        "Katılan",
        "Mağdur",
        "Müşteki",
        "Müşteki - Şüpheli",
        "Müşteki Kanuni Temsilcisi",
        "Mağdurun Kanuni Temsilcisi",
        "Suçtan Zarar Gören",
        "Suçtan Zarar Görenin Kanuni Temsilcisi",
        "Müdafi",
        "Vekil",
        "Tercüman",
        "Alacaklı",
        "Katılanın Kanuni Temsilcisi",
        "Borçlu",
        "Borçlunun Kanunî Temsilcisi",
    ];

    pub fn labels() -> &'static [&'static str; 22] {
        &Self::LABELS
    }

    pub fn is_legal_representative(role: PartyRoleCode) -> bool {
        matches!(
            role,
            PartyRoleCode::AdliSurectekiCocugunKanuniTemsilcisi
                | PartyRoleCode::SaniginKanuniTemsilcisi
                | PartyRoleCode::SuphelininKanuniTemsilcisi
                | PartyRoleCode::MustekiKanuniTemsilcisi
                | PartyRoleCode::MagdurunKanuniTemsilcisi
                | PartyRoleCode::SuctanZararGoreninKanuniTemsilcisi
                | PartyRoleCode::KatilaninKanuniTemsilcisi
                | PartyRoleCode::BorclununKanuniTemsilcisi
        )
    }
}
