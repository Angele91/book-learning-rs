//! Wikcionario on this machine: the Wiktionary of the app's language, as
//! wiktextract publishes it on kaikki.org, downloaded once and indexed into a
//! SQLite file of its own (it can be deleted and built again).
//!
//! Both steps write to a `.part` file renamed when whole, so work cut short is
//! never used. Wiktionary text is CC BY-SA (see THIRD_PARTY.md).

use std::{
    error::Error,
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use bl_core::dictionary::{Definition, Query};
use flate2::read::MultiGzDecoder;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::Value;

/// The most senses in a definition.
const SENSES: usize = 3;

/// The compressed bytes and how many there are (0 when not said).
pub type Fetch = fn(&str) -> Result<(Box<dyn Read>, u64), String>;

#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Idle,
    Downloading { done: u64, total: u64 },
    Indexing,
    Failed(String),
}

static PHASE: Mutex<Phase> = Mutex::new(Phase::Idle);

pub fn phase() -> Phase {
    PHASE.lock().unwrap().clone()
}

pub fn busy() -> bool {
    matches!(phase(), Phase::Downloading { .. } | Phase::Indexing)
}

fn set_phase(phase: Phase) {
    *PHASE.lock().unwrap() = phase;
}

pub fn index_path(dir: &Path, lang: &str) -> PathBuf {
    dir.join(format!("wiktionary-{lang}.db"))
}

fn download_path(dir: &Path, lang: &str) -> PathBuf {
    dir.join(format!("wiktionary-{lang}.jsonl.gz"))
}

/// Left by deleting the dictionary: it is not fetched again on its own.
fn removed_path(dir: &Path, lang: &str) -> PathBuf {
    dir.join(format!("wiktionary-{lang}.removed"))
}

fn part(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".part");
    p.into()
}

/// The dictionary's file on kaikki.org.
pub fn kaikki(lang: &str) -> Result<(Box<dyn Read>, u64), String> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(30))
        // About 100 MB: no limit on the whole transfer.
        .timeout(None)
        .build()
        .map_err(|e| e.to_string())?;
    let res = client
        .get(format!("https://kaikki.org/{lang}wiktionary/raw-wiktextract-data.jsonl.gz"))
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| e.to_string())?;
    let total = res.content_length().unwrap_or(0);
    Ok((Box::new(res), total))
}

/// At launch: fetched unless it is here or the reader deleted it.
pub fn start_if_missing(dir: &Path, lang: &'static str) {
    if !index_path(dir, lang).is_file() && !removed_path(dir, lang).is_file() {
        start(dir, lang, kaikki);
    }
}

/// Downloads and indexes on a thread of its own, unless one already is.
pub fn start(dir: &Path, lang: &'static str, fetch: Fetch) {
    {
        let mut phase = PHASE.lock().unwrap();
        if matches!(*phase, Phase::Downloading { .. } | Phase::Indexing) {
            return;
        }
        *phase = Phase::Downloading { done: 0, total: 0 };
    }
    let _ = fs::remove_file(removed_path(dir, lang));
    let dir = dir.to_path_buf();
    std::thread::spawn(move || {
        set_phase(match install(&dir, lang, fetch, set_phase) {
            Ok(()) => Phase::Idle,
            Err(e) => {
                eprintln!("wiktionary: {e}");
                Phase::Failed(e.to_string())
            }
        });
    });
}

/// Takes the dictionary away.
pub fn delete(dir: &Path, lang: &str) {
    let (db, gz) = (index_path(dir, lang), download_path(dir, lang));
    for path in [part(&db), part(&gz), db, gz] {
        let _ = fs::remove_file(path);
    }
    let _ = fs::write(removed_path(dir, lang), "");
}

