//! `voikko-morph`: a morphology process. It loads libvoikko and the language's dictionary and
//! answers morphology requests with the protocol `voikko-morph/1`
//! ([`voikko_morph_client::protocol`]) over stdio.
//!
//! License: GPL-2.0-or-later. The Finnish dictionary data (voikko-fi) is GPL 2 or later only, so
//! it is loaded in this separate program alone: a client (for example the MIT-licensed
//! `voikko-morph-client` crate) does not link libvoikko and talks to this program over the
//! protocol only.
//!
//! The program has no side effects: it reads stdin and writes replies to stdout and errors to
//! stderr. `--version` prints the program version and the protocol.
//!
//! SPDX-License-Identifier: GPL-2.0-or-later
mod voikko;

use std::io::{BufRead, Write};
use voikko_morph_client::protocol::{code, feature, Ready, Reply, Request, MAX_BATCH, PROTOCOL, VERSION};
const PROGRAM: &str = env!("CARGO_PKG_NAME");
const PROGRAM_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The optional reading fields this program fills (`ready.features`).
const FEATURES: &[&str] = &[feature::WORDBASES, feature::PARTICIPLE, feature::BASES];

fn send(out: &mut impl Write, reply: &Reply) -> std::io::Result<()> {
    let line = serde_json::to_string(reply).map_err(std::io::Error::other)?;
    out.write_all(line.as_bytes())?;
    out.write_all(b"\n")?;
    out.flush()
}

fn error(id: Option<u64>, code: &str, message: impl Into<String>) -> Reply {
    Reply::Error { id, code: code.to_string(), message: message.into() }
}

