//! Replay saved recordings, oldest first, through one long-lived Transcriber, as the app does:
//!   cargo run --release --example replay_recordings -- [model] [lang]
use dictate::engine;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let model = args.get(1).map(String::as_str).unwrap_or("turbo");
    let lang = args.get(2).cloned().unwrap_or("en".into());
    let dir = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join("Library/Application Support/Dictate/recordings");
    let mut clips: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).collect();
    clips.sort();
    let mut t = engine::Transcriber::load(&engine::model_path(model)).unwrap();
    let prompt = dictate::Config::load().vocabulary;
    for clip in clips {
        let pcm: Vec<f32> = std::fs::read(&clip).unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
        let tr = t.transcribe(&pcm, Some(&lang), &prompt).unwrap();
        println!("{} {:.2} {:?}", clip.file_stem().unwrap().to_string_lossy(), tr.avg_logprob, tr.text);
    }
}
