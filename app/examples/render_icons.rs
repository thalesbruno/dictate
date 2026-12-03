//! Writes the menu bar glyphs as raw RGBA files, for previewing:
//!   cargo run --example render_icons -- /tmp/icons && ffmpeg -f rawvideo -pix_fmt rgba -s 36x36 -i /tmp/icons/idle.rgba idle.png
use dictate::icon::{render, Glyph};
fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| ".".into());
    std::fs::create_dir_all(&dir).unwrap();
    for (name, g) in [("idle", Glyph::Idle), ("recording", Glyph::Recording), ("busy", Glyph::Busy), ("off", Glyph::Off)] {
        std::fs::write(format!("{dir}/{name}.rgba"), render(g)).unwrap();
    }
}
