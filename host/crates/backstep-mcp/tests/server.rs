//! The MCP server, driven as a client drives it: both protocol eras, the
//! errors, and every tool on the committed QEMU recordings, checked
//! against the query library's own answers and the tools' output schemas.

#![allow(
    clippy::too_many_lines,
    clippy::many_single_char_names,
    clippy::cast_possible_truncation
)]

use backstep_mcp::Server;
use serde_json::{json, Value};

const FIXTURES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../backstep-replay/tests/fixtures/"
);

fn fixture(name: &str) -> String {
    format!("{FIXTURES}{name}")
}

fn server() -> Server {
    Server::new(
        Some(fixture("irq_ambiguous.elf").into()),
        Some(fixture("irq_ambiguous.bsr").into()),
        100_000_000,
    )
}

/// One request, one reply.
fn ask(s: &mut Server, message: &Value) -> Value {
    let line = message.to_string();
    let reply = s.handle_line(&line).expect("a reply");
    assert!(!reply.contains('\n'), "a reply is one line");
    serde_json::from_str(&reply).unwrap()
}

fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "test", "version": "1"},
        "io.modelcontextprotocol/clientCapabilities": {},
    })
}

fn initialized(version: &str) -> Server {
    let mut s = server();
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                "params": {"protocolVersion": version, "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}}),
    );
    assert!(r["result"]["protocolVersion"].is_string(), "{r}");
    assert!(s
        .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
        .is_none());
    s
}

/// A tool call (modern), returning the structured result; panics on a
/// tool error.
fn call(s: &mut Server, name: &str, args: &Value) -> Value {
    let r = call_raw(s, name, args);
    assert_eq!(r["isError"], false, "{name} {args}: {r}");
    let structured = r["structuredContent"].clone();
    let text = r["content"][0]["text"].as_str().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(text).unwrap(),
        structured,
        "the text is the structured result"
    );
    let tool = tool(name);
    if let Err(e) = conforms(&structured, &tool["outputSchema"], "$") {
        panic!("{name}: the result does not conform to its output schema: {e}\n{structured}");
    }
    structured
}

fn call_raw(s: &mut Server, name: &str, args: &Value) -> Value {
    let r = ask(
        s,
        &json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {"name": name, "arguments": args, "_meta": modern_meta()}}),
    );
    assert_eq!(r["result"]["resultType"], "complete", "{r}");
    r["result"].clone()
}

fn tool(name: &str) -> Value {
    let mut s = server();
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"_meta": modern_meta()}}),
    );
    r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
        .unwrap()
        .clone()
}

