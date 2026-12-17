fn main() {
    // Embeds assets/icon.ico as the exe icon (Explorer, taskbar, shortcuts).
    embed_resource::compile("assets/icon.rc", embed_resource::NONE).manifest_optional().unwrap();
}
