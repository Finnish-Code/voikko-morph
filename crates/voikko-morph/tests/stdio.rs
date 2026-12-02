//! The program over stdio, the way a client uses it.
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn batches_over_stdio_and_exit_when_stdin_closes() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_voikko-morph")).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        writeln!(stdin, "{{\"type\":\"hello\",\"protocol\":\"voikko-morph\",\"version\":1,\"lang\":\"fi\"}}").unwrap();
        writeln!(stdin, "{{\"type\":\"analyze\",\"id\":1,\"words\":[\"valot\"]}}").unwrap();
        writeln!(stdin, "{{\"type\":\"analyze\",\"id\":2,\"words\":[]}}").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let lines: Vec<serde_json::Value> = String::from_utf8(out.stdout).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["type"], "ready");
    assert!(lines[1]["words"][0].as_array().unwrap().iter().any(|a| a["baseform"] == "valo"));
    assert_eq!(lines[2]["words"], serde_json::json!([]));
}
