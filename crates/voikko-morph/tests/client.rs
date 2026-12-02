//! The real program through the MIT client crate.
use voikko_morph_client::{protocol::feature, Analyzer, Error, MAX_BATCH};

fn analyzer() -> Analyzer {
    Analyzer::builder().program(env!("CARGO_BIN_EXE_voikko-morph")).require_features([feature::WORDBASES, feature::PARTICIPLE, feature::BASES]).spawn().unwrap()
}

#[test]
fn the_client_analyzes_with_the_real_program() {
    let mut a = analyzer();
    let ready = a.ready();
    assert_eq!((ready.program.as_str(), ready.program_version.as_str(), ready.analyzer.as_str()), ("voikko-morph", env!("CARGO_PKG_VERSION"), "voikko"));
    assert_eq!(ready.lang, "fi");
    assert!(!ready.analyzer_version.is_empty());

    let r = a.analyze(&["kissat", "puussa", "xqzzv"]).unwrap();
    assert!(r[0].iter().any(|x| x.baseform == "kissa" && x.number == "plural"), "{:?}", r[0]);
    assert!(r[1].iter().any(|x| x.baseform == "puu" && x.case == "sisaolento"), "{:?}", r[1]);
    assert!(r[2].is_empty());
    assert!(a.analyze(&["rakastettu"]).unwrap()[0].iter().any(|x| !x.participle.is_empty() && x.wordbases.contains("(rakastaa)")));
    assert!(a.analyze(&["ratkaisseet"]).unwrap()[0].iter().any(|x| x.bases == ["ratkaista"]));
}

#[test]
fn more_words_than_one_batch_are_split_transparently() {
    let mut a = analyzer();
    let words: Vec<&str> = ["kissat", "talossa", "juoksi"].iter().copied().cycle().take(MAX_BATCH + 10).collect();
    let r = a.analyze(&words).unwrap();
    assert_eq!(r.len(), words.len());
    for i in [0, 1, MAX_BATCH - 1, MAX_BATCH, MAX_BATCH + 9] {
        let base = ["kissa", "talo", "juosta"][i % 3];
        assert!(r[i].iter().any(|x| x.baseform == base), "word {i}: {:?}", r[i]);
    }
    // the session keeps working
    assert!(a.analyze(&["valot"]).unwrap()[0].iter().any(|x| x.baseform == "valo"));
}

#[test]
fn an_unknown_language_is_rejected() {
    let err = Analyzer::builder().program(env!("CARGO_BIN_EXE_voikko-morph")).lang("xx").spawn().unwrap_err();
    assert!(matches!(&err, Error::Rejected { id: None, code, .. } if code == "unsupported_lang"), "{err}");
}
