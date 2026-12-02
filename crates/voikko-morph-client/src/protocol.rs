//! The morphology protocol `voikko-morph`, version 1: the message types both sides use.
//!
//! JSON lines over stdio: one message per line, UTF-8. The program that starts `voikko-morph` is
//! the client; `voikko-morph` answers.
//!
//! 1. Handshake: the client sends
//!    `{"type":"hello","protocol":"voikko-morph","version":1,"lang":"fi"}`, the program answers
//!    `{"type":"ready","protocol":"voikko-morph","version":1,"lang":"fi",
//!    "program":"voikko-morph","program_version":"…","analyzer":"voikko",
//!    "analyzer_version":"…","features":["wordbases","participle","bases"]}`
//!    or an error (type `error`, fields `code` and `message`) and exits (code 2).
//! 2. Batch: `{"type":"analyze","id":1,"words":["kissat","puussa"]}` →
//!    `{"type":"readings","id":1,"words":[[{"baseform":"kissa","class":"nimisana",…}],[…]]}`;
//!    `words[i]` holds the readings of the request's word `i` (empty = the word is unknown). At
//!    most [`MAX_BATCH`] words go in one request.
//! 3. A bad request: type `error`, fields `id` (when the request had one), `code`
//!    ([`code::BAD_REQUEST`]) and `message`; the connection stays open.
//! 4. End: the client closes stdin; the program exits (code 0).
//!
//! The fields of a reading are generic (base form, word class, case, number, mood, person, tense,
//! question clitic); the values are the analyzer's own identifiers, and the client maps them to
//! whatever it needs. Empty fields are omitted. The optional fields `wordbases`, `participle` and
//! `bases` (the word's parts, the kind of participle and the parts' base forms) were added to
//! version 1 in a backward compatible way; [`Ready::features`] lists them, so a client recognises an old program by the missing list.
//!
//! Forward compatibility: a reader ignores fields it does not know, so later additions to version
//! 1 do not break older clients.
//!
//! SPDX-License-Identifier: MIT
use serde::{Deserialize, Serialize};

/// The protocol name sent in `hello` and `ready`.
pub const PROTOCOL: &str = "voikko-morph";
/// The protocol version sent in `hello` and `ready`.
pub const VERSION: u32 = 1;
/// Most words in one `analyze` request.
pub const MAX_BATCH: usize = 4096;

/// The optional reading fields, as named in [`Ready::features`].
pub mod feature {
    /// [`Reading::wordbases`](super::Reading::wordbases) is filled.
    pub const WORDBASES: &str = "wordbases";
    /// [`Reading::participle`](super::Reading::participle) is filled.
    pub const PARTICIPLE: &str = "participle";
    /// [`Reading::bases`](super::Reading::bases) is filled.
    pub const BASES: &str = "bases";
}

/// The `code` values of an `error` reply.
pub mod code {
    /// `hello` names another protocol or version. The program exits.
    pub const UNSUPPORTED_VERSION: &str = "unsupported_version";
    /// No dictionary can be opened for the requested language. The program exits.
    pub const UNSUPPORTED_LANG: &str = "unsupported_lang";
    /// A malformed or unexpected request, or a batch over [`MAX_BATCH`](super::MAX_BATCH) words.
    /// Fatal only when it answers the first line.
    pub const BAD_REQUEST: &str = "bad_request";
}

fn is_empty(s: &str) -> bool {
    s.is_empty()
}
fn is_false(b: &bool) -> bool {
    !*b
}

/// One reading (analysis) of a word. Every field but `baseform` is empty when the analyzer does not
/// report it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Reading {
    /// The base form (lemma), for example `kissa` for `kissat`.
    pub baseform: String,
    /// The word class, in the analyzer's identifiers (Voikko: `nimisana`, `teonsana`, …).
    #[serde(default, skip_serializing_if = "is_empty")]
    pub class: String,
    /// The grammatical case (Voikko: `nimento`, `sisaolento`, …).
    #[serde(default, skip_serializing_if = "is_empty")]
    pub case: String,
    /// Singular or plural (Voikko: `singular`, `plural`).
    #[serde(default, skip_serializing_if = "is_empty")]
    pub number: String,
    /// The verb mood (Voikko: `indicative`, `conditional`, …).
    #[serde(default, skip_serializing_if = "is_empty")]
    pub mood: String,
    /// The person (Voikko: `1`, `2`, `3`, `4` for the passive).
    #[serde(default, skip_serializing_if = "is_empty")]
    pub person: String,
    /// The tense (Voikko: `present_simple`, `past_imperfective`).
    #[serde(default, skip_serializing_if = "is_empty")]
    pub tense: String,
    /// The word has the question clitic (`-ko`/`-kö`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub question: bool,
    /// The word's parts and their base forms, in the analyzer's notation (feature
    /// [`feature::WORDBASES`]).
    #[serde(default, skip_serializing_if = "is_empty")]
    pub wordbases: String,
    /// The kind of participle, when the word is a participle (feature [`feature::PARTICIPLE`]).
    #[serde(default, skip_serializing_if = "is_empty")]
    pub participle: String,
    /// The lexical base forms of the word's parts, in order and without repeats: the verb behind
    /// a participle or derivation, the parts of a compound (feature [`feature::BASES`]). Parsed
    /// from [`wordbases`](Reading::wordbases) with [`bases_from_wordbases`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bases: Vec<String>,
}

