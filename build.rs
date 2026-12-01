//! Значок и версия в файле программы.

fn main() {
    println!("cargo:rerun-if-changed=icons/vervalivo.ico");
    let mut res = tauri_winres::WindowsResource::new();
    // номер 1: окно берёт значок отсюда же (LoadIconW с MAKEINTRESOURCE(1))
    res.set_icon_with_id("icons/vervalivo.ico", "1");
    res.set("ProductName", "Vervalivo");
    res.set("FileDescription", "Vervalivo");
    res.set("LegalCopyright", "© 2026 Baamich");
    // современный вид кнопок и полей Windows (Common Controls 6): нужен окну установщика
    res.set_manifest(
        r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <dependency>
    <dependentAssembly>
      <assemblyIdentity type="win32" name="Microsoft.Windows.Common-Controls" version="6.0.0.0"
        processorArchitecture="*" publicKeyToken="6595b64144ccf1df" language="*"/>
    </dependentAssembly>
  </dependency>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
</assembly>"#,
    );
    if let Err(e) = res.compile() {
        panic!("ресурсы Vervalivo: {e}");
    }
}
