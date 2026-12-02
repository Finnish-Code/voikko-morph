//! Prints the readings of the words given as arguments.
//!
//! ```sh
//! cargo run -p voikko-morph-client --example analyze -- kissat puussa
//! ```
//!
//! The program is found through `VOIKKO_MORPH` (a path, or `off`), then `PATH`.
use voikko_morph_client::{protocol::feature, Analyzer, Error};

fn main() -> Result<(), Error> {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let mut analyzer = Analyzer::builder().env_var("VOIKKO_MORPH").require_features([feature::WORDBASES]).spawn()?;
    let ready = analyzer.ready();
    println!("{} {}, {} {}", ready.program, ready.program_version, ready.analyzer, ready.analyzer_version);
    for (word, readings) in words.iter().zip(analyzer.analyze(&words)?) {
        let bases: Vec<&str> = readings.iter().map(|r| r.baseform.as_str()).collect();
        println!("{word}: {}", if bases.is_empty() { "(unknown)".to_string() } else { bases.join(", ") });
    }
    Ok(())
}
