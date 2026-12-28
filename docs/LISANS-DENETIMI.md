# Üçüncü taraf lisansları

Projenin kendi kodu [AGPL-3.0-only](../LICENSE.TXT) ile lisanslıdır. Dağıtım paketindeki `LISANSLAR.txt`, Windows x64 programında kullanılan bileşenlerin listesini, lisans metinlerini ve telif bildirimlerini içerir.

| Kaynak | İçerik |
| --- | --- |
| `crates/ui/assets/third-party-licenses.txt` | Paket adı, sürüm ve lisans listesi. Programda **Ayarlar ve hakkında** ekranında da gösterilir. |
| `crates/ui/assets/third-party-notices.txt` | Tam lisans metinleri ve telif bildirimleri |

Paketleme betiği bu iki dosyayı `LISANSLAR.txt` olarak birleştirir. Cargo paketleri dışında SQLite (kamu malı), Rust standart kitaplığı, Unicode verileri ile Feather, Fluent ve Material simgeleri de listededir.

## Slint

Arayüz kitaplığı Slint 1.19.1, `LicenseRef-Slint-Royalty-free-2.0` seçeneğiyle kullanılır. Bu lisansın istediği **Made with Slint** rozeti [README](../README.md) sayfasında ve sürüm notlarında yer alır; kaldırmayın. Rozet © SixtyFPS GmbH, [CC BY-ND 4.0](https://creativecommons.org/licenses/by-nd/4.0/). [Slint lisansı](https://slint.dev/legal/royalty-free/2.0/)

## Denetim

```powershell
powershell -ExecutionPolicy Bypass -File scripts\qa-lisans.ps1
```

Betik listeyi kilitli Cargo ağacıyla karşılaştırır ve CI'da her değişiklikte çalışır. Bir bağımlılık, simge veya Rust sürümü değişirse `third-party-notices.txt` dosyasını da güncelleyin.
