// Copyright (c) 2026 linxuan-du
// SPDX-License-Identifier: BSD-3-Clause-Attribution

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[test]
fn plugin_stdio_recovers_and_reads_only_the_fixture() {
    let home = tempfile::tempdir().unwrap();
    let codex = home.path().join(".codex");
    let memories = codex.join("memories");
    std::fs::create_dir_all(&memories).unwrap();
    let fixture = "fixture-only-42 本地验证";
    std::fs::write(memories.join("MEMORY.md"), fixture).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_codex-memory-bridge"))
        .arg("mcp")
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .env("CODEX_HOME", &codex)
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (sender, responses) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if sender.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let timeout = Duration::from_secs(10);
    let mut lines: Vec<Value> = Vec::new();
    {
        let mut receive = || {
            let line = responses.recv_timeout(timeout).unwrap_or_else(|err| {
                let _ = child.kill();
                let _ = child.wait();
                panic!("MCP reply missing before EOF: {err}");
            });
            lines.push(serde_json::from_str(&line).unwrap());
        };
        writeln!(input, "{{").unwrap();
        receive();
        for request in [
            json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":"read","method":"tools/call","params":{
                "name":"memories_read","arguments":{"path":"MEMORY.md"}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"ping"}),
        ] {
            writeln!(input, "{request}").unwrap();
            if request.get("id").is_some() {
                receive();
            }
        }
        let notification = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        writeln!(input, "{}", json!([notification, notification])).unwrap();
        for request in [
            json!([]),
            json!([notification, {"jsonrpc":"2.0","method":"ping","id":-2}, [],
                {"jsonrpc":"2.0","method":"missing","id":"unknown"}]),
            json!({"jsonrpc":"1.0","method":"ping","id":1}),
            json!({"jsonrpc":"2.0","method":"ping","id":null}),
            json!({"jsonrpc":"2.0","method":"ping","id":false}),
            json!({"jsonrpc":"2.0","method":"ping","id":1.2}),
            json!({"jsonrpc":"2.0","method":"ping","id":4,"params":42}),
            json!({"jsonrpc":"2.0","method":"ping","id":"after"}),
        ] {
            writeln!(input, "{request}").unwrap();
            receive();
        }
    }
    drop(input);
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            panic!("MCP server did not exit on EOF");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    reader.join().unwrap();
    assert!(responses.try_recv().is_err(), "extra protocol response");
    assert_eq!(lines.len(), 13);
    for index in [5, 7, 8, 9, 10] {
        assert_eq!(lines[index]["error"]["code"], -32600);
        assert_eq!(lines[index]["id"], Value::Null);
    }
    assert_eq!(lines[6].as_array().unwrap().len(), 3);
    assert_eq!(lines[6][0], json!({"jsonrpc":"2.0","id":-2,"result":{}}));
    assert_eq!(lines[6][1]["error"]["code"], -32600);
    assert_eq!(lines[6][2]["error"]["code"], -32601);
    assert_eq!(lines[6][2]["id"], "unknown");
    assert_eq!(lines[11]["error"]["code"], -32602);
    assert_eq!(lines[11]["id"], 4);
    assert_eq!(lines[12], json!({"jsonrpc":"2.0","id":"after","result":{}}));
    assert_eq!(lines[0]["error"]["code"], -32700);
    assert_eq!(lines[1]["id"], 0);
    assert_eq!(lines[1]["result"]["protocolVersion"], "2025-03-26");
    assert!(
        lines[2]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "memories_read")
    );
    assert_eq!(lines[3]["id"], "read");
    assert!(lines[3]["result"].to_string().contains(fixture));
    assert_eq!(lines[4]["result"], json!({}));
    assert_eq!(
        std::fs::read_to_string(memories.join("MEMORY.md")).unwrap(),
        fixture
    );
    assert_eq!(memories.read_dir().unwrap().count(), 1);
}
