mod modules;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = modules::register(tauri::Builder::default());
    builder
        .run(tauri::generate_context!())
        .expect("Clanky kon niet starten");
}