/// The subset of JSON Schema the tools use: type, properties, required,
/// items, enum, minimum, maximum.
fn conforms(v: &Value, schema: &Value, at: &str) -> Result<(), String> {
    let types: Vec<&str> = match &schema["type"] {
        Value::String(t) => vec![t.as_str()],
        Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    let is = |t: &str| match t {
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "integer" => v.is_i64() || v.is_u64(),
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "null" => v.is_null(),
        _ => false,
    };
    if !types.is_empty() && !types.iter().any(|t| is(t)) {
        return Err(format!("{at}: {v} is not {types:?}"));
    }
    if let Some(e) = schema["enum"].as_array() {
        if !e.contains(v) {
            return Err(format!("{at}: {v} not in {e:?}"));
        }
    }
    if let Some(o) = v.as_object() {
        for r in schema["required"].as_array().into_iter().flatten() {
            if !o.contains_key(r.as_str().unwrap()) {
                return Err(format!("{at}: {r} missing"));
            }
        }
        if let Some(props) = schema["properties"].as_object() {
            for (k, s) in props {
                if let Some(x) = o.get(k) {
                    conforms(x, s, &format!("{at}.{k}"))?;
                }
            }
        }
    }
    if let (Some(a), Some(items)) = (v.as_array(), schema.get("items")) {
        for (i, x) in a.iter().enumerate() {
            conforms(x, items, &format!("{at}[{i}]"))?;
        }
    }
    Ok(())
}

#[test]
fn legacy_handshake_by_version() {
    // Each legacy version is agreed as asked, an unknown one gets the
    // newest; what tools/list and tools/call carry follows the version.
    for (asked, agreed, structured, annotations) in [
        ("2025-11-25", "2025-11-25", true, true),
        ("2025-06-18", "2025-06-18", true, true),
        ("2025-03-26", "2025-03-26", false, true),
        ("2024-11-05", "2024-11-05", false, false),
        ("2099-01-01", "2025-11-25", true, true),
    ] {
        let mut s = server();
        let r = ask(
            &mut s,
            &json!({"jsonrpc": "2.0", "id": "a", "method": "initialize",
                    "params": {"protocolVersion": asked, "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}}),
        );
        assert_eq!(r["id"], "a");
        assert_eq!(r["result"]["protocolVersion"], agreed, "{r}");
        assert_eq!(r["result"]["capabilities"]["tools"]["listChanged"], false);
        assert_eq!(r["result"]["serverInfo"]["name"], "backstep");
        assert!(
            r["result"].get("resultType").is_none(),
            "no resultType before 2026-07-28"
        );
        let list = ask(
            &mut s,
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        );
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 9);
        for t in tools {
            assert_eq!(t["inputSchema"]["type"], "object");
            assert_eq!(t.get("outputSchema").is_some(), structured, "{asked}: {t}");
            assert_eq!(t.get("annotations").is_some(), annotations, "{asked}");
        }
        let r = ask(
            &mut s,
            &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                    "params": {"name": "get_state", "arguments": {"position": 5}}}),
        );
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert_eq!(r["result"].get("structuredContent").is_some(), structured);
        let text: Value =
            serde_json::from_str(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(text["position"], 5);
        assert_eq!(
            ask(
                &mut s,
                &json!({"jsonrpc": "2.0", "id": 4, "method": "ping"})
            )["result"],
            json!({})
        );
    }
}

#[test]
fn modern_requests() {
    let mut s = server();
    // No handshake: server/discover, then any request, each with _meta.
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": "d", "method": "server/discover", "params": {"_meta": modern_meta()}}),
    );
    let d = &r["result"];
    assert_eq!(d["resultType"], "complete");
    assert_eq!(d["supportedVersions"], json!(["2026-07-28"]));
    assert_eq!(d["capabilities"]["tools"]["listChanged"], false);
    assert_eq!(
        d["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "backstep"
    );
    assert!(d["instructions"].as_str().unwrap().contains("position"));
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {"_meta": modern_meta()}}),
    );
    assert_eq!(r["result"]["resultType"], "complete");
    let names: Vec<&str> = r["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "recording_summary",
            "list_events",
            "why_variable",
            "get_state",
            "step",
            "run",
            "read_variable",
            "read_memory",
            "list_tasks"
        ]
    );
    for t in r["result"]["tools"].as_array().unwrap() {
        assert_eq!(t["annotations"]["readOnlyHint"], true);
        assert_eq!(t["inputSchema"]["additionalProperties"], false);
        assert!(t["description"].as_str().unwrap().len() > 40);
    }
    // A version it does not speak: the modern error, listing what it does.
    let mut meta = modern_meta();
    meta["io.modelcontextprotocol/protocolVersion"] = json!("1900-01-01");
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {"_meta": meta}}),
    );
    assert_eq!(r["error"]["code"], -32022);
    assert_eq!(
        r["error"]["data"],
        json!({"supported": ["2026-07-28"], "requested": "1900-01-01"})
    );
    // A required field missing: invalid params.
    let mut meta = modern_meta();
    meta.as_object_mut()
        .unwrap()
        .remove("io.modelcontextprotocol/clientCapabilities");
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {"_meta": meta}}),
    );
    assert_eq!(r["error"]["code"], -32602, "{r}");
    // A legacy request before initialize is refused, saying what to do;
    // so is a discover without the metadata (a legacy client probing gets
    // an error that is not a modern one, and falls back to initialize).
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list"}),
    );
    assert_eq!(r["error"]["code"], -32600);
    assert!(r["error"]["message"]
        .as_str()
        .unwrap()
        .contains("initialize"));
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": 5, "method": "server/discover"}),
    );
    assert_eq!(r["error"]["code"], -32602);
    // initialize is not a modern method.
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": 6, "method": "initialize", "params": {"_meta": modern_meta()}}),
    );
    assert_eq!(r["error"]["code"], -32601);
}

