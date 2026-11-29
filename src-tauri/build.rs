use tauri_build::{Attributes, DefaultPermissionRule, InlinedPlugin};

fn main() {
    // Elke Rust-module is een inline Tauri-plugin. Meld hier zijn commands aan,
    // zodat de frontend ze mag aanroepen (zie capabilities/default.json).
    let attributes = Attributes::new().plugin(
        "clanky-core",
        InlinedPlugin::new()
            .commands(&["app_info", "settings_load", "settings_save"])
            .default_permission(DefaultPermissionRule::AllowAllCommands),
    );
    tauri_build::try_build(attributes).expect("tauri-build faalde");
}