/// The lexical base forms in Voikko's `WORDBASES` notation, the value of
/// [`Reading::wordbases`].
///
/// The notation lists the word's parts as `+part(base)`, for example
/// `+taivut(taivuttaa)+us(+us)+ongelma(ongelma)` for *taivutusongelman*. The result holds the
/// contents of the parenthesised groups, in order and without repeats, case kept as is:
/// `["taivuttaa", "ongelma"]`. A group starting with `+` is a derivational suffix (`(+us)`,
/// `(+tu)`) and is skipped, as is a part without a group (`+-`, `+123`, `+epä`). A `=` inside a
/// group marks a boundary inside one lexeme (`iso=isä`, `at=tribuutti`) and is removed. Groups
/// are read wherever they are, also when no `+` precedes them (`kannat(kantaa)ta(+taa)`).
/// Malformed input never fails: an unclosed group is ignored, an empty result means no bases.
pub fn bases_from_wordbases(wordbases: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = wordbases;
    while let Some(open) = rest.find('(') {
        let after = &rest[open + 1..];
        let Some(close) = after.find(')') else { break };
        let group = &after[..close];
        // with a stray `(` inside, the group starts at the last one
        let group = group.rfind('(').map_or(group, |i| &group[i + 1..]);
        rest = &after[close + 1..];
        if group.starts_with('+') {
            continue;
        }
        let base: String = group.chars().filter(|&c| c != '=').collect();
        let base = base.trim();
        if !base.is_empty() && !out.iter().any(|b| b == base) {
            out.push(base.to_string());
        }
    }
    out
}

impl Reading {
    /// A reading with only the base form set. The struct is non-exhaustive (fields may be added),
    /// so code outside this crate builds a reading here and then sets the other fields.
    pub fn new(baseform: impl Into<String>) -> Self {
        Reading { baseform: baseform.into(), ..Reading::default() }
    }
}

/// The `ready` reply: what the program is and what it supports.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Ready {
    /// The protocol name, [`PROTOCOL`].
    #[serde(default)]
    pub protocol: String,
    /// The protocol version, [`VERSION`].
    pub version: u32,
    /// The language the session analyzes.
    #[serde(default)]
    pub lang: String,
    /// The program's name, `voikko-morph`.
    #[serde(default)]
    pub program: String,
    /// The program's version.
    #[serde(default)]
    pub program_version: String,
    /// The analyzer library, `voikko`.
    #[serde(default)]
    pub analyzer: String,
    /// The analyzer library's version.
    #[serde(default)]
    pub analyzer_version: String,
    /// The optional reading fields the program fills (see [`feature`]). Empty for an old program.
    #[serde(default)]
    pub features: Vec<String>,
}

impl Ready {
    /// A `ready` reply for [`PROTOCOL`]/[`VERSION`] with the other fields empty; set them on the
    /// result.
    pub fn new(lang: impl Into<String>) -> Self {
        Ready { protocol: PROTOCOL.to_string(), version: VERSION, lang: lang.into(), ..Ready::default() }
    }

    /// Whether the program fills the optional field `feature` (see [`feature`]).
    pub fn has_feature(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
}

/// A message from the client to the program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// The handshake; the first line.
    Hello {
        /// [`PROTOCOL`].
        protocol: String,
        /// [`VERSION`].
        version: u32,
        /// The language tag, for example `fi`.
        lang: String,
    },
    /// A batch of at most [`MAX_BATCH`] words.
    Analyze {
        /// Any number; the reply repeats it.
        id: u64,
        /// The words, as written.
        words: Vec<String>,
    },
}

