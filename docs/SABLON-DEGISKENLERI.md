# DOCX Şablon Değişkenleri Referansı

Bu uygulama, `Templates\` klasöründeki tüm `.docx` şablonlarında tek tip, kapanış işaretli **`{{grup.alan}}`** değişken biçimini kullanır.

- Değişken adları büyük/küçük harfe duyarsızdır (önerilen biçim: küçük harf, Türkçe karaktersiz).
- Kapanış işareti (`}}`) olduğu için Türkçe eklerle bitişik yazılabilir (ör. `{{taraf.ad}}'ın`, `({{ek_sure.gun}})`).
- Şablonda tanımlı olmayan bir `{{...}}` değişkeni kalırsa belge üretimi durdurulur ve eski belge korunur.
- Üretilen belgelerde yazar (`dc:creator`) bilgisi otomatik olarak uzlaştırmacı profilindeki ad-soyad ile doldurulur; eski şablon izleri (`lastModifiedBy`, `lastPrinted`) temizlenir.

---

## 1. Adliye ve Dosya

| Değişken | Açıklama | Örnek Çıktı |
|---|---|---|
| `{{adliye.buyuk}}` | Adli kurum adı (tamamı BÜYÜK, başlıklar için) | `İSTANBUL` |
| `{{adliye.ad}}` | Adli kurum adı (Başlık Düzeni, gövde metni için) | `İstanbul` |
| `{{dosya.uzlastirma_no}}` | Uzlaştırma bürosu numarası | `2026/1234` |
| `{{dosya.turu}}` | Süreç türü (`Soruşturma` veya `Kovuşturma`) | `Soruşturma` |
| `{{dosya.turu_kucuk}}` | Süreç türü küçük harf | `soruşturma` |
| `{{dosya.esas_no}}` | Soruşturma veya mahkeme esas numarası | `2026/5678` |
| `{{dosya.suc}}` | Uzlaştırma konusu suç / suçlar | `Hakaret` |
| `{{dosya.gorevlendirme_tarihi}}` | Görevlendirme tarihi | `10.03.2026` |
| `{{dosya.baslama_tarihi}}` | Uzlaştırma süresinin başlangıç tarihi | `12.03.2026` |
| `{{dosya.ek_sure}}` | Alınan ek süre özeti | `20 gün` / `20+20 gün` |
| `{{dosya.sure_gun}}` | Toplam uzlaştırma süresi (gün) | `50` |
| `{{dosya.sonuc}}` | Uzlaştırma sonucu | `UZLAŞMA EDİMSİZ SAĞLANMIŞTIR.` |
| `{{dosya.onay_makami}}` | Onay makamı (`Cumhuriyet Savcısı` veya `Hakim`) | `Cumhuriyet Savcısı` |

## 2. Uzlaştırmacı

| Değişken | Açıklama |
|---|---|
| `{{uzlastirmaci.ad_soyad}}` | Uzlaştırmacının adı ve soyadı |
| `{{uzlastirmaci.sicil_no}}` | Uzlaştırmacı sicil numarası |
| `{{uzlastirmaci.tckn}}` | Uzlaştırmacı T.C. kimlik numarası |
| `{{uzlastirmaci.telefon}}` | Uzlaştırmacı telefon numarası |
| `{{uzlastirmaci.iban}}` | Uzlaştırmacı banka IBAN numarası |
| `{{uzlastirmaci.banka}}` | Banka ve şube adı |

## 3. Taraf Bilgileri

