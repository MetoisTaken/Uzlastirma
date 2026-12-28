pub const UYAP_PORTAL_URL: &str = "https://uzlastirmaci.uyap.gov.tr/";

/// RFC 3986 uyumlu sıkı HTTPS alan adı çıkarıcı.
/// `@`, `\`, kontrol karakterleri, boşluk ve geçersiz port/host karakterlerini kesin olarak reddeder.
fn parse_strict_https_host(url: &str) -> Option<(String, Option<u16>)> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b < 0x20 || b == 0x7F || b == b'\\' || b == b'@')
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains(char::is_whitespace) {
        return None;
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => {
            if p.is_empty() || p.contains(':') || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let parsed_port = p.parse::<u16>().ok()?;
            if parsed_port == 0 {
                return None;
            }
            (h, Some(parsed_port))
        }
        None => (authority, None),
    };
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
    {
        return None;
    }
    Some((host.to_string(), port))
}

/// Gömülü UYAP penceresinde izin verilen alan adları.
/// Yalnızca resmi UYAP ve e-Devlet kimlik doğrulama akışlarına izin verilir.
pub fn is_allowed_portal_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.eq_ignore_ascii_case("about:blank") {
        return true;
    }
    let Some((host, port)) = parse_strict_https_host(trimmed) else {
        return false;
    };
    if let Some(p) = port {
        if p != 443 {
            return false;
        }
    }
    matches!(
        host.as_str(),
        "uzlastirmaci.uyap.gov.tr"
            | "uyap.gov.tr"
            | "giris.turkiye.gov.tr"
            | "www.turkiye.gov.tr"
            | "turkiye.gov.tr"
    ) || host.ends_with(".uyap.gov.tr")
        || host.ends_with(".turkiye.gov.tr")
        || host.ends_with(".e-devlet.gov.tr")
}

/// Gömülü pencereden gelen IPC mesajlarının yalnızca `https://uzlastirmaci.uyap.gov.tr`
/// kaynağından gelip gelmediğini doğrular.
pub fn is_trusted_ipc_origin(origin_url: &str) -> bool {
    let Some((host, port)) = parse_strict_https_host(origin_url) else {
        return false;
    };
    host == "uzlastirmaci.uyap.gov.tr" && port.map_or(true, |p| p == 443)
}