#[test]
fn json_rpc_errors() {
    let mut s = initialized("2025-06-18");
    let r: Value = serde_json::from_str(&s.handle_line("{not json").unwrap()).unwrap();
    assert_eq!(
        (r["error"]["code"].as_i64(), r["id"].is_null()),
        (Some(-32700), true)
    );
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "no/such"}),
    );
    assert_eq!(r["error"]["code"], -32601);
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "1.0", "id": 1, "method": "ping"}),
    );
    assert_eq!(r["error"]["code"], -32600);
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": null, "method": "ping"}),
    );
    assert_eq!(r["error"]["code"], -32600);
    let r = ask(
        &mut s,
        &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "nope"}}),
    );
    assert_eq!(r["error"]["code"], -32602);
    // Notifications and responses get no reply; a batch gets an array.
    assert!(s
        .handle_line(
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#
        )
        .is_none());
    assert!(s
        .handle_line(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#)
        .is_none());
    let r: Value = serde_json::from_str(
        &s.handle_line(r#"[{"jsonrpc":"2.0","id":1,"method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"ping"}]"#)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(r.as_array().map(Vec::len), Some(2));
    // Bad arguments are tool errors the model can correct.
    for (args, says) in [
        (json!({"position": "five"}), "non-negative integer"),
        (json!({"positon": 5}), "unknown argument"),
        (json!({"position": 999_999_999}), "past the end"),
        (json!({"elf": "/no/such.elf"}), "cannot read"),
    ] {
        let r = call_raw_legacy(&mut s, "get_state", &args);
        assert_eq!(r["isError"], true, "{args}");
        assert!(
            r["content"][0]["text"].as_str().unwrap().contains(says),
            "{args}: {r}"
        );
    }
    let r = call_raw_legacy(&mut s, "step", &json!({}));
    assert!(r["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("position is required"));
    let r = call_raw_legacy(
        &mut s,
        "why_variable",
        &json!({"variable": "no_such_variable"}),
    );
    assert_eq!(r["isError"], true);
    let r = call_raw_legacy(
        &mut s,
        "run",
        &json!({"position": 0, "until_location": "no_such_function"}),
    );
    assert_eq!(r["isError"], true);
    let r = call_raw_legacy(&mut s, "list_tasks", &json!({}));
    assert!(r["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("no FreeRTOS"));
    // No defaults and no paths.
    let mut bare = Server::new(None, None, 1000);
    ask(
        &mut bare,
        &json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}),
    );
    let r = call_raw_legacy(&mut bare, "recording_summary", &json!({}));
    assert!(r["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("backstep mcp <elf> <recording>"));
}

fn call_raw_legacy(s: &mut Server, name: &str, args: &Value) -> Value {
    ask(s, &json!({"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {"name": name, "arguments": args}}))["result"].clone()
}

/// The library's answers, from a timeline of its own.
fn library<T>(
    rec: &str,
    f: impl FnOnce(&mut backstep_replay::Timeline<'_>, &backstep_query::DebugInfo<'_>) -> T,
) -> T {
    let elf = backstep_emu::elf::Elf::parse(std::fs::read(fixture("irq_ambiguous.elf")).unwrap())
        .unwrap();
    let rec = backstep_replay::parse(&std::fs::read(fixture(rec)).unwrap()).unwrap();
    let mut t = backstep_replay::Timeline::new(&elf, &rec, 100_000_000).unwrap();
    let debug = backstep_query::DebugInfo::new(&elf);
    f(&mut t, &debug)
}

#[test]
fn timeline_and_why_match_the_library() {
    let mut s = server();
    let summary = call(&mut s, "recording_summary", &json!({}));
    assert_eq!(summary["target"], "qemu-mps2-an386");
    assert_eq!(summary["end"], 236_432);
    assert_eq!(summary["interrupts"], 94);
    assert_eq!(summary["ends_with"], "end_state");
    assert_eq!(summary["freertos"], false);
    assert_eq!(summary["end_state"]["position"], 236_432);

    // The whole timeline, page by page, is the library's.
    let mut got = Vec::new();
    let mut offset = 0;
    loop {
        let page = call(
            &mut s,
            "list_events",
            &json!({"offset": offset, "limit": 50}),
        );
        got.extend(page["events"].as_array().unwrap().iter().cloned());
        match page["next_offset"].as_u64() {
            Some(n) => offset = n,
            None => break,
        }
    }
    let want = library("irq_ambiguous.bsr", |t, d| {
        serde_json::to_value(backstep_query::events(t, d).unwrap()).unwrap()
    });
    assert_eq!(Value::Array(got.clone()), want);
    let entries = call(
        &mut s,
        "list_events",
        &json!({"kind": "entries", "limit": 1000}),
    );
    assert_eq!(
        entries["total"].as_u64().unwrap() as usize,
        got.iter().filter(|e| e["event"] == "entry").count()
    );
    let window = call(
        &mut s,
        "list_events",
        &json!({"from": 100_000, "to": 120_000, "limit": 1000}),
    );
    assert!(window["events"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| (100_000..=120_000).contains(&e["position"].as_u64().unwrap())));
    assert!(window["total"].as_u64().unwrap() > 0);
    // The crash recording (another file, the same firmware): its fault.
    let crash = call(
        &mut s,
        "list_events",
        &json!({"kind": "faults", "recording": fixture("irq_crash.bsr")}),
    );
    assert_eq!(crash["total"], 1);
    assert_eq!(crash["events"][0]["name"], "HardFault");
    assert_eq!(crash["events"][0]["causes"], json!(["invstate"]));
    assert_eq!(crash["events"][0]["at"]["address"], 0x1000);

    // why_variable is the library's why, its writes cut to the last ones.
    let mut why = call(
        &mut s,
        "why_variable",
        &json!({"variable": "g_interrupts", "max_writes": 1_000_000}),
    );
    let want = library("irq_ambiguous.bsr", |t, d| {
        let v = d.variable("g_interrupts").unwrap();
        serde_json::to_value(backstep_query::why(t, d, &v, None).unwrap()).unwrap()
    });
    let total = why["writes_total"].as_u64().unwrap();
    why.as_object_mut().unwrap().remove("writes_total");
    assert_eq!(why, want);
    assert!(total > 50);
    let short = call(
        &mut s,
        "why_variable",
        &json!({"variable": "g_interrupts", "max_writes": 3}),
    );
    assert_eq!(
        short["writes"].as_array().unwrap().as_slice(),
        &want["writes"].as_array().unwrap()[total as usize - 3..]
    );
    let earlier = call(
        &mut s,
        "why_variable",
        &json!({"variable": "g_interrupts", "position": 100_000}),
    );
    assert!(earlier["last_write"]["position"].as_u64().unwrap() < 100_000);
}

#[test]
fn stepping_and_running() {
    let mut s = server();
    // Steps: forwards and back to the same state; the ends stop them.
    let a = call(&mut s, "get_state", &json!({"position": 1000}));
    let b = call(&mut s, "step", &json!({"position": 1000, "count": 37}));
    assert_eq!(
        (b["position"].as_u64(), b["stopped"].as_str()),
        (Some(1037), Some("count"))
    );
    assert_eq!(
        b["state"],
        call(&mut s, "get_state", &json!({"position": 1037}))
    );
    let back = call(
        &mut s,
        "step",
        &json!({"position": 1037, "count": 37, "direction": "backward"}),
    );
    assert_eq!(back["state"], a);
    let one = call(&mut s, "step", &json!({"position": 1000}));
    assert_eq!(one["position"], 1001);
    assert_ne!(one["state"]["registers"], a["registers"]);
    let start = call(
        &mut s,
        "step",
        &json!({"position": 3, "count": 10, "direction": "backward"}),
    );
    assert_eq!(
        (start["position"].as_u64(), start["stopped"].as_str()),
        (Some(0), Some("start"))
    );
    let end = call(&mut s, "step", &json!({"position": 236_430, "count": 10}));
    assert_eq!(
        (end["position"].as_u64(), end["stopped"].as_str()),
        (Some(236_432), Some("end"))
    );
    // A state is the same however it is reached.
    assert_eq!(call(&mut s, "get_state", &json!({"position": 1000})), a);
    assert!(a["context"]["kind"].as_str().is_some());
    assert_eq!(a["registers"].as_object().unwrap().len(), 24);

    // Watchpoints: the first write forwards and the last one backwards are
    // why's first and last writes, with their values.
    let why = call(
        &mut s,
        "why_variable",
        &json!({"variable": "g_interrupts", "max_writes": 1_000_000}),
    );
    let writes = why["writes"].as_array().unwrap();
    let first = call(
        &mut s,
        "run",
        &json!({"position": 0, "until_variable": "g_interrupts"}),
    );
    assert_eq!(first["stopped"], "variable");
    assert_eq!(first["access"]["position"], writes[0]["position"]);
    assert_eq!(
        first["position"],
        writes[0]["position"].as_u64().unwrap() + 1
    );
    for k in ["before", "after", "at", "context", "write"] {
        assert_eq!(first["access"][k], writes[0][k], "{k}");
    }
    let last = call(
        &mut s,
        "run",
        &json!({"position": 236_432, "direction": "backward", "until_variable": "g_interrupts"}),
    );
    assert_eq!(last["stopped"], "variable");
    assert_eq!(last["position"], why["last_write"]["position"]);
    assert_eq!(last["access"]["after"], why["value"]);
    // Walking forwards write by write visits every write.
    let mut p = 0;
    for w in writes.iter().take(10) {
        let r = call(
            &mut s,
            "run",
            &json!({"position": p, "until_variable": "g_interrupts"}),
        );
        assert_eq!(r["access"]["position"], w["position"]);
        p = r["position"].as_u64().unwrap();
    }
    // Reads, as an access watch: the first access is no later than the
    // first write.
    let read = call(
        &mut s,
        "run",
        &json!({"position": 0, "until_variable": "g_interrupts", "access": "access"}),
    );
    assert!(read["access"]["position"].as_u64() <= writes[0]["position"].as_u64());

    // Breakpoints: a function, forwards and backwards, and an address.
    let isr = call(
        &mut s,
        "run",
        &json!({"position": 0, "until_location": "timer0_isr"}),
    );
    assert_eq!(isr["stopped"], "location");
    assert_eq!(isr["state"]["location"]["function"], "timer0_isr");
    assert_eq!(isr["state"]["context"]["name"], "IRQ8");
    let pc = isr["state"]["registers"]["pc"]
        .as_str()
        .unwrap()
        .to_string();
    let again = call(
        &mut s,
        "run",
        &json!({"position": isr["position"], "until_location": pc}),
    );
    assert!(again["position"].as_u64() > isr["position"].as_u64());
    assert_eq!(
        again["state"]["registers"]["pc"],
        isr["state"]["registers"]["pc"]
    );
    let back = call(
        &mut s,
        "run",
        &json!({"position": again["position"], "direction": "backward", "until_location": "timer0_isr"}),
    );
    assert_eq!(back["position"], isr["position"]);
    let none = call(&mut s, "run", &json!({"position": 236_000}));
    assert_eq!(
        (none["stopped"].as_str(), none["position"].as_u64()),
        (Some("end"), Some(236_432))
    );

    // Reads: the variable's value is why's; memory reads agree with it.
    let v = call(
        &mut s,
        "read_variable",
        &json!({"variable": "g_interrupts"}),
    );
    assert_eq!(v["value"], why["value"]);
    assert_eq!(v["variable"]["size"], 4);
    let m = call(
        &mut s,
        "read_memory",
        &json!({"address": "0x20000174", "length": 4}),
    );
    let n = why["value"].as_u64().unwrap();
    assert_eq!(m["bytes"], format!("{:08x}", (n as u32).swap_bytes()));
    let at = call(
        &mut s,
        "read_variable",
        &json!({"variable": "g_interrupts", "position": first["position"]}),
    );
    assert_eq!(at["value"], first["access"]["after"]);
    let unknown = call(
        &mut s,
        "read_memory",
        &json!({"address": "0x10000000", "length": 2}),
    );
    assert_eq!(unknown["bytes"], "????");
}

#[test]
fn line_steps_without_line_information() {
    // The fixture's ELF has no debug sections: no instruction has a line,
    // so a line step runs to the end (or the start).
    let mut s = server();
    let f = call(&mut s, "step", &json!({"position": 1000, "unit": "line"}));
    assert_eq!(
        (f["stopped"].as_str(), f["position"].as_u64()),
        (Some("end"), Some(236_432))
    );
    let b = call(
        &mut s,
        "step",
        &json!({"position": 1000, "unit": "line_over", "direction": "backward"}),
    );
    assert_eq!(
        (b["stopped"].as_str(), b["position"].as_u64()),
        (Some("start"), Some(0))
    );
    let r = call_raw(
        &mut s,
        "step",
        &json!({"position": 0, "unit": "line", "count": 10_001}),
    );
    assert_eq!(r["isError"], true);
    let r = call_raw(&mut s, "step", &json!({"position": 0, "unit": "lines"}));
    assert!(r["content"][0]["text"].as_str().unwrap().contains("one of"));
}
