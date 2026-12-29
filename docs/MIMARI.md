# Kod yapısı

```text
crates/
  domain/       İş kuralları: taraf rolleri, temsil bağları, süre hesabı, adliye listesi
  persistence/  SQLite kayıtları, ZIP yedekleme ve geri yükleme
  documents/    Word şablon motoru, sayfa sığdırma, gömülü PDF dönüştürücü
  uyap/         UYAP ve e-Devlet bağlantısı, veri eşleme
  app-core/     Uygulama akışları, belge üretimi, otomatik güncelleme (updater.rs)
  ui/           Slint arayüzü ve pencere kodu
templates/      Word şablonları (exe içine gömülür)
scripts/        Paketleme ve denetim betikleri
```

## Çalışma klasörü

Program, exe'nin yanında (veya `--data-dir` ile verilen klasörde) şunları oluşturur:

| Yol | İçerik |
| --- | --- |
| `Veriler\data\uzlastirma.db` | Kayıtlar (SQLite) |
| `Veriler\backups\` | ZIP yedekleri |
| `Veriler\.uzlastirma-*` | Pencere, tema, sıralama ve güncelleme tercihleri (gizli) |
| `Veriler\hata-gunlugu.txt` | Beklenmeyen hata kaydı (kişisel veriler maskelenir) |
| `Dosyalar\` | Üretilen Word ve PDF belgeleri |
| `.uzlastirma-storage-id` | Veri klasörünün kimliği (gizli) |
| `Templates\` | Word şablonları (gizli klasör). Var olan dosyalara dokunulmaz, eksikler tamamlanır. |

## Otomatik güncelleme

1. Açılışta GitHub'ın `releases/latest` adresi ayrı bir iş parçacığında sorgulanır.
2. Yeni sürüm varsa paket ve `SHA256SUMS.txt` aynı anda indirilir. Yalnızca GitHub'a ait HTTPS adresleri kabul edilir.
3. Özet doğrulanır, paket program klasöründeki geçici bir klasöre açılır. Yalnızca `Uzlastirma.exe` alınır.
4. Kullanıcı programa dokunmadıysa program hemen yeniden başlar. Çalışıyorsa bir dakika boşta kalması veya programı kapatması beklenir. Açık dosya, kaydedilmemiş değişiklik, belge üretimi veya UYAP oturumu varken kendiliğinden yeniden başlatılmaz.
5. Program dosyası pencere kapandıktan sonra yeniden adlandırılarak değiştirilir. Değişim başarısız olursa eski sürüm geri konur.

`SHA256SUMS.txt` indirme hatalarını yakalar. Paketle aynı sürümde yayımlandığı için GitHub hesabının ele geçirilmesine karşı koruma sağlamaz.

`scripts/qa-guncelleme.ps1` bu akışı geliştirme derlemesiyle ve ağ kullanmadan uçtan uca dener.

## Bilinen sınırlar

- Windows'un Yüksek Karşıtlık renkleri ve "Metin boyutu" ayarı uygulanmaz. Ekran ölçeği (DPI) desteklenir.
- Sembolik bağlantılı klasörlere yazılmaz.
- Veritabanı yolu 260 karakteri aşarsa kayıtlar açılamaz ve kurtarma ekranı görünür.
