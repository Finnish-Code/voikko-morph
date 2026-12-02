//! Client tests against fake programs (shell scripts).
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const READY: &str = r#"{"type":"ready","protocol":"voikko-morph","version":1,"lang":"fi","program":"fake","program_version":"9","analyzer":"fake","analyzer_version":"1","features":["wordbases","participle"],"later":{"x":1}}"#;
const READY_OLD: &str = r#"{"type":"ready","protocol":"voikko-morph","version":1,"lang":"fi","program":"fake","program_version":"0.1.0","analyzer":"fake","analyzer_version":"1"}"#;

/// A fresh directory for one test.
fn temp_dir(name: &str) -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!("voikko-morph-client-{name}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Writes an executable script that another process can run at once. This process never opens the
/// file for writing: a test forking on another thread would inherit that descriptor, and running
/// the script while the fork holds it fails with "Text file busy" (ETXTBSY). A child process writes
/// it instead.
fn write_executable(path: &Path, script: &str) {
    let mut writer = Command::new("/bin/sh").args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"]).arg(path).stdin(Stdio::piped()).spawn().unwrap();
    writer.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
    assert!(writer.wait().unwrap().success(), "could not write {}", path.display());
}

/// How the fake answers `analyze`.
#[derive(Clone, Copy)]
enum Mode {
    /// Each word `w` gets one reading with base form `w-base`, plus fields the client does not
    /// know.
    Echo,
    /// An `error` reply with the request's id.
    Refuse,
    /// A `readings` reply with another id.
    WrongId,
}

/// A fake program: logs the `hello` line to `hello.log`, answers it with `ready`, then logs each
/// batch's size to `batches.log` and answers per `mode`. Words must not contain `,` or `"`.
fn fake(dir: &Path, ready: &str, mode: Mode) -> PathBuf {
    let mode = match mode {
        Mode::Echo => "echo",
        Mode::Refuse => "refuse",
        Mode::WrongId => "wrongid",
    };
    let hello_log = dir.join("hello.log");
    let log = dir.join("batches.log");
    let script = format!(
        r#"#!/bin/sh
exec awk -v mode={mode} '
NR == 1 {{ print > "{hello_log}"; fflush("{hello_log}"); print "{ready}"; fflush(); next }}
{{
  match($0, /"id":[0-9]+/); id = substr($0, RSTART + 5, RLENGTH - 5)
  w = $0; sub(/.*"words":\[/, "", w); sub(/\].*/, "", w)
  n = (w == "") ? 0 : split(w, parts, ",")
  print n >> "{log}"; fflush("{log}")
  if (mode == "refuse") {{ printf "{{\"type\":\"error\",\"id\":%s,\"code\":\"bad_request\",\"message\":\"no\"}}\n", id; fflush(); next }}
  if (mode == "wrongid") id = id + 100
  out = ""
  for (i = 1; i <= n; i++) {{
    word = parts[i]; gsub(/"/, "", word)
    out = out (i > 1 ? "," : "") "[{{\"baseform\":\"" word "-base\",\"class\":\"x\",\"new_field\":[1]}}]"
  }}
  printf "{{\"type\":\"readings\",\"id\":%s,\"words\":[%s],\"took_ms\":0}}\n", id, out; fflush()
}}'
"#,
        ready = ready.replace('"', "\\\""),
        hello_log = hello_log.display(),
        log = log.display()
    );
    let path = dir.join("fake-voikko-morph");
    write_executable(&path, &script);
    path
}

/// A fake program running the shell script `body`.
fn script(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("fake-voikko-morph");
    write_executable(&path, &format!("#!/bin/sh\n{body}\n"));
    path
}

fn batches(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("batches.log")).unwrap_or_default().lines().map(str::to_string).collect()
}

#[test]
fn a_session_does_the_handshake_and_analyzes_in_batches() {
    let dir = temp_dir("batches");
    let mut a = Builder::new().program(fake(&dir, READY, Mode::Echo)).lang("fi").require_features(["wordbases", "participle"]).spawn().unwrap();
    let hello = std::fs::read_to_string(dir.join("hello.log")).unwrap();
    assert_eq!(hello.trim_end(), r#"{"type":"hello","protocol":"voikko-morph","version":1,"lang":"fi"}"#);
    assert_eq!((a.ready().program.as_str(), a.ready().program_version.as_str()), ("fake", "9"));
    assert!(a.ready().has_feature("participle"));

    let r = a.analyze(&["sää", "Kissa"]).unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!((r[0][0].baseform.as_str(), r[0][0].class.as_str()), ("sää-base", "x"));
    assert_eq!(r[1][0].baseform, "Kissa-base");

    assert!(a.analyze::<&str>(&[]).unwrap().is_empty());

    let many: Vec<String> = (0..5000).map(|i| format!("w{i}")).collect();
    let r = a.analyze(&many).unwrap();
    assert_eq!(r.len(), 5000);
    assert_eq!(r[4096][0].baseform, "w4096-base");
    assert_eq!(r[4999][0].baseform, "w4999-base");

    let exact: Vec<String> = (0..MAX_BATCH).map(|i| format!("e{i}")).collect();
    assert_eq!(a.analyze(&exact).unwrap().len(), MAX_BATCH);
    drop(a);
    assert_eq!(batches(&dir), ["2", "4096", "904", "4096"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_program_without_a_required_feature_is_too_old() {
    let dir = temp_dir("old");
    let path = fake(&dir, READY_OLD, Mode::Echo);
    let err = Builder::new().program(&path).require_features([protocol::feature::WORDBASES]).spawn().unwrap_err();
    assert_eq!(err, Error::TooOld { path: path.clone(), missing: vec!["wordbases".to_string()] });
    assert!(err.is_unavailable());
    // without requirements the old program is fine
    let mut a = Builder::new().program(&path).spawn().unwrap();
    assert!(a.ready().features.is_empty());
    assert_eq!(a.analyze(&["talo"]).unwrap()[0][0].baseform, "talo-base");
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_error_reply_is_rejected_and_the_session_stays_usable() {
    let dir = temp_dir("refuse");
    let mut a = Builder::new().program(fake(&dir, READY, Mode::Refuse)).spawn().unwrap();
    let err = a.analyze(&["a"]).unwrap_err();
    assert_eq!(err, Error::Rejected { id: Some(1), code: "bad_request".to_string(), message: "no".to_string() });
    assert!(!err.is_unavailable());
    assert!(matches!(a.analyze(&["b"]), Err(Error::Rejected { id: Some(2), .. })));
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refused_handshake_is_rejected() {
    let dir = temp_dir("lang");
    let path = script(&dir, r#"read line; echo '{"type":"error","code":"unsupported_lang","message":"xx: no dictionary"}'; exit 2"#);
    let err = Builder::new().program(path).lang("xx").spawn().unwrap_err();
    assert_eq!(err, Error::Rejected { id: None, code: "unsupported_lang".to_string(), message: "xx: no dictionary".to_string() });
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_reply_to_another_request_breaks_the_session() {
    let dir = temp_dir("wrongid");
    let mut a = Builder::new().program(fake(&dir, READY, Mode::WrongId)).spawn().unwrap();
    let err = a.analyze(&["a"]).unwrap_err();
    assert!(matches!(&err, Error::Failed { reason, .. } if reason.contains("reply 101") && reason.contains("request 1")), "{err}");
    // the program is fine, but replies may be out of step
    assert!(matches!(a.analyze(&["b"]), Err(Error::Failed { reason, .. }) if reason.contains("earlier")));
    assert_eq!(batches(&dir), ["1"]);
    drop(a);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_program_that_exits_fails() {
    let dir = temp_dir("exits");
    let path = script(&dir, &format!("read line; echo '{READY}'; read line; exit 3"));
    let mut a = Builder::new().program(&path).spawn().unwrap();
    let err = a.analyze(&["a"]).unwrap_err();
    assert!(matches!(&err, Error::Failed { reason, .. } if reason.contains("closed its output")), "{err}");
    drop(a);

    let path = script(&dir, "exit 0");
    assert!(matches!(Builder::new().program(&path).spawn(), Err(Error::Failed { .. })));
    let path = script(&dir, "read line; echo 'not json'");
    assert!(matches!(Builder::new().program(&path).spawn(), Err(Error::Failed { reason, .. }) if reason.contains("bad reply")));
    let path = script(&dir, r#"read line; echo '{"type":"ready","protocol":"voikko-morph","version":2}'"#);
    assert!(matches!(Builder::new().program(&path).spawn(), Err(Error::Failed { reason, .. }) if reason.contains("voikko-morph/2")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_silent_program_times_out_and_drop_kills_a_program_that_ignores_stdin() {
    let dir = temp_dir("silent");
    let path = script(&dir, "exec sleep 30");
    let started = Instant::now();
    let err = Builder::new().program(&path).handshake_timeout(Some(Duration::from_millis(200))).spawn().unwrap_err();
    assert!(matches!(&err, Error::Failed { reason, .. } if reason.contains("no reply")), "{err}");
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());

    let path = script(&dir, &format!("read line; echo '{READY}'; exec sleep 30"));
    let mut a = Builder::new().program(&path).reply_timeout(Some(Duration::from_millis(200))).spawn().unwrap();
    assert!(matches!(a.analyze(&["a"]), Err(Error::Failed { reason, .. }) if reason.contains("no reply")));
    let started = Instant::now();
    drop(a);
    assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn locate_prefers_the_variable_then_the_explicit_path_then_path() {
    let dir = temp_dir("locate");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let on_path = script(&bin, "exit 0");
    std::fs::rename(&on_path, bin.join(PROGRAM)).unwrap();
    let other = script(&dir, "exit 0");
    let path_var = std::env::join_paths([dir.join("nothing"), bin.clone()]).unwrap();
    let env = |var: Option<&str>| {
        let path_var = path_var.clone();
        let var = var.map(OsString::from);
        move |name: &OsStr| match name.to_str() {
            Some("PATH") => Some(path_var.clone()),
            Some("APP_MORPH") => var.clone(),
            _ => None,
        }
    };
    let b = Builder::new().env_var("APP_MORPH");

    assert_eq!(b.locate_with(env(None)), Ok(bin.join(PROGRAM)));
    assert_eq!(b.locate_with(env(Some(""))), Ok(bin.join(PROGRAM)));
    assert_eq!(b.locate_with(env(Some(other.to_str().unwrap()))), Ok(other.clone()));
    assert_eq!(b.locate_with(env(Some("off"))), Err(Error::Off { var: "APP_MORPH".into() }));
    let missing = dir.join("missing");
    assert_eq!(b.locate_with(env(Some(missing.to_str().unwrap()))), Err(Error::NotFound { path: Some(missing.clone()) }));
    // the user's variable wins over the application's explicit path
    assert_eq!(b.clone().program(&other).locate_with(env(Some("off"))), Err(Error::Off { var: "APP_MORPH".into() }));
    assert_eq!(b.clone().program(&missing).locate_with(env(Some(other.to_str().unwrap()))), Ok(other.clone()));
    // without the variable set, the explicit path wins over PATH
    assert_eq!(b.clone().program(&other).locate_with(env(None)), Ok(other.clone()));
    assert_eq!(b.clone().program(&missing).locate_with(env(Some(""))), Err(Error::NotFound { path: Some(missing.clone()) }));
    // without the variable configured it is not read
    assert_eq!(Builder::new().locate_with(env(Some("off"))), Ok(bin.join(PROGRAM)));
    assert_eq!(Builder::new().locate_with(|_: &OsStr| None), Err(Error::NotFound { path: None }));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn errors_say_what_is_wrong() {
    assert_eq!(Error::Off { var: "X".into() }.to_string(), "voikko-morph is turned off (X=off)");
    assert_eq!(Error::NotFound { path: None }.to_string(), "voikko-morph not found on PATH");
    assert_eq!(Error::TooOld { path: "/p".into(), missing: vec!["a".into(), "b".into()] }.to_string(), "/p is too old: it lacks the feature(s) a, b; update voikko-morph");
    assert_eq!(Error::Failed { path: "/p".into(), reason: "x".into(), stderr: vec![] }.to_string(), "/p failed: x");
    assert_eq!(Error::Failed { path: "/p".into(), reason: "x".into(), stderr: vec!["a".into(), "b".into()] }.to_string(), "/p failed: x; it said: a | b");
}

#[test]
fn a_failure_carries_the_programs_last_stderr_lines() {
    let dir = temp_dir("stderr");
    // more lines than are kept, one of them too long, then a crash during the handshake
    let path =
        script(&dir, r#"read line; i=0; while [ $i -lt 30 ]; do echo "noise $i" >&2; i=$((i+1)); done; printf 'x%.0s' $(seq 1500) >&2; echo >&2; echo 'cannot open the dictionary' >&2; exit 1"#);
    let err = Builder::new().program(&path).spawn().unwrap_err();
    let Error::Failed { reason, stderr, .. } = &err else { panic!("{err:?}") };
    assert!(reason.contains("closed its output"), "{reason}");
    assert_eq!(stderr.len(), 20, "{stderr:?}");
    assert_eq!(stderr.last().unwrap(), "cannot open the dictionary");
    assert_eq!(stderr[0], "noise 12");
    assert!(stderr[18].len() < 1100 && stderr[18].ends_with('…'), "{}", stderr[18].len());
    assert!(err.to_string().ends_with("| cannot open the dictionary"), "{err}");

    // a program that writes nothing to stderr
    let path = script(&dir, "read line; exit 1");
    assert!(matches!(Builder::new().program(&path).spawn(), Err(Error::Failed { stderr, .. }) if stderr.is_empty()));

    // a session that fails later still has what the program wrote
    let path = script(&dir, &format!("read line; echo '{READY}'; read line; echo 'out of memory' >&2; exit 3"));
    let mut a = Builder::new().program(&path).spawn().unwrap();
    assert!(matches!(a.analyze(&["a"]), Err(Error::Failed { stderr, .. }) if stderr == ["out of memory"]));
    let _ = std::fs::remove_dir_all(&dir);
}