/// A message from the program to the client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    /// The answer to `hello`.
    Ready(Ready),
    /// The answer to `analyze`.
    Readings {
        /// The request's `id`.
        id: u64,
        /// The readings of each word, in the request's order.
        words: Vec<Vec<Reading>>,
    },
    /// A refused request.
    Error {
        /// The request's `id`, when the request was readable enough to have one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<u64>,
        /// One of [`code`].
        code: String,
        /// A human-readable explanation.
        #[serde(default)]
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_fields_are_ignored() {
        let r: Reply = serde_json::from_str(r#"{"type":"readings","id":4,"extra":1,"words":[[{"baseform":"kissa","class":"nimisana","future":"x"}]]}"#).unwrap();
        let mut want = Reading::new("kissa");
        want.class = "nimisana".into();
        assert_eq!(r, Reply::Readings { id: 4, words: vec![vec![want]] });
        let r: Reply = serde_json::from_str(r#"{"type":"ready","version":1,"new":true}"#).unwrap();
        assert_eq!(r, Reply::Ready(Ready { version: 1, ..Ready::default() }));
    }

    #[test]
    fn ready_round_trips_and_reports_features() {
        let mut ready = Ready::new("fi");
        ready.features = vec![feature::WORDBASES.to_string()];
        let line = serde_json::to_string(&Reply::Ready(ready.clone())).unwrap();
        assert!(line.starts_with(r#"{"type":"ready","protocol":"voikko-morph","version":1,"lang":"fi""#), "{line}");
        assert_eq!(serde_json::from_str::<Reply>(&line).unwrap(), Reply::Ready(ready.clone()));
        assert!(ready.has_feature("wordbases"));
        assert!(!ready.has_feature("participle"));
    }

    fn bases(wordbases: &str) -> Vec<String> {
        bases_from_wordbases(wordbases)
    }

    #[test]
    fn bases_are_the_lexical_base_forms_of_the_parts() {
        assert_eq!(bases("+ratkais(ratkaista)+s+ut(+ut)"), ["ratkaista"]);
        assert_eq!(bases("+taivut(taivuttaa)+us(+us)+ongelma(ongelma)"), ["taivuttaa", "ongelma"]);
        assert_eq!(bases("+taivutus(taivutus)+ongelma(ongelma)"), ["taivutus", "ongelma"]);
        assert_eq!(bases("+kuul(kuulla)+tuansa(+tu)"), ["kuulla"]);
        assert_eq!(bases("+tulla(tulla)"), ["tulla"]);
        assert_eq!(bases("+tuli(tuli)"), ["tuli"]);
        assert_eq!(bases("+rauta(rauta)+tie(tie)+asema(asema)"), ["rauta", "tie", "asema"]);
    }

    #[test]
    fn bases_keep_case_and_hyphens_and_skip_parts_without_a_base() {
        assert_eq!(bases("+helsinki(Helsinki)+-+Vantaa(Vantaa)"), ["Helsinki", "Vantaa"]);
        assert_eq!(bases("+2000+-+luku(luku)"), ["luku"]);
        assert_eq!(bases("+epä+onnistua(onnistua)"), ["onnistua"]);
        assert_eq!(bases("+esi(esi-isä)+-+isä"), ["esi-isä"]);
        assert_eq!(bases("+123"), Vec::<String>::new());
        assert_eq!(bases("+10:54:02"), Vec::<String>::new());
        assert_eq!(bases(""), Vec::<String>::new());
    }

    #[test]
    fn bases_join_morpheme_boundaries_and_read_groups_anywhere() {
        // `=` marks a boundary inside one lexeme
        assert_eq!(bases("+isoisä(iso=isä)"), ["isoisä"]);
        assert_eq!(bases("+-+allekirjoit(alle=kirjoittaa)+us(+us)"), ["allekirjoittaa"]);
        // a group need not follow a `+` segment
        assert_eq!(bases("+pää(pää)+-+äänen(ääni)+kannat(kantaa)ta(+taa)+ja(+ja)"), ["pää", "ääni", "kantaa"]);
        assert_eq!(bases("+-+napsaut(napsahtaa)(+taa)+us(+us)"), ["napsahtaa"]);
    }

    #[test]
    fn bases_are_deduplicated_in_order() {
        assert_eq!(bases("+yhdeksänkymmentä(yhdeksän)+yhdeksän(yhdeksän)"), ["yhdeksän"]);
        assert_eq!(bases("+a(x)+b(y)+c(x)"), ["x", "y"]);
    }

    #[test]
    fn malformed_wordbases_give_what_parses() {
        assert_eq!(bases("+a(b"), Vec::<String>::new());
        assert_eq!(bases("+a(b)+c(d"), ["b"]);
        assert_eq!(bases(")(x)"), ["x"]);
        assert_eq!(bases("+a((b)"), ["b"]);
        assert_eq!(bases("+a()+b(=)+c(+)+d( )"), Vec::<String>::new());
        assert_eq!(bases("((((("), Vec::<String>::new());
        assert_eq!(bases(")))"), Vec::<String>::new());
    }

    #[test]
    fn bases_are_omitted_when_empty_and_round_trip() {
        let mut r = Reading::new("taivutusongelma");
        r.bases = vec!["taivuttaa".into(), "ongelma".into()];
        let line = serde_json::to_string(&r).unwrap();
        assert_eq!(line, r#"{"baseform":"taivutusongelma","bases":["taivuttaa","ongelma"]}"#);
        assert_eq!(serde_json::from_str::<Reading>(&line).unwrap(), r);
        assert_eq!(serde_json::from_str::<Reading>(r#"{"baseform":"x"}"#).unwrap().bases, Vec::<String>::new());
    }

    #[test]
    fn empty_fields_are_omitted() {
        assert_eq!(serde_json::to_string(&Reading::new("talo")).unwrap(), r#"{"baseform":"talo"}"#);
        let e = serde_json::to_string(&Reply::Error { id: None, code: code::BAD_REQUEST.into(), message: "m".into() }).unwrap();
        assert_eq!(e, r#"{"type":"error","code":"bad_request","message":"m"}"#);
    }
}
