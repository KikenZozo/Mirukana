use std::path::Path;
use std::time::Instant;

use mirukana_jp_core::JpDatabase;

fn main() -> anyhow::Result<()> {
    let t0 = Instant::now();
    let mut db = JpDatabase::open("mirukana_vocab.sqlite3")?;
    let (words, kanji) = db.import_jmdict_multilang(Path::new("data/dict"))?;
    let pitch = db.import_pitch_accents_tsv(Path::new("data/dict/accents.txt"))?;
    println!(
        "[Mirukana] Multi-language SQLite dictionary built in {:.2}s: {} JMdict entries + {} Kanji + {} Pitch Accents!",
        t0.elapsed().as_secs_f64(),
        words,
        kanji,
        pitch
    );
    Ok(())
}