/// Serves one connection. Returns the process exit code.
fn serve(input: impl BufRead, out: &mut impl Write) -> std::io::Result<i32> {
    let mut lines = input.lines();
    // 1. handshake
    let Some(first) = lines.next().transpose()? else { return Ok(0) };
    let (lang, vk) = match serde_json::from_str::<Request>(&first) {
        Ok(Request::Hello { protocol, version, lang }) => {
            if protocol != PROTOCOL || version != VERSION {
                send(out, &error(None, code::UNSUPPORTED_VERSION, format!("supported: {PROTOCOL}/{VERSION}, got {protocol}/{version}")))?;
                return Ok(2);
            }
            match voikko::Voikko::new(&lang) {
                Ok(v) => (lang, v),
                Err(why) => {
                    send(out, &error(None, code::UNSUPPORTED_LANG, format!("{lang}: {why}")))?;
                    return Ok(2);
                }
            }
        }
        Ok(_) => {
            send(out, &error(None, code::BAD_REQUEST, "expected hello"))?;
            return Ok(2);
        }
        Err(e) => {
            send(out, &error(None, code::BAD_REQUEST, e.to_string()))?;
            return Ok(2);
        }
    };
    let mut ready = Ready::new(lang);
    ready.program = PROGRAM.to_string();
    ready.program_version = PROGRAM_VERSION.to_string();
    ready.analyzer = "voikko".to_string();
    ready.analyzer_version = voikko::Voikko::version();
    ready.features = FEATURES.iter().map(|f| f.to_string()).collect();
    send(out, &Reply::Ready(ready))?;
    // 2. batches
    for line in lines {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Request>(&line) {
            Ok(Request::Analyze { id, words }) if words.len() > MAX_BATCH => error(Some(id), code::BAD_REQUEST, format!("batch over {MAX_BATCH} words")),
            Ok(Request::Analyze { id, words }) => Reply::Readings { id, words: words.iter().map(|w| vk.analyze(w)).collect() },
            Ok(Request::Hello { .. }) => error(None, code::BAD_REQUEST, "hello already received"),
            Err(e) => error(None, code::BAD_REQUEST, e.to_string()),
        };
        send(out, &reply)?;
    }
    Ok(0)
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--version") {
        println!("{PROGRAM} {PROGRAM_VERSION} ({PROTOCOL}/{VERSION}, libvoikko {})", voikko::Voikko::version());
        return;
    }
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    let code = match serve(stdin.lock(), &mut stdout) {
        Ok(code) => code,
        // closed pipe or read error: the client is gone
        Err(e) => {
            eprintln!("{PROGRAM}: {e}");
            1
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(input: &str) -> (i32, Vec<serde_json::Value>) {
        let mut out = Vec::new();
        let code = serve(input.as_bytes(), &mut out).unwrap();
        let lines = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        (code, lines)
    }

    #[test]
    fn handshake_and_batch() {
        let (code, r) =
            run("{\"type\":\"hello\",\"protocol\":\"voikko-morph\",\"version\":1,\"lang\":\"fi\"}\n{\"type\":\"analyze\",\"id\":3,\"words\":[\"viidessä\",\"voisitko\",\"eiliselle\",\"xqzzv\"]}\n");
        assert_eq!(code, 0);
        assert_eq!(r[0]["type"], "ready");
        assert_eq!(r[0]["version"], 1);
        assert_eq!(r[1]["type"], "readings");
        assert_eq!(r[1]["id"], 3);
        let w: Vec<Vec<voikko_morph_client::Reading>> = serde_json::from_value(r[1]["words"].clone()).unwrap();
        assert_eq!(w.len(), 4);
        assert!(w[0].iter().any(|a| a.baseform == "viisi" && a.class == "lukusana" && a.case == "sisaolento"));
        assert!(w[1].iter().any(|a| a.baseform == "voida" && a.mood == "conditional" && a.question && a.person == "2"));
        assert!(w[2].iter().any(|a| a.baseform == "eilinen"));
        assert!(w[3].is_empty());
    }

    #[test]
    fn a_participle_reading_carries_word_bases_and_the_participle() {
        let (code, r) = run("{\"type\":\"hello\",\"protocol\":\"voikko-morph\",\"version\":1,\"lang\":\"fi\"}\n{\"type\":\"analyze\",\"id\":1,\"words\":[\"rakastettu\",\"talo\"]}\n");
        assert_eq!(code, 0);
        assert!(r[0]["features"].as_array().unwrap().iter().any(|f| f == "wordbases"));
        let w: Vec<Vec<voikko_morph_client::Reading>> = serde_json::from_value(r[1]["words"].clone()).unwrap();
        assert!(w[0].iter().any(|a| !a.participle.is_empty() && a.wordbases.contains("(rakastaa)")));
        assert!(w[1].iter().all(|a| a.participle.is_empty()));
        // an empty field is omitted, a filled one is serialized
        assert!(r[1]["words"][1][0].get("participle").is_none());
        assert!(r[1]["words"][0].as_array().unwrap().iter().any(|a| a["participle"].is_string() && a["wordbases"].is_string()));
    }

    #[test]
    fn a_reading_carries_the_base_forms_of_its_parts() {
        let (code, r) = run("{\"type\":\"hello\",\"protocol\":\"voikko-morph\",\"version\":1,\"lang\":\"fi\"}\n{\"type\":\"analyze\",\"id\":1,\"words\":[\"ratkaisseet\",\"taivutusongelman\",\"kuultuansa\",\"tuli\",\"123\"]}\n");
        assert_eq!(code, 0);
        assert!(r[0]["features"].as_array().unwrap().iter().any(|f| f == "bases"));
        let w: Vec<Vec<voikko_morph_client::Reading>> = serde_json::from_value(r[1]["words"].clone()).unwrap();
        let bases = |i: usize| -> Vec<Vec<String>> { w[i].iter().map(|a| a.bases.clone()).collect() };
        assert!(bases(0).contains(&vec!["ratkaista".to_string()]), "{:?}", w[0]);
        assert!(bases(1).contains(&vec!["taivuttaa".to_string(), "ongelma".to_string()]), "{:?}", w[1]);
        assert!(bases(1).contains(&vec!["taivutus".to_string(), "ongelma".to_string()]), "{:?}", w[1]);
        assert!(bases(2).contains(&vec!["kuulla".to_string()]), "{:?}", w[2]);
        assert!(bases(3).contains(&vec!["tulla".to_string()]) && bases(3).contains(&vec!["tuli".to_string()]), "{:?}", w[3]);
        // no bases: the field is omitted
        assert!(r[1]["words"][4].as_array().unwrap().iter().all(|a| a.get("bases").is_none()));
    }

    #[test]
    fn a_wrong_version_or_language_is_rejected() {
        let (code, r) = run("{\"type\":\"hello\",\"protocol\":\"voikko-morph\",\"version\":2,\"lang\":\"fi\"}\n");
        assert_eq!((code, r[0]["code"].as_str()), (2, Some(code::UNSUPPORTED_VERSION)));
        let (code, r) = run("{\"type\":\"hello\",\"protocol\":\"voikko-morph\",\"version\":1,\"lang\":\"xx\"}\n");
        assert_eq!((code, r[0]["code"].as_str()), (2, Some(code::UNSUPPORTED_LANG)));
        let (code, r) = run("{\"type\":\"analyze\",\"id\":1,\"words\":[]}\n");
        assert_eq!((code, r[0]["code"].as_str()), (2, Some("bad_request")));
    }

    #[test]
    fn a_broken_request_keeps_the_connection_open() {
        let (code, r) = run("{\"type\":\"hello\",\"protocol\":\"voikko-morph\",\"version\":1,\"lang\":\"fi\"}\nroskaa\n{\"type\":\"analyze\",\"id\":9,\"words\":[\"talo\"]}\n");
        assert_eq!(code, 0);
        assert_eq!(r[1]["code"], "bad_request");
        assert_eq!(r[2]["id"], 9);
    }
}