/// `uzlastirmaci.uyap.gov.tr` yüklendiğinde etkinleşen hafif pasif gözlemci betiği.
///
/// Güvenlik ve gizlilik ilkeleri:
/// - `giris.turkiye.gov.tr` (e-Devlet giriş sayfası) üzerinde hiçbir işlem yapmaz.
/// - Asla çıkış (`kill_session`) veya veri değiştiren UYAP uç noktası çağırmaz.
/// - Yalnızca oturum açılışını (`kullanici_bilgileri.uyap`) ve dosya kabulünü
///   (`uzl_dosya_kabul_red_islemi.ajx`) pasif olarak Rust tarafına bildirir;
///   tüm veri çekme işlemleri tek kaynak olarak yerel HTTP istemcisinde yapılır.
pub const UYAP_INIT_SCRIPT: &str = r#"
(function () {
  if (window.__uzlastirmaBridgeInstalled) return;
  if (location.hostname !== 'uzlastirmaci.uyap.gov.tr') return;
  window.__uzlastirmaBridgeInstalled = true;

  function post(payload) {
    try {
      if (window.ipc && typeof window.ipc.postMessage === 'function') {
        window.ipc.postMessage(JSON.stringify(payload));
      }
    } catch (_) {}
  }

  async function apiGet(path) {
    var resp = await fetch('/' + path, {
      method: 'GET',
      credentials: 'include',
      headers: { 'Accept': 'application/json, text/plain, */*' }
    });
    if (resp.status === 401 || resp.status === 403) {
      return null;
    }
    var text = await resp.text();
    if (!text) return null;
    try {
      return JSON.parse(text);
    } catch (_) {
      return null;
    }
  }

  function normalizeUser(raw) {
    if (!raw || typeof raw !== 'object') return null;
    if (raw.errorCode) return null;
    var tc = raw.tcKimlikNo || raw.tckn || '';
    if (!tc && !raw.adi) return null;
    return {
      tcKimlikNo: String(tc || ''),
      adi: String(raw.adi || ''),
      soyadi: String(raw.soyadi || ''),
      sicilNo: String(raw.sicilNo || ''),
      uzlastirmaciMi: Boolean(raw.uzlastirmaciMi)
    };
  }

  var announcedSession = false;
  function maybeAnnounceUser(raw) {
    var user = normalizeUser(raw);
    if (user && !announcedSession) {
      announcedSession = true;
      post({ type: 'session_ready', user: user });
    }
  }

  // Oturum açılışını ve "Gelen İşler -> Kabul Et" onayını pasif olarak gözle.
  var origOpen = XMLHttpRequest.prototype.open;
  var origSend = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function (method, url) {
    this.__uzUrl = typeof url === 'string' ? url : '';
    return origOpen.apply(this, arguments);
  };
  XMLHttpRequest.prototype.send = function (body) {
    var xhr = this;
    var reqUrl = String(xhr.__uzUrl || '');
    var reqBody = body;
    xhr.addEventListener('load', function () {
      try {
        if (reqUrl.indexOf('kullanici_bilgileri.uyap') !== -1 && xhr.status === 200 && xhr.responseText) {
          maybeAnnounceUser(JSON.parse(xhr.responseText));
        } else if (reqUrl.indexOf('uzl_dosya_kabul_red_islemi.ajx') !== -1 && xhr.status === 200) {
          var parsedBody = typeof reqBody === 'string' ? JSON.parse(reqBody) : null;
          if (parsedBody && parsedBody.dosyaKabulRedDurumu === 'E') {
            post({
              type: 'case_accepted',
              dosya_id: String(parsedBody.dosyaId || ''),
              birim_id: String(parsedBody.birimId || '')
            });
          }
        }
      } catch (_) {}
    });
    return origSend.apply(this, arguments);
  };

  // Ön-hazırlık yedeği: giriş kipinde oturum yoksa doğrudan e-Devlet girişine yönlendir.
  async function autoRedirectToEdevlet() {
    if (!window.__uzAutoEdevlet) return;
    try {
      if (sessionStorage.getItem('__uz_auto_edevlet_done') === '1') return;
      sessionStorage.setItem('__uz_auto_edevlet_done', '1');
      await fetch('/portal_baslangic.uyap?param=user&value=u&login_type=t', {
        method: 'GET',
        credentials: 'include'
      });
      var data = await apiGet('kullanici_bilgileri.uyap?edevleturlparams=y');
      if (data && data.random) {
        var idx = (data.login_type === 't') ? 1 : 2;
        var target = 'https://giris.turkiye.gov.tr/OAuth2AuthorizationServer/AuthorizationController'
          + '?response_type=code&scope=Kimlik-Dogrula'
          + '&redirect_uri=https://uzlastirmaci.uyap.gov.tr/login.uyap'
          + '&client_id=e4f75ee0-d6ba-41d5-aabd-ed5a377a708f'
          + '&state=' + encodeURIComponent(String(data.random))
          + '&loginTypeIndex=' + idx;
        window.location.href = target;
      }
    } catch (_) {}
  }

  async function probeSessionNow() {
    if (announcedSession) return;
    try {
      var user = await apiGet('kullanici_bilgileri.uyap');
      if (user && !user.errorCode && normalizeUser(user)) {
        maybeAnnounceUser(user);
        return;
      }
    } catch (_) {}
    if (!announcedSession) {
      autoRedirectToEdevlet();
    }
  }

  if (document.readyState === 'loading') {
    window.addEventListener('DOMContentLoaded', function () { probeSessionNow(); });
  } else {
    probeSessionNow();
  }
})();
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::UyapEvent;

    #[test]
    fn portal_url_allowlist_permits_official_https_only_and_blocks_bypasses() {
        assert!(is_allowed_portal_url("https://uzlastirmaci.uyap.gov.tr/"));
        assert!(is_allowed_portal_url("https://uzlastirmaci.uyap.gov.tr:443/login.uyap?code=1"));
        assert!(is_allowed_portal_url("https://giris.turkiye.gov.tr/OAuth2AuthorizationServer/AuthorizationController"));
        assert!(is_allowed_portal_url("https://cdn.e-devlet.gov.tr/themes/izmir/js/app.js"));
        assert!(is_allowed_portal_url("about:blank"));

        // Scheme / host spoof / userinfo / backslash / port bypasses
        assert!(!is_allowed_portal_url("http://uzlastirmaci.uyap.gov.tr/"));
        assert!(!is_allowed_portal_url("https://uyap.gov.tr.evil.example/"));
        assert!(!is_allowed_portal_url("https://evil.example@uzlastirmaci.uyap.gov.tr/"));
        assert!(!is_allowed_portal_url("https://evil.example\\@uzlastirmaci.uyap.gov.tr/"));
        assert!(!is_allowed_portal_url("https://uzlastirmaci.uyap.gov.tr\\@evil.example/"));
        assert!(!is_allowed_portal_url("https://uzlastirmaci.uyap.gov.tr:8443/"));
        assert!(!is_allowed_portal_url("https://..uyap.gov.tr/"));
        assert!(!is_allowed_portal_url("javascript:alert(1)"));
        assert!(!is_allowed_portal_url("file:///C:/Windows/win.ini"));
    }

    #[test]
    fn ipc_origin_check_allows_only_uzlastirmaci_uyap() {
        assert!(is_trusted_ipc_origin("https://uzlastirmaci.uyap.gov.tr/"));
        assert!(is_trusted_ipc_origin("https://uzlastirmaci.uyap.gov.tr/portal"));
        assert!(is_trusted_ipc_origin("https://uzlastirmaci.uyap.gov.tr:443/"));

        assert!(!is_trusted_ipc_origin("https://giris.turkiye.gov.tr/"));
        assert!(!is_trusted_ipc_origin("https://evil.example@uzlastirmaci.uyap.gov.tr/"));
        assert!(!is_trusted_ipc_origin("http://uzlastirmaci.uyap.gov.tr/"));
        assert!(!is_trusted_ipc_origin("about:blank"));
        assert!(!is_trusted_ipc_origin(""));
    }

    #[test]
    fn ipc_events_deserialize_with_flexible_number_and_string_fields() {
        let accepted = r#"{"type":"case_accepted","dosya_id":123456,"birim_id":99}"#;
        let ev: UyapEvent = serde_json::from_str(accepted).unwrap();
        match ev {
            UyapEvent::CaseAccepted { dosya_id, birim_id } => {
                assert_eq!(dosya_id, "123456");
                assert_eq!(birim_id, "99");
            }
            other => panic!("unexpected: {other:?}"),
        }

        let session = r#"{"type":"session_ready","user":{"tcKimlikNo":10000000146,"adi":"AD","soyadi":"SOYAD","sicilNo":1234,"uzlastirmaciMi":"E"}}"#;
        let ev: UyapEvent = serde_json::from_str(session).unwrap();
        match ev {
            UyapEvent::SessionReady { user } => {
                assert_eq!(user.tc_kimlik_no, "10000000146");
                assert!(user.uzlastirmaci_mi);
                assert_eq!(user.sicil_no, "1234");
            }
            other => panic!("unexpected: {other:?}"),
        }
    }
}