| Değişken | Açıklama |
|---|---|
| `{{taraf.sifat}}` | Tarafın dosyadaki sıfatı (`Müşteki`, `Şüpheli`, `Vekil` vb.) |
| `{{taraf.ad}}` | Taraf adı |
| `{{taraf.soyad}}` | Taraf soyadı |
| `{{taraf.ad_soyad}}` | Temsil/vekalet bilgili tam ad (teklif ve raporda vekil/kanuni temsilci için otomatik kullanılır) |
| `{{taraf.tckn}}` | Taraf T.C. kimlik numarası |
| `{{taraf.baba_adi}}` | Baba adı |
| `{{taraf.anne_adi}}` | Anne adı |
| `{{taraf.dogum_yeri}}` | Doğum yeri |
| `{{taraf.dogum_tarihi}}` | Doğum tarihi |
| `{{taraf.adres}}` | Tebligat / yerleşim adresi |
| `{{taraf.telefon}}` | Telefon numarası |
| `{{taraf.baro_sicil}}` | Vekil teklif formunda baro adı ve sicil numarası |

*(Rapor şablonunda ikinci örnek taraf bloğu `{{taraf2.sifat}}`, `{{taraf2.ad}}`, `{{taraf2.soyad}}`, `{{taraf2.tckn}}`, `{{taraf2.adres}}` alanlarını kullanır; belge üretilirken dosya taraf sayısına göre otomatik çoğaltılır.)*

## 4. Rapor, Teklif, Ek Süre ve Ek Belgeler

| Değişken | Kullanıldığı Şablon | Açıklama |
|---|---|---|
| `{{rapor.yeri}}` | Uzlaştırma Raporu | Raporun düzenlendiği yer |
| `{{rapor.tarihi}}` | Uzlaştırma Raporu | Rapor düzenleme tarihi |
| `{{rapor.anlatim}}` | Uzlaştırma Raporu | Rapor anlatım metni |
| `{{teklif.secim}}` | Uzlaşma Teklif Formu | Seçilen taraf sıfatı satırında `X` işareti |
| `{{ek_sure.sira}}` | Ek Süre Dilekçesi | Birinci ek sürede boş, ikinci ek sürede `"ikinci "` |
| `{{ek_sure.gun}}` | Ek Süre Dilekçesi | Talep edilen ek süre gün sayısı |
| `{{ek_sure.son_tarih}}` | Ek Süre Dilekçesi | Esas alınan mevcut son tarih |
| `{{ek_sure.gerekce}}` | Ek Süre Dilekçesi | Ek süre talep gerekçesi |
| `{{ek_belge.ceza_infaz_kurumu}}` | SEGBİS Dilekçesi | Tarafın bulunduğu ceza infaz kurumu |
| `{{ek_belge.talimat_yeri}}` | İstinabe Dilekçesi | Talimat gönderilecek Cumhuriyet Başsavcılığı |
| `{{tebligat.taraf_sayisi}}` | Tebligat Talebi | Tebligat gönderilecek taraf adedi |
| `{{tebligat.teklif_sayfa_sayisi}}` | Tebligat Talebi | Toplam teklif formu sayfa adedi (`2 × taraf sayısı`) |
| `{{tarih.yil}}` | Tüm şablonlar | Güncel yıl (ör. `2026`, `2027` — sabit yıl yerine dinamik) |

## 5. Sayfa Düzeni

Boşluklar şablonda gerçek boş satırlardır; Word'de silinip çoğaltılabilir.

- **Rapor, imzaların arası:** İmza tablolarının arasındaki boş satır sayısı her imzanın altında yinelenir (standart şablonda 3). Arada boş satır yoksa eski sabit satır yüksekliği (880 twip) kullanılır.
- **Rapor, taşma:** Rapor iki sayfayı aşarsa `crates/documents/src/fit.rs` boş satırları ve aralıkları kademeli azaltır; yazılara dokunmaz.
- **Rapor, anlatım:** `{{rapor.anlatim}}` tek başına bir paragraftaysa anlatımın her satırı ayrı paragraf olur.
- **Teklif formu, imza kutuları:** Yüksekliği en az 2 cm (1134 twip, "en az" kuralı) olan ve içinde "İmza" geçen satırların yüksekliği her belgede yeniden hesaplanır. Şablondaki yükseklik yalnız başlangıç değeridir.
- **Teklif formu, ilk sayfa:** Sayfa dibinde artan pay "Teklifte Bulunan Uzlaştırmacının" bölümündeki `İmzası` satırının altına eklenir.
