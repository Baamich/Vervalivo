//! Значок, версия и манифест в файлах программы: у браузера и установщика манифесты разные.

#[cfg(windows)]
use std::path::PathBuf;

/// Общая часть манифеста: современный вид кнопок и полей Windows (Common Controls 6) — нужен окну
/// установщика — и Windows 10 и новее.
#[cfg(windows)]
const COMMON: &str = r#"  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>"#;

/// Пакет Vervalivo (`package/AppxManifest.xml`): с ним Windows считает браузер и все процессы
/// WebView2 одним приложением. Пакет не зарегистрирован — exe работает как обычно. Только у
/// браузера: удостоверение получает любой exe с этой строкой, а установщик удаляет пакет, и
/// Windows закрыла бы его вместе с пакетом.
#[cfg(windows)]
const PACKAGE: &str = r#"  <msix xmlns="urn:schemas-microsoft-com:msix.v1" publisher="CN=Vervalivo Package"
    packageName="Vervalivo" applicationId="Vervalivo"/>"#;

fn main() {
    // ресурсы exe — только у Windows; на Linux и macOS значок кладут скрипты установки
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    windows_resources();
}

#[cfg(not(windows))]
fn windows_resources() {}

#[cfg(windows)]
fn windows_resources() {
    println!("cargo:rerun-if-changed=icons/vervalivo.ico");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    // описание браузера — его имя в Диспетчере задач и микшере, не менять
    for (bin, description, package) in [
        ("vervalivo", "Vervalivo", true),
        ("vervalivo-setup", "Vervalivo Setup", false),
    ] {
        let mut res = tauri_winres::WindowsResource::new();
        // номер 1: окно берёт значок отсюда же (LoadIconW с MAKEINTRESOURCE(1))
        res.set_icon_with_id("icons/vervalivo.ico", "1");
        res.set("ProductName", "Vervalivo");
        res.set("FileDescription", description);
        // кто сделал и как файл называется: без этих строк exe безымянный, а такие антивирусы
        // подозревают чаще (`.claude/docs/security.md`, «Ложные срабатывания»)
        res.set("CompanyName", "Baamich");
        res.set("InternalName", bin);
        res.set("OriginalFilename", &format!("{bin}.exe"));
        res.set("LegalCopyright", "© 2026 Baamich");
        let package = if package { PACKAGE } else { "" };
        res.set_manifest(&format!(
            "<assembly xmlns=\"urn:schemas-microsoft-com:asm.v1\" manifestVersion=\"1.0\">\n\
             {package}\n{COMMON}\n</assembly>"
        ));
        // свой файл ресурсов на каждый exe: у embed-resource имя выхода — по имени файла
        let rc = out.join(format!("{bin}.rc"));
        if let Err(e) = res.write_resource_file(&rc) {
            panic!("ресурсы {bin}: {e}");
        }
        embed_resource::compile_for(&rc, [bin], embed_resource::NONE)
            .manifest_required()
            .unwrap_or_else(|e| panic!("ресурсы {bin}: {e}"));
    }
}
