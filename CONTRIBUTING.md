# Katkı rehberi

Hata bildirimi ve öneriler için [Issues](https://github.com/MetoisTaken/uzlastirma/issues) sayfasını kullanın. Büyük bir değişikliğe başlamadan önce konuyu orada açın.

## Gerekenler

- Windows 10 veya 11 (64 bit)
- Rust 1.85 veya üzeri, `x86_64-pc-windows-msvc`
- Visual Studio Build Tools (C++ masaüstü geliştirme)

## Denetimler

```powershell
# Birim ve bütünleştirme testleri
cargo test --workspace --locked

# Üçüncü taraf lisans listesi
powershell -ExecutionPolicy Bypass -File scripts\qa-lisans.ps1

# Otomatik güncelleme (gerçek pencereyle, ağsız)
cargo build -p uzlastirma-ui
powershell -ExecutionPolicy Bypass -File scripts\qa-guncelleme.ps1

# Dağıtım paketi
powershell -ExecutionPolicy Bypass -File scripts\publish-windows.ps1 -VerifyBinary
```

Diğer `scripts\qa-*.ps1` betikleri ekranları, klavyeyi, erişilebilirliği ve belge çıktısını gerçek pencerede dener. Aynı anda birden fazlasını çalıştırmayın.

## Pull request kuralları

1. Kullanıcının `Veriler\`, `Dosyalar\` ve `Templates\` klasörlerini bozabilecek veya sessizce değiştirebilecek kod kabul edilmez.
2. Testlerde, görüntülerde ve şablonlarda gerçek kişi veya dosya bilgisi kullanmayın.
3. Yeni bir bağımlılığın lisansı AGPL-3.0 ile uyumlu olmalı. `crates/ui/assets` altındaki lisans dosyalarını da güncelleyin.
4. Derleme uyarı vermemeli.

## Yeni sürüm yayınlama

1. `Cargo.toml` içindeki `[workspace.package]` sürümünü yükseltin ve `cargo check` ile `Cargo.lock` dosyasını güncelleyin.
2. `CHANGELOG.md` dosyasına `## [1.2.0] - 2027-01-15` biçiminde bir bölüm ekleyin. Bu metin sürüm notu olur ve programda gösterilir.
3. Değişikliği `main` dalına alın, sonra etiketi gönderin:

   ```powershell
   git tag v1.2.0
   git push origin v1.2.0
   ```

Gerisini GitHub Actions yapar: testleri çalıştırır, paketi derler ve sürümü yayımlar. Açık olan programlar yeni sürümü bir sonraki açılışta alır.
