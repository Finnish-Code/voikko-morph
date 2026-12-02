# voikko-morph

A small command-line program that does Finnish morphological analysis with
[libvoikko](https://voikko.puimula.org/) and answers over a line-based JSON protocol on
stdin/stdout, `voikko-morph/1`. Give it inflected words (*kissat*, *puussa*) and it returns
their readings: base form (*kissa*, *puu*), word class, case, number and so on. A program can use
it, for example, to find every form of a word in a text.

The repository holds two crates:

| Crate | What | License |
|---|---|---|
| [`crates/voikko-morph`](crates/voikko-morph) | the program; links libvoikko and loads the dictionary | GPL-2.0-or-later |
| [`crates/voikko-morph-client`](crates/voikko-morph-client) | a Rust library that starts the program and talks to it | MIT |

A client starts `voikko-morph` as a child process, sends a handshake naming the language, then
sends batches of words and reads one reply line per batch. The program keeps the dictionary loaded
for the whole session, so one process serves any number of requests. Closing its stdin ends it.

Linux and macOS are supported. Windows is not.

## Install

You need a recent stable [Rust toolchain](https://rustup.rs/), libvoikko (the build links against
it) and the Finnish dictionary (needed when the program runs, tests included).

### 1. libvoikko and the dictionary

| System | Command |
|---|---|
| Arch Linux | `sudo pacman -S libvoikko`, then `voikko-fi` from the [AUR](https://aur.archlinux.org/packages/voikko-fi) (for example `yay -S voikko-fi`) |
| Debian / Ubuntu | `sudo apt install libvoikko-dev voikko-fi` |
| Fedora | `sudo dnf install libvoikko-devel voikko-fi` |
| macOS (Homebrew) | `brew install libvoikko` |

On macOS the Homebrew `libvoikko` formula also installs the Finnish dictionary (voikko-fi) under
`$(brew --prefix)/lib/voikko`, so there is nothing else to add. The build looks for the library in
`/opt/homebrew/lib` and `/usr/local/lib`. If yours is somewhere else (on any system), set
`VOIKKO_LIB_DIR` to the directory that holds it before building.

### 2. The program

```sh
cargo install --git https://github.com/Finnish-Code/voikko-morph voikko-morph --locked
```

From a local checkout:

```sh
cargo install --path crates/voikko-morph --locked
```

Both put the program in `~/.cargo/bin`, which must be on your `PATH`. Check it with:

```sh
voikko-morph --version
```

## Using it from Rust

The `voikko-morph-client` crate finds the program, starts it, does the handshake, splits long word
lists into batches and turns `error` replies into typed errors. It has no native dependencies and
does not link libvoikko, so it adds no GPL code to your program. Add it as a Git dependency:

```toml
[dependencies]
voikko-morph-client = { git = "https://github.com/Finnish-Code/voikko-morph" }
```

```rust
use voikko_morph_client::{protocol::feature, Analyzer, Error};

fn main() -> Result<(), Error> {
    let mut analyzer = Analyzer::builder()
        .env_var("MY_APP_VOIKKO_MORPH") // a path to the program, or `off`
        .require_features([feature::WORDBASES])
        .spawn()?;
    let readings = analyzer.analyze(&["kissat", "puussa"])?;
    for reading in &readings[0] {
        println!("{} {}", reading.baseform, reading.case); // kissa nimento
    }
    Ok(())
}
```

The program is looked for in the environment variable named with `Builder::env_var` (its value is
a path, or `off` to turn the analyzer off), then at the path given with `Builder::program`, then as
`voikko-morph` on `PATH`. The variable comes first so that a user can override the application's
choice. `Error` tells apart a program that is turned off, not found, too old (its `ready` lacks a
feature you required) or broken, and a request the program refused. `Error::is_unavailable` is
true for the first three, for callers that can work without morphology. A broken program's error
(`Error::Failed`) carries the last lines it wrote to stderr.

An `Analyzer` is one running program: keep it and call `analyze` as often as you like. Dropping it
closes the program's stdin and waits briefly for it to exit, then kills it.

A runnable version is in
[`crates/voikko-morph-client/examples/analyze.rs`](crates/voikko-morph-client/examples/analyze.rs):

```sh
cargo run -p voikko-morph-client --example analyze -- kissat puussa
```

## Protocol `voikko-morph/1`

One JSON message per line, UTF-8. The client writes requests to the program's stdin and reads one
reply line for each from its stdout. The message types are in
[`crates/voikko-morph-client/src/protocol.rs`](crates/voikko-morph-client/src/protocol.rs). A
reader ignores fields it does not know, so fields added to version 1 later do not break older
clients.

### Handshake

The first line must be `hello`:

```json
{"type":"hello","protocol":"voikko-morph","version":1,"lang":"fi"}
```

The reply is `ready`:

```json
{"type":"ready","protocol":"voikko-morph","version":1,"lang":"fi","program":"voikko-morph","program_version":"0.3.0","analyzer":"voikko","analyzer_version":"4.3.3","features":["wordbases","participle","bases"]}
```

`features` lists the optional reading fields the program sends: `wordbases` and `participle`
(since 0.2.0) and `bases` (since 0.3.0). A program without that list is an old one.

If the handshake fails, the program sends an `error` and exits with code 2.

### Analyze

At most 4096 words in one request. `id` is a non-negative integer that the reply repeats.

```json
{"type":"analyze","id":1,"words":["kissat","puussa"]}
```

```json
{"type":"readings","id":1,"words":[[{"baseform":"kissa", …}],[{"baseform":"puu", …}]]}
```

`words[i]` is the list of readings of the request's word `i`. The list is empty when the word is
unknown (or longer than 255 bytes).

A reading has these fields. All but `baseform` are left out when empty (or false). The values are
Voikko's own identifiers, some of them Finnish (for example `"class":"nimisana"`, a noun).

| Field | Type | Voikko attribute | Meaning |
|---|---|---|---|
| `baseform` | string | `BASEFORM` | base form |
| `class` | string | `CLASS` | word class |
| `case` | string | `SIJAMUOTO` | grammatical case |
| `number` | string | `NUMBER` | singular or plural |
| `mood` | string | `MOOD` | verb mood |
| `person` | string | `PERSON` | person |
| `tense` | string | `TENSE` | tense |
| `question` | boolean | `KYSYMYSLIITE` | has the question clitic |
| `wordbases` | string | `WORDBASES` | the word's parts and their base forms, in Voikko's notation |
| `participle` | string | `PARTICIPLE` | kind of participle, when the word is one |
| `bases` | list of strings | parsed from `WORDBASES` | the lexical base forms of the word's parts, see below |

`bases` lists the base forms in the parenthesised groups of `wordbases`, in order and without
repeats, case as Voikko gives it. It skips derivational suffixes (groups starting with `+`, like
`(+us)`) and parts that have no base (`+-`, numbers), and removes `=`, which marks a boundary
inside one lexeme (`(iso=isä)` → `isoisä`). So it holds the verb behind a participle or a
derivation and the parts of a compound:

| Word | `wordbases` | `bases` |
|---|---|---|
| *ratkaisseet* | `+ratkais(ratkaista)+s+ut(+ut)` | `["ratkaista"]` |
| *taivutusongelman* | `+taivut(taivuttaa)+us(+us)+ongelma(ongelma)` | `["taivuttaa","ongelma"]` |
| | `+taivutus(taivutus)+ongelma(ongelma)` | `["taivutus","ongelma"]` |
| *Helsinki-Vantaan* | `+helsinki(Helsinki)+-+Vantaa(Vantaa)` | `["Helsinki","Vantaa"]` |
| *2000-luvulla* | `+2000+-+luku(luku)` | `["luku"]` |

The client crate exports the parser as `bases_from_wordbases`, for example for an older program
that sends only `wordbases`.

### Errors

```json
{"type":"error","id":1,"code":"bad_request","message":"batch over 4096 words"}
```

`id` is present only when the error belongs to an identifiable request.

| `code` | When | Afterwards |
|---|---|---|
| `unsupported_version` | `hello` names another protocol or version | exit code 2 |
| `unsupported_lang` | no dictionary can be opened for `lang` | exit code 2 |
| `bad_request` | the first line is not a valid `hello` | exit code 2 |
| `bad_request` | a later line is invalid, is a second `hello`, or has too many words | the connection stays open |

Empty lines after the handshake are ignored. Closing stdin ends the program with exit code 0.
A read or write error is reported on stderr, with exit code 1.

## Development

```sh
cargo build --release
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The tests of both crates need libvoikko and the Finnish dictionary installed, because the program's
tests and the client's integration tests (in `crates/voikko-morph/tests`) run the real program.
The client's own unit tests use fake programs written as shell scripts.

## License

- The program, `crates/voikko-morph`, is GPL-2.0-or-later ([LICENSE](LICENSE), also in
  [crates/voikko-morph/LICENSE](crates/voikko-morph/LICENSE)).
- The client library, `crates/voikko-morph-client`, is MIT
  ([crates/voikko-morph-client/LICENSE](crates/voikko-morph-client/LICENSE)).

Why two licenses: the Finnish dictionary data (voikko-fi) is licensed GPL 2 or later only, so the
program that loads it is GPL-2.0-or-later. The client never links libvoikko or the program's code;
it runs `voikko-morph` as a separate process and exchanges JSON lines with it over stdio. That
keeps the client, and programs that use it, free to use any license. The client crate depends only
on `serde` and `serde_json`, never on the `voikko-morph` crate.
