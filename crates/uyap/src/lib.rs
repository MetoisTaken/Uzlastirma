//! UYAP Uzlaştırmacı Portalı veri modelleri, alan eşleme, güvenli oturum
//! saklama, yerel HTTP istemcisi ve reddiyat/gelir analiz motoru.

pub mod analytics;
pub mod cdp_login;
pub mod http_client;
pub mod mapper;
pub mod models;
pub mod script;
pub mod session_store;

pub use analytics::{
    build_analytics_report, export_disbursements_csv, map_disbursement, AnalyticsFilter,
    AnalyticsReport, ChartBar, DisbursementViewRow, OutcomeSlice,
};
pub use cdp_login::{
    find_chromium_browser, is_webview2_runtime_installed, run_cdp_login, CdpCancelToken,
    CdpLoginOutcome,
};
pub use http_client::{
    build_edevlet_oauth_url, check_session_http, fetch_snapshot_http, has_valid_session_cookie,
    logout_session_http, prepare_edevlet_login_http, EdevletLoginBootstrap, UyapHttpError,
    UyapProgressCallback,
};
pub use mapper::{
    map_snapshot, normalize_agency_name, normalize_iban, normalize_phone, normalize_tckn,
    parse_uyap_date, split_full_name, MappedCase, MappedParty, MappedProfile, MappedSnapshot,
};
pub use models::{
    format_try_compact, format_try_kurus, parse_try_kurus, DisbursementRecord, UyapAddressInfo,
    UyapCaseDetail, UyapCaseSummary, UyapDisbursementRaw, UyapEvent, UyapIbanInfo,
    UyapPartyAddress, UyapPartyRaw, UyapPrisonInfo, UyapProfilePayload, UyapRequestRaw,
    UyapSnapshot, UyapSyncOptions, UyapSyncSummary, UyapUserInfo,
};
pub use script::{is_allowed_portal_url, is_trusted_ipc_origin, UYAP_INIT_SCRIPT, UYAP_PORTAL_URL};
pub use session_store::{wipe_browser_session_artifacts, zeroize_string, SecretString};