/// Downloads (unless a whole download is already there) and builds the index.
fn install(dir: &Path, lang: &str, fetch: Fetch, mut report: impl FnMut(Phase)) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(dir)?;
    let gz = download_path(dir, lang);
    if !gz.is_file() {
        let (mut from, total) = fetch(lang)?;
        let half = part(&gz);
        let mut out = fs::File::create(&half)?;
        let mut buf = vec![0u8; 1 << 16];
        let mut done = 0u64;
        loop {
            report(Phase::Downloading { done, total });
            let n = from.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            done += n as u64;
        }
        if done < total {
            return Err(format!("la descarga se cortó ({done} de {total} bytes)").into());
        }
        out.sync_all()?;
        fs::rename(&half, &gz)?;
    }
    report(Phase::Indexing);
    let db = index_path(dir, lang);
    let half = part(&db);
    let _ = fs::remove_file(&half);
    let built = build(&gz, &half);
    // Done with it; and one that cannot be read is downloaded again.
    fs::remove_file(&gz)?;
    built?;
    fs::rename(&half, &db)?;
    Ok(())
}

/// The index of a gzipped JSON-lines extract, read line by line.
fn build(gz: &Path, db: &Path) -> Result<(), Box<dyn Error>> {
    let mut conn = Connection::open(db)?;
    // A half-built file is thrown away, so no journal.
    conn.pragma_update(None, "journal_mode", "OFF")?;
    conn.execute_batch(
        "CREATE TABLE entries (key TEXT, lang TEXT, word TEXT, pos TEXT, senses TEXT, UNIQUE (key, lang, word, pos));
         CREATE TABLE links (key TEXT, lang TEXT, lemma TEXT, PRIMARY KEY (key, lang, lemma)) WITHOUT ROWID;",
    )?;
    let tx = conn.transaction()?;
    {
        let mut entry = tx.prepare(
            "INSERT INTO entries VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO UPDATE
             SET senses = senses || char(10) || excluded.senses WHERE instr(senses, excluded.senses) = 0",
        )?;
        let mut link = tx.prepare("INSERT OR IGNORE INTO links VALUES (?1, ?2, ?3)")?;
        let mut lines = BufReader::new(MultiGzDecoder::new(fs::File::open(gz)?));
        let mut line = Vec::new();
        while {
            line.clear();
            lines.read_until(b'\n', &mut line)? > 0
        } {
            let Ok(record) = serde_json::from_slice::<Value>(&line) else { continue };
            let (Some(word), Some(lang)) = (record["word"].as_str(), record["lang_code"].as_str()) else { continue };
            // Only single words can be clicked on.
            if word.contains(' ') {
                continue;
            }
            let mut senses = Vec::new();
            for sense in list(&record["senses"]) {
                let lemmas = list(&sense["form_of"]);
                for lemma in lemmas.iter().filter_map(|f| f["word"].as_str()) {
                    link.execute(params![word.to_lowercase(), lang, lemma])?;
                }
                if lemmas.is_empty()
                    && senses.len() < SENSES
                    && let Some(text) = sense_text(sense)
                {
                    senses.push(text);
                }
            }
            if senses.is_empty() {
                continue;
            }
            let pos = record["pos_title"].as_str().unwrap_or_default();
            entry.execute(params![word.to_lowercase(), lang, word, pos, senses.join("\n")])?;
            // The lemma's table of inflected forms.
            for form in list(&record["forms"]).iter().filter_map(|f| f["form"].as_str()) {
                if let Some(form) = single_word(form)
                    && form != word
                {
                    link.execute(params![form.to_lowercase(), lang, word])?;
                }
            }
        }
    }
    let empty: bool = tx.query_row("SELECT NOT EXISTS (SELECT 1 FROM entries)", [], |r| r.get(0))?;
    if empty {
        return Err("el archivo no tiene ninguna palabra".into());
    }
    tx.commit()?;
    Ok(())
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// A form as one word: «me arrepiento» is «arrepiento», «haber ido» is none.
fn single_word(form: &str) -> Option<&str> {
    match form.split_once(' ') {
        None => Some(form),
        Some(("me" | "te" | "se" | "nos" | "os", rest)) if !rest.contains(' ') => Some(rest),
        Some(_) => None,
    }
}

/// A sense's gloss on one line, its usage tags first: «(coloquial) Rocín.»
fn sense_text(sense: &Value) -> Option<String> {
    // A nested gloss comes after the ones it hangs from.
    let gloss = list(&sense["glosses"]).last()?.as_str()?.split_whitespace().collect::<Vec<_>>().join(" ");
    if gloss.is_empty() {
        return None;
    }
    // Fields (`Milicia`) are raw tags, capitalised; the rest there is grammar.
    let fields = list(&sense["raw_tags"]).iter().filter_map(Value::as_str).filter(|t| t.starts_with(char::is_uppercase));
    let usage = list(&sense["tags"]).iter().filter_map(Value::as_str).filter_map(usage_tag);
    let tags: Vec<&str> = usage.chain(fields).collect();
    Some(if tags.is_empty() { gloss } else { format!("({}) {gloss}", tags.join(", ")) })
}

/// wiktextract's usage and region tags, in Spanish; grammar tags are none.
fn usage_tag(tag: &str) -> Option<&str> {
    Some(match tag {
        "colloquial" => "coloquial",
        "outdated" => "anticuado",
        "obsolete" => "obsoleto",
        "archaic" => "arcaico",
        "rare" => "poco usado",
        "literary" => "literario",
        "poetic" => "poético",
        "figurative" => "figurado",
        "vulgar" => "vulgar",
        "derogatory" => "despectivo",
        "jocular" => "jocoso",
        "ironic" => "irónico",
        "rural" => "rural",
        "Spain" => "España",
        "Mexico" => "México",
        "America" => "América",
        "Peru" => "Perú",
        "Panama" => "Panamá",
        "Andalusia" => "Andalucía",
        "Dominican-Republic" => "República Dominicana",
        "El-Salvador" => "El Salvador",
        "Costa-Rica" => "Costa Rica",
        "Puerto-Rico" => "Puerto Rico",
        "Argentina" | "Bolivia" | "Chile" | "Colombia" | "Cuba" | "Ecuador" | "Guatemala" | "Honduras" | "Nicaragua"
        | "Paraguay" | "Uruguay" | "Venezuela" | "Lunfardo" => tag,
        _ => return None,
    })
}

/// What the index in `dir` says of the word: in the book's language first,
/// then in the answer's. `None` with no index.
pub fn lookup(dir: &Path, query: &Query) -> Option<Definition> {
    let db = index_path(dir, &query.language);
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let book = query.book_language.split(['-', '_']).next().unwrap_or_default().to_lowercase();
    let key = query.word.to_lowercase();
    [&book, &query.language].into_iter().find_map(|lang| {
        entry(&conn, &key, lang, &query.word).or_else(|| {
            let mut links = conn.prepare("SELECT lemma FROM links WHERE key = ?1 AND lang = ?2 ORDER BY lemma").ok()?;
            let lemmas = links.query_map([&key, lang], |r| r.get::<_, String>(0)).ok()?;
            lemmas.flatten().find_map(|lemma| entry(&conn, &lemma.to_lowercase(), lang, &lemma))
        })
    })
}

/// The headword under `key`, the one written like `word` before the others.
fn entry(conn: &Connection, key: &str, lang: &str, word: &str) -> Option<Definition> {
    conn.query_row(
        "SELECT word, pos, senses FROM entries WHERE key = ?1 AND lang = ?2
         ORDER BY word = ?3 DESC, word = ?1 DESC, rowid LIMIT 1",
        [key, lang, word],
        |r| {
            let senses: String = r.get(2)?;
            let mut first: Vec<&str> = Vec::new();
            for sense in senses.lines() {
                if first.len() < SENSES && !first.contains(&sense) {
                    first.push(sense);
                }
            }
            Ok(Definition {
                lemma: r.get(0)?,
                part_of_speech: r.get(1)?,
                definition: first.join(" "),
                in_context: None,
            })
        },
    )
    .ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use flate2::{Compression, write::GzEncoder};

    use super::*;

    /// A tiny extract in kaikki's format.
    pub(crate) fn fixture() -> Vec<u8> {
        let lines = [
            r#"{"word":"ensillar","lang_code":"es","pos_title":"Verbo transitivo","senses":[{"glosses":["Poner la silla a una caballería."]},{"glosses":["Domar."],"tags":["outdated","transitive"],"raw_tags":["Milicia","úsase también como pronominal"]}],"forms":[{"form":"ensillaba"},{"form":"me ensillo"},{"form":"haber ensillado"}]}"#,
            r#"{"word":"ensillado","lang_code":"es","pos_title":"Forma verbal","senses":[{"glosses":["Participio de ensillar."],"tags":["form-of"],"form_of":[{"word":"ensillar"}]}]}"#,
            r#"{"word":"saddle","lang_code":"en","pos_title":"Sustantivo","senses":[{"glosses":["Silla de montar."]}]}"#,
            "not json",
        ];
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(lines.join("\n").as_bytes()).unwrap();
        gz.finish().unwrap()
    }

    fn fake(_: &str) -> Result<(Box<dyn Read>, u64), String> {
        let bytes = fixture();
        let total = bytes.len() as u64;
        Ok((Box::new(std::io::Cursor::new(bytes)), total))
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bl-app-wiktionary-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ask(dir: &Path, word: &str, book: &str) -> Option<Definition> {
        let query = Query {
            word: word.into(),
            sentence: String::new(),
            title: String::new(),
            language: "es".into(),
            book_language: book.into(),
        };
        lookup(dir, &query)
    }

    #[test]
    fn a_word_is_found_by_its_lemma_its_forms_and_in_any_case() {
        let dir = temp("lookup");
        install(&dir, "es", fake, |_| {}).unwrap();
        assert!(!download_path(&dir, "es").exists(), "the download is deleted");
        let want = Definition {
            lemma: "ensillar".into(),
            part_of_speech: "Verbo transitivo".into(),
            definition: "Poner la silla a una caballería. (anticuado, Milicia) Domar.".into(),
            in_context: None,
        };
        // Lemma, form from the table, clitic form, form-of entry, other case.
        for word in ["ensillar", "ensillaba", "ensillo", "ensillado", "Ensillaba", "ENSILLAR"] {
            assert_eq!(ask(&dir, word, "es-ES"), Some(want.clone()), "{word}");
        }
        assert_eq!(ask(&dir, "saddle", "en").map(|d| d.definition), Some("Silla de montar.".into()));
        assert_eq!(ask(&dir, "saddle", ""), None, "another language's word");
        assert_eq!(ask(&dir, "zzz", ""), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn work_cut_short_is_not_used_and_is_done_again() {
        let dir = temp("half");
        fs::write(part(&download_path(&dir, "es")), "half").unwrap();
        fs::write(part(&index_path(&dir, "es")), "half").unwrap();
        assert_eq!(ask(&dir, "ensillar", ""), None);
        // A connection that ends early leaves nothing to be used.
        let cut: Fetch = |lang| fake(lang).map(|(from, total)| (from, total + 1));
        assert!(install(&dir, "es", cut, |_| {}).is_err());
        assert!(!download_path(&dir, "es").exists() && !index_path(&dir, "es").exists());
        // A broken file is thrown away, to be downloaded again.
        fs::write(download_path(&dir, "es"), &fixture()[..40]).unwrap();
        assert!(install(&dir, "es", fake, |_| {}).is_err());
        assert!(!download_path(&dir, "es").exists() && !index_path(&dir, "es").exists());
        install(&dir, "es", fake, |_| {}).unwrap();
        assert!(ask(&dir, "ensillar", "").is_some());
        fs::remove_dir_all(&dir).unwrap();
    }
}
