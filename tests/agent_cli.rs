//! The command line and the MCP server end to end, run as agents and CI run them.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

fn exe() -> &'static str {
    env!("CARGO_BIN_EXE_rcad")
}

/// An empty folder to run in.
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("cad-agent-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn version_and_usage() {
    let o = Command::new(exe()).arg("--version").output().unwrap();
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains(env!("CARGO_PKG_VERSION")));
    let o = Command::new(exe()).arg("--help").output().unwrap();
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("run [--stop-on-error] [--defer] [--no-parts] script.json"));
    let o = Command::new(exe()).arg("--bogus").output().unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("unknown option --bogus"));
}

/// A fillet too big for its edge: `run` reports that step as failed and exits 1, the rest of
/// the script still runs, and the outputs land in the working directory.
#[test]
fn regression_stand_reports_the_failing_fillet() {
    let dir = scratch("stand");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/regression-stand.json");
    let o = Command::new(exe()).arg("run").arg(&script).current_dir(&dir).output().unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", String::from_utf8_lossy(&o.stderr));
    let lines: Vec<Value> = String::from_utf8_lossy(&o.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 10);
    let failed: Vec<u64> = lines.iter().filter(|l| l.get("error").is_some()).map(|l| l["step"].as_u64().unwrap()).collect();
    assert_eq!(failed, vec![6]);
    assert_eq!(lines[6]["result"]["ok"], json!(false));
    assert!(lines[6]["error"].as_str().unwrap().contains("Fillet 2"));
    assert!(dir.join("regression.png").exists() && dir.join("stand.stl").exists());

    // stopping at the first failure
    let o = Command::new(exe()).args(["run", "--stop-on-error"]).arg(&script).current_dir(&dir).output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 7);
}

struct Mcp {
    child: std::process::Child,
    out: BufReader<std::process::ChildStdout>,
    id: u64,
}

impl Mcp {
    fn start(dir: &Path) -> Mcp {
        let mut child = Command::new(exe()).arg("mcp").current_dir(dir).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Mcp { child, out, id: 0 }
    }

    fn line(&mut self, text: &str) -> Value {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{text}").unwrap();
        stdin.flush().unwrap();
        let mut l = String::new();
        self.out.read_line(&mut l).unwrap();
        serde_json::from_str(&l).unwrap()
    }

    fn req(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.line(&json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}).to_string())
    }

    /// (isError, the result's text)
    fn call(&mut self, name: &str, args: Value) -> (bool, String) {
        let r = self.req("tools/call", json!({"name": name, "arguments": args}));
        (r["result"]["isError"] == json!(true), r["result"]["content"][0]["text"].as_str().unwrap_or("").to_string())
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn mcp_protocol_and_errors() {
    let dir = scratch("mcp");
    let mut m = Mcp::start(&dir);
    let r = m.line("this is not json");
    assert_eq!(r["error"]["code"], json!(-32700));
    assert_eq!(r["id"], Value::Null);
    let r = m.req("initialize", json!({"protocolVersion": "2024-11-05", "capabilities": {}}));
    assert_eq!(r["result"]["protocolVersion"], json!("2024-11-05"));
    let r = m.req("initialize", json!({"protocolVersion": "1999-01-01", "capabilities": {}}));
    assert_eq!(r["result"]["protocolVersion"], json!("2025-06-18"));

    let r = m.req("tools/list", json!({}));
    for t in r["result"]["tools"].as_array().unwrap() {
        for (k, p) in t["inputSchema"]["properties"].as_object().unwrap() {
            assert!(p.get("description").is_some(), "{}.{k} has no description", t["name"]);
        }
    }

    assert!(!m.call("new_document", json!({})).0);
    assert!(!m.call("create_sketch", json!({"plane": "top"})).0);
    assert!(!m.call("sketch_add", json!({"sketch_id": 1, "items": [{"type": "rect", "corner1": [0, 0], "corner2": [40, 20]}]})).0);
    // typos and bad values are errors that say what was meant
    let (err, text) = m.call("add_feature", json!({"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "dept": 30}}));
    assert!(err && text.contains("did you mean 'depth'"), "{text}");
    let (err, text) = m.call("sketch_constrain", json!({"sketch_id": 1, "constraints": [{"type": "length", "l": 999, "value": 5}]}));
    assert!(err && text.contains("999"), "{text}");
    let (err, text) = m.call("sketch_add", json!({"sketch_id": 1, "items": [{"type": "circle", "center": [20, 10], "radius": -3}]}));
    assert!(err && text.contains("radius"), "{text}");
    assert!(m.call("set_variable", json!({"name": "x", "expr": "1 +"})).0);
    assert!(m.call("render", json!({"view": "sideways"})).0);

    let (err, text) = m.call("add_feature", json!({"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": 10}}));
    assert!(!err, "{text}");
    // compact JSON
    assert!(!text.contains('\n'));
    // a fillet that can't be built: an error, and with rollback the call is undone
    let fillet = json!({"edges": [{"kind": "edge", "point": [40, 10, 10]}], "radius": 50});
    let (err, text) = m.call("add_feature", json!({"kind": "fillet", "params": fillet, "rollback": true}));
    assert!(err && text.contains("new_errors") && text.contains("rolled_back"), "{text}");
    let (_, text) = m.call("describe", json!({}));
    let d: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(d["features"].as_array().unwrap().len(), 2);
    let (err, text) = m.call("add_feature", json!({"kind": "fillet", "params": fillet}));
    assert!(err && text.contains("new_errors"), "{text}");

    // exports create their folder and errors name the path
    let (err, text) = m.call("export", json!({"format": "stl", "path": "out/part.stl"}));
    assert!(!err, "{text}");
    assert!(dir.join("out/part.stl").exists());
    let (err, text) = m.call("open_document", json!({"path": "missing.json"}));
    assert!(err && text.contains("can't open missing.json"), "{text}");
}

/// A CAM call that fails part way leaves the Manufacture tab as it was: no half-made operation
/// (the operation used to be added before its sketch was looked up).
#[test]
fn failed_cam_op_adds_nothing() {
    let dir = scratch("camop");
    let script = dir.join("cam.json");
    let steps = json!([
        {"tool": "create_sketch", "args": {"plane": "top"}},
        {"tool": "sketch_add", "args": {"sketch_id": 1, "items": [{"type": "rect", "corner1": [0, 0], "corner2": [40, 30]}]}},
        {"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": 10}}},
        {"tool": "create_cam", "args": {}},
        {"tool": "cam_op", "args": {"cam": 0, "kind": "trace", "sketches": ["no such sketch"]}},
        {"tool": "cam_info", "args": {"cam": 0}}
    ]);
    std::fs::write(&script, steps.to_string()).unwrap();
    let o = Command::new(exe()).arg("run").arg(&script).current_dir(&dir).output().unwrap();
    let lines: Vec<Value> = String::from_utf8_lossy(&o.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 6, "{}", String::from_utf8_lossy(&o.stderr));
    for l in &lines[..4] {
        assert!(l.get("error").is_none(), "{l}");
    }
    assert!(lines[4]["error"].as_str().unwrap().contains("no sketch"), "{}", lines[4]);
    assert_eq!(lines[5]["result"]["operations"], json!([]), "{}", lines[5]);
}

/// CAM builds are cached between calls, and the cache follows every change: an operation edited, the part
/// changed, or the setup a following setup starts from changed.
#[test]
fn cam_builds_follow_every_change() {
    let dir = scratch("camcache");
    let script = dir.join("cam.json");
    let steps = json!([
        {"tool": "create_sketch", "args": {"plane": "top"}},
        {"tool": "sketch_add", "args": {"sketch_id": 1, "items": [{"type": "rect", "corner1": [0, 0], "corner2": [40, 30]}]}},
        {"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": 10}}},
        {"tool": "create_cam", "args": {"stock": {"side": 3, "top": 2}}},
        {"tool": "cam_tool", "args": {"cam": 0, "kind": "flat", "diameter": 6, "number": 1}},
        {"tool": "cam_op", "args": {"cam": 0, "kind": "contour", "tool": 1}},
        {"tool": "cam_info", "args": {"cam": 0}},
        {"tool": "cam_info", "args": {"cam": 0}},
        {"tool": "cam_op", "args": {"cam": 0, "id": 2, "stepdown": 1.0}},
        {"tool": "cam_info", "args": {"cam": 0}},
        {"tool": "create_sketch", "args": {"plane": "top"}},
        {"tool": "sketch_add", "args": {"sketch_id": 3, "items": [{"type": "rect", "corner1": [0, 0], "corner2": [60, 30]}]}},
        {"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 3}], "depth": 10}}},
        {"tool": "cam_info", "args": {"cam": 0}},
        {"tool": "create_cam", "args": {"name": "Op 2", "follows": "Manufacture 1", "orient": "bottom"}},
        {"tool": "cam_op", "args": {"cam": 1, "kind": "adaptive", "tool": 1}},
        {"tool": "cam_info", "args": {"cam": 1}},
        {"tool": "cam_op", "args": {"cam": 0, "id": 2, "delete": true}},
        {"tool": "cam_info", "args": {"cam": 1}}
    ]);
    std::fs::write(&script, steps.to_string()).unwrap();
    let o = Command::new(exe()).arg("run").arg(&script).current_dir(&dir).output().unwrap();
    let lines: Vec<Value> = String::from_utf8_lossy(&o.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 19, "{}", String::from_utf8_lossy(&o.stderr));
    for l in &lines {
        assert!(l.get("error").is_none(), "{l}");
    }
    let info = |i: usize| &lines[i]["result"];
    let op = |i: usize| info(i)["operations"][0].clone();
    // the same build twice
    assert_eq!(op(6), op(7));
    // an edited operation: more passes, so more moves
    assert!(op(9)["moves"].as_u64().unwrap() > op(7)["moves"].as_u64().unwrap(), "{} {}", op(7), op(9));
    // a longer part: a longer contour
    assert!(op(13)["cut_length"].as_f64().unwrap() > op(9)["cut_length"].as_f64().unwrap() + 30.0, "{} {}", op(9), op(13));
    // the setup that follows starts from what op 1 leaves: with op 1's contour gone there is more to clear
    let rough = |i: usize| info(i)["operations"][0]["cut_length"].as_f64().unwrap();
    assert!(rough(18) > rough(16) + 1.0, "{} {}", rough(16), rough(18));
}

/// The simulation is shared between simulate_cam and the export gate, and verify_gcode still reads the posted file:
/// a program edited after it was exported is caught, the untouched one passes.
#[test]
fn shared_simulation_still_catches_an_edited_program() {
    let dir = scratch("simcache");
    let steps = |extra: Value| {
        let mut v = json!([
            {"tool": "create_sketch", "args": {"plane": "top"}},
            {"tool": "sketch_add", "args": {"sketch_id": 1, "items": [{"type": "rect", "corner1": [0, 0], "corner2": [40, 30]}]}},
            {"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": 10}}},
            {"tool": "create_cam", "args": {"stock": {"side": 3, "top": 2}}},
            {"tool": "cam_tool", "args": {"cam": 0, "kind": "flat", "diameter": 6, "number": 1}},
            {"tool": "cam_op", "args": {"cam": 0, "kind": "contour", "tool": 1}}
        ]);
        v.as_array_mut().unwrap().extend(extra.as_array().unwrap().iter().cloned());
        v
    };
    let run = |name: &str, v: Value| -> Vec<Value> {
        let script = dir.join(name);
        std::fs::write(&script, v.to_string()).unwrap();
        let o = Command::new(exe()).arg("run").arg(&script).current_dir(&dir).output().unwrap();
        String::from_utf8_lossy(&o.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    };
    let a = run("a.json", steps(json!([
        {"tool": "simulate_cam", "args": {"cam": 0}},
        {"tool": "export_gcode", "args": {"cam": 0, "path": "p.nc"}},
        {"tool": "simulate_cam", "args": {"cam": 0}},
        {"tool": "verify_gcode", "args": {"cam": 0, "path": "p.nc"}},
        {"tool": "cam_info", "args": {"cam": 0}}
    ])));
    assert_eq!(a.len(), 11, "{a:?}");
    // the same run both times, and the export gate passed on it
    assert_eq!(a[6]["result"]["problems"], a[8]["result"]["problems"]);
    assert_eq!(a[6]["result"]["removed_mm3"], a[8]["result"]["removed_mm3"]);
    assert_eq!(a[7]["result"]["sim"]["ok"], json!(true), "{}", a[7]);
    assert_eq!(a[9]["result"]["ok"], json!(true), "{}", a[9]);
    // edit the posted program: after the first cutting move, a move through the middle of the part at that depth
    let info = &a[10]["result"];
    let (lo, hi) = (&info["part"]["min"], &info["part"]["max"]);
    let mid = |k: usize| (lo[k].as_f64().unwrap() + hi[k].as_f64().unwrap()) / 2.0;
    let text = std::fs::read_to_string(dir.join("p.nc")).unwrap();
    let top = hi[2].as_f64().unwrap();
    let mut done = false;
    let mut z = f64::INFINITY;
    let mut edited = vec![];
    for l in text.lines() {
        edited.push(l.to_string());
        if let Some(v) = l.split_whitespace().find_map(|w| w.strip_prefix('Z')).and_then(|v| v.parse::<f64>().ok()) {
            z = v;
        }
        if !done && z < top - 1.0 && l.starts_with("G1 ") && (l.contains('X') || l.contains('Y')) {
            edited.push(format!("G1 X{:.3} Y{:.3}", mid(0), mid(1)));
            done = true;
        }
    }
    assert!(done);
    std::fs::write(dir.join("p.nc"), edited.join("\n")).unwrap();
    let b = run("b.json", steps(json!([
        {"tool": "simulate_cam", "args": {"cam": 0}},
        {"tool": "verify_gcode", "args": {"cam": 0, "path": "p.nc"}}
    ])));
    assert_eq!(b[7]["result"]["ok"], json!(false), "{}", b[7]);
    assert!(!b[7]["result"]["problems"].as_array().unwrap().is_empty(), "{}", b[7]);
}

/// The high-detail simulation: a block contoured to size with its top left on reads the walls on size and the
/// top's stock to the micrometre, and a box looks closer.
#[test]
fn detail_simulation_measures_what_is_left() {
    let dir = scratch("hd-sim");
    let script = dir.join("hd.json");
    std::fs::write(
        &script,
        json!([
            {"tool": "create_sketch", "args": {"plane": "top"}},
            {"tool": "sketch_add", "args": {"sketch_id": 1, "items": [{"type": "rect", "corner1": [0, 0], "corner2": [40, 30]}]}},
            {"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": 10}}},
            {"tool": "create_cam", "args": {"stock": {"side": 3, "top": 0.25}}},
            {"tool": "cam_tool", "args": {"cam": 0, "kind": "flat", "diameter": 6, "number": 1}},
            {"tool": "cam_op", "args": {"cam": 0, "kind": "contour", "tool": 1}},
            {"tool": "simulate_cam", "args": {"cam": 0, "detail": {}, "path": "hd.png"}},
            {"tool": "simulate_cam", "args": {"cam": 0, "detail": {"box": {"min": [0, 0, -12], "max": [6, 6, 0]}, "colour": "operation"}}},
            {"tool": "simulate_cam", "args": {"cam": 0, "detail": {"cel": 0.1}}},
            {"tool": "export_cam_simulation", "args": {"cam": 0, "detail": {"range": 0.01}, "path": "hd.html"}},
            {"tool": "export_gcode", "args": {"cam": 0, "path": "hd.nc", "allow_problems": true}},
            {"tool": "verify_gcode", "args": {"cam": 0, "path": "hd.nc", "detail": {}, "picture": "hd-gcode.png"}},
            {"tool": "create_cam", "args": {"name": "Op 2", "follows": "Manufacture 1", "orient": "bottom"}},
            {"tool": "cam_op", "args": {"cam": 1, "kind": "contour", "tool": 1}},
            {"tool": "export_cam_simulation", "args": {"cam": 1, "detail": {}, "path": "hd2.html"}}
        ])
        .to_string(),
    )
    .unwrap();
    let o = Command::new(exe()).arg("run").arg(&script).current_dir(&dir).output().unwrap();
    let out: Vec<Value> = String::from_utf8_lossy(&o.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let whole = &out[6]["result"];
    // the top: 0.25 left on; the walls: cut to size, nothing cut in
    let left = whole["most_stock_left"]["um"].as_f64().unwrap();
    assert!((left - 250.0).abs() < 0.5, "{whole}");
    assert!(whole["largest_gouge"].is_null() || whole["largest_gouge"]["um"].as_f64().unwrap() < 1.0, "{whole}");
    let walls = whole["faces"].as_array().unwrap().iter().filter(|f| f["normal"][2].as_f64().unwrap().abs() < 0.1).count();
    assert_eq!(walls, 4, "{whole}");
    for f in whole["faces"].as_array().unwrap().iter().filter(|f| f["normal"][2].as_f64().unwrap().abs() < 0.1) {
        assert!(f["max_um"].as_f64().unwrap() < 1.0 && f["min_um"].as_f64().unwrap() > -1.0, "{f}");
    }
    assert!(dir.join("hd.png").exists());
    // the box: finer
    let close = &out[7]["result"];
    assert!(close["cell_mm"].as_f64().unwrap() < whole["cell_mm"].as_f64().unwrap() / 3.0, "{close}");
    // a misspelt key is an error
    assert!(out[8]["error"].as_str().unwrap().contains("cell"), "{}", out[8]);
    // the page: the same result, with the surface and the summary in it
    let page = &out[9]["result"];
    assert!((page["most_stock_left"]["um"].as_f64().unwrap() - 250.0).abs() < 0.5, "{page}");
    let html = std::fs::read_to_string(dir.join("hd.html")).unwrap();
    assert!(html.contains("window.HD = ") && html.contains("\"range\":0.01") && html.contains("most_stock_left") && !html.contains("/*__DATA__*/"));
    // with the moves to play back
    assert!(html.contains("\"play\":{") && html.contains("\"earlier\":false"), "no playback in the page");
    // the posted program (its corners as arcs) read back at micrometres leaves the same
    let prog = &out[11]["result"];
    assert_eq!(prog["from_program"].as_array().map(|a| a.len()), Some(1), "{prog}");
    assert!((prog["most_stock_left"]["um"].as_f64().unwrap() - 250.0).abs() < 1.0, "{prog}");
    for f in prog["faces"].as_array().unwrap().iter().filter(|f| f["normal"][2].as_f64().unwrap().abs() < 0.1) {
        assert!(f["max_um"].as_f64().unwrap() < 1.5 && f["min_um"].as_f64().unwrap() > -1.5, "{f}");
    }
    assert!(dir.join("hd-gcode.png").exists());
    // the page of a setup that follows another plays the whole job: op 1 from the stock, then op 2 from what it left
    assert!(out[14]["result"]["exported"].is_string(), "{}", out[14]);
    let html = std::fs::read_to_string(dir.join("hd2.html")).unwrap();
    let data = html.split("window.HD = ").nth(1).and_then(|t| t.split("; window.BLOB64").next()).unwrap();
    let play: Value = serde_json::from_str::<Value>(data).unwrap()["play"].clone();
    let setups = play["setups"].as_array().unwrap();
    assert_eq!(setups.len(), 2, "{play}");
    assert_eq!((setups[0]["earlier"].as_bool(), setups[1]["earlier"].as_bool()), (Some(false), Some(true)));
    assert!(setups.iter().all(|s| s["n"].as_u64().unwrap() > 0));
    assert_eq!(play["n"].as_u64(), Some(setups[0]["n"].as_u64().unwrap() + setups[1]["n"].as_u64().unwrap()));
}

/// A Rhai script builds a feature tree, not baked solids: the saved document has the variables,
/// dimensioned sketches and features, and changing a variable resizes the part when it reopens.
#[test]
fn script_builds_an_editable_feature_tree() {
    let dir = scratch("script-doc");
    std::fs::write(
        dir.join("plate.rhai"),
        r#"
let doc = new_document();
doc.variable("w", 60);
doc.variable("t", 8);
let base = doc.sketch("top", "Plate");
base.rect([0, 0], "w", 40);
doc.extrude(base, "t");
let holes = doc.sketch(doc.faces(#{normal: [0, 0, 1]})[0], "Holes");
for x in [-20, 20] { holes.circle([x, 0], 6); }
doc.extrude(holes, 10, #{op: "remove", end: "through_all"});
doc.fillet(doc.edges().filter(|e| e.type == "line" && e.start[0] == e.end[0] && e.start[1] == e.end[1]), 3);
let failed = false;
try { doc.fillet(doc.edges().filter(|e| e.type == "line"), 50); } catch { failed = true; }
doc.save("plate.json");
doc.export_file("plate.step");
doc.render("plate.png", "iso");
#{parts: doc.parts(), failed: failed, features: doc.describe().features.len(), tool: doc.tool("feature_defaults", #{kind: "hole"}).kind}
"#,
    )
    .unwrap();
    let o = Command::new(exe()).args(["script", "plate.rhai"]).current_dir(&dir).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let out: Value = serde_json::from_str(String::from_utf8_lossy(&o.stdout).lines().last().unwrap()).unwrap();
    // the too-big fillet threw and was taken out again
    assert_eq!(out["failed"], json!(true));
    assert_eq!(out["features"], json!(5));
    // any MCP tool through `tool` (Rhai keeps `call` for function pointers)
    assert_eq!(out["tool"], json!("hole"));
    let vol = out["parts"][0]["volume_mm3"].as_f64().unwrap();
    let hole = std::f64::consts::PI * 9.0 * 8.0;
    let corners = 4.0 * (9.0 - std::f64::consts::PI * 9.0 / 4.0) * 8.0;
    assert!((vol - (60.0 * 40.0 * 8.0 - 2.0 * hole - corners)).abs() < 1.0, "{vol}");

    assert!(dir.join("plate.step").exists() && dir.join("plate.png").exists());
    let saved = std::fs::read_to_string(dir.join("plate.json")).unwrap();
    for want in ["\"Plate\"", "\"Holes\"", "\"expr\": \"w\"", "\"depth\": \"t\"", "\"diameter\"", "Fillet"] {
        assert!(saved.contains(want) || saved.replace(' ', "").contains(&want.replace(' ', "")), "saved document lacks {want}");
    }

    // editing the variable resizes the reopened part, as it would in the editor
    std::fs::write(dir.join("wider.rhai"), "let d = open_document(\"plate.json\"); d.variable(\"w\", 80); d.parts()[0].bbox_mm").unwrap();
    let o = Command::new(exe()).args(["script", "wider.rhai"]).current_dir(&dir).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let bbox: Value = serde_json::from_str(String::from_utf8_lossy(&o.stdout).lines().last().unwrap()).unwrap();
    let w = bbox[1][0].as_f64().unwrap() - bbox[0][0].as_f64().unwrap();
    assert!((w - 80.0).abs() < 1e-3, "{bbox}");

    // a relative document is also found next to the script, run from another folder
    let o = Command::new(exe()).args(["script", &format!("{}/wider.rhai", dir.file_name().unwrap().to_string_lossy())]).current_dir(dir.parent().unwrap()).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

/// sketch_add `dims` stores driving dimensions, and their expressions resize the geometry.
#[test]
fn sketch_add_dims_drive_the_geometry() {
    let dir = scratch("dims");
    let steps = json!([
        {"tool": "set_variable", "args": {"name": "d", "expr": "12"}},
        {"tool": "create_sketch", "args": {"plane": "top"}},
        {"tool": "sketch_add", "args": {"sketch_id": 1, "items": [
            {"type": "center_rect", "center": [0, 0], "corner": [10, 10], "dims": {"width": "50", "height": "d * 2"}},
            {"type": "circle", "center": [0, 0], "radius": 3, "dims": {"diameter": "d"}},
            {"type": "line", "from": [30, 0], "to": [40, 0], "dims": true, "construction": true},
            {"type": "line", "from": [30, 5], "to": [42.819394117, 5], "dims": true, "construction": true}
        ]}},
        {"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": 5}}},
        {"tool": "sketch_add", "args": {"sketch_id": 1, "items": [{"type": "ellipse", "center": [0, 0], "major_end": [5, 0], "minor_radius": 2, "dims": true}]}},
        {"tool": "set_variable", "args": {"name": "d", "expr": "20"}},
        {"tool": "save_document", "args": {"path": "dims.json"}}
    ]);
    std::fs::write(dir.join("dims-run.json"), steps.to_string()).unwrap();
    let o = Command::new(exe()).args(["run", "dims-run.json"]).current_dir(&dir).output().unwrap();
    let lines: Vec<Value> = String::from_utf8_lossy(&o.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert!(lines[2].get("error").is_none(), "{}", lines[2]);
    assert_eq!(lines[2]["result"]["created"][0]["dims"], json!(["width 50", "height d * 2"]));
    assert_eq!(lines[2]["result"]["created"][2]["dims"], json!(["length 10"]));
    // a size that isn't round (from imported geometry, say) keeps every digit, so solving doesn't move it
    assert_eq!(lines[2]["result"]["created"][3]["dims"], json!(["length 12.819394117"]));
    let part = &lines[3]["result"]["parts"][0];
    assert_eq!(part["bbox_mm"], json!([[-25.0, -12.0, 0.0], [25.0, 12.0, 5.0]]), "{part}");
    let vol = 50.0 * 24.0 * 5.0 - std::f64::consts::PI * 36.0 * 5.0;
    assert!((part["volume_mm3"].as_f64().unwrap() - vol).abs() < 0.5, "{part}");
    // an item without dimensionable sizes says which ones have them
    assert!(lines[4]["error"].as_str().unwrap().contains("ellipse takes no dims"), "{}", lines[4]);
    // a sketch that was already solved is solved again when a variable it uses changes
    let part = &lines[5]["result"]["parts"][0];
    assert_eq!(part["bbox_mm"], json!([[-25.0, -20.0, 0.0], [25.0, 20.0, 5.0]]), "{}", lines[5]);
}

/// set_rollback builds only the features above the bar, keeps the rest, and comes back in the
/// saved document and describe; null puts the bar back at the end.
#[test]
fn rollback_bar_builds_only_the_features_above_it() {
    let dir = scratch("rollback");
    let script = json!([
        {"tool": "new_document", "args": {}},
        {"tool": "create_sketch", "args": {"plane": "top"}},
        {"tool": "sketch_add", "args": {"sketch_id": 1, "items": [{"type": "rect", "corner1": [0, 0], "corner2": [20, 10]}]}},
        {"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": 5}}},
        {"tool": "edit_feature", "args": {"id": 2, "params": {"depth": "8"}}},
        {"tool": "set_rollback", "args": {"at": 1}},
        {"tool": "save_document", "args": {"path": "rb.json"}},
        {"tool": "describe", "args": {}},
        {"tool": "set_rollback", "args": {"at": 5}},
        {"tool": "set_rollback", "args": {"at": null}},
    ]);
    std::fs::write(dir.join("rb-script.json"), script.to_string()).unwrap();
    let o = Command::new(exe()).args(["run", "rb-script.json"]).current_dir(&dir).output().unwrap();
    let lines: Vec<Value> = String::from_utf8_lossy(&o.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 10, "{}", String::from_utf8_lossy(&o.stdout));
    for l in &lines[..8] {
        assert!(l.get("error").is_none(), "{l}");
    }
    let vol = lines[4]["result"]["parts"][0]["volume_mm3"].as_f64().unwrap();
    assert!((vol - 20.0 * 10.0 * 8.0).abs() < 1.0, "{vol}");
    // rolled back above the extrude: no part, but the extrude is still there
    assert_eq!(lines[5]["result"]["parts"], json!([]));
    assert_eq!(lines[5]["result"]["rollback"], json!(1));
    assert_eq!(lines[7]["result"]["rollback"], json!(1));
    assert_eq!(lines[7]["result"]["features"].as_array().unwrap().len(), 2);
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("rb.json")).unwrap()).unwrap();
    let rb = saved.pointer("/studios/0/doc/rollback").or_else(|| saved.get("rollback"));
    assert_eq!(rb, Some(&json!(1)), "{saved}");
    assert!(lines[8]["error"].as_str().unwrap().contains("there are 2 features"), "{}", lines[8]);
    assert_eq!(lines[9]["result"]["rollback"], Value::Null);
    assert_eq!(lines[9]["result"]["parts"].as_array().unwrap().len(), 1);
}

/// Run `rcad run <args>` in `dir`, failing the test (and stopping it) if it takes longer than `secs`.
fn run_within(dir: &Path, args: &[&str], envs: &[(&str, &str)], secs: u64) -> (Option<i32>, Vec<Value>) {
    let mut child = Command::new(exe()).arg("run").args(args).envs(envs.iter().copied()).current_dir(dir).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let out = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || BufReader::new(out).lines().map_while(Result::ok).map(|l| serde_json::from_str::<Value>(&l).unwrap()).collect::<Vec<_>>());
    let start = std::time::Instant::now();
    loop {
        if let Some(st) = child.try_wait().unwrap() {
            return (st.code(), reader.join().unwrap());
        }
        if start.elapsed() > std::time::Duration::from_secs(secs) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("rcad run {args:?} took longer than {secs} s");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// The VTOL report's cable: ten round pieces (extrudes and sheared single-line sweeps) overlapping at
/// their ends, then one union of all of them. It never returned (OpenCascade looping on the sweeps'
/// approximated surfaces), and a few of the joints came back as "the parts don't touch".
#[test]
fn union_of_overlapping_cable_pieces_finishes() {
    let dir = scratch("union-hang");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/union-hang.json");
    let (code, lines) = run_within(&dir, &[script.to_str().unwrap()], &[], 120);
    let last = lines.last().unwrap();
    assert_eq!(code, Some(0), "{last}");
    let parts = last["result"]["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 1, "{last}");
    // the pieces' volumes less their overlaps
    let v = parts[0]["volume_mm3"].as_f64().unwrap();
    assert!(v > 2400.0 && v < 2600.0, "{v}");
}

fn stall_script(dir: &Path) {
    let script = json!([
        {"tool": "new_document", "args": {}},
        {"tool": "create_sketch", "args": {"plane": "top"}},
        {"tool": "sketch_add", "args": {"sketch_id": 1, "items": [{"type": "rect", "corner1": [0, 0], "corner2": [10, 10]}]}},
        {"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": 5}, "name": "Stuck"}},
        {"tool": "create_sketch", "args": {"plane": "top"}},
        {"tool": "sketch_add", "args": {"sketch_id": 3, "items": [{"type": "circle", "center": [30, 0], "radius": 3}]}},
        {"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 3}], "depth": 5}}},
    ]);
    std::fs::write(dir.join("stall.json"), script.to_string()).unwrap();
}

/// A feature the kernel never finishes is stopped after the time limit: that step fails with an error
/// saying so, and the script carries on (the feature stays skipped, the next part is built).
#[test]
fn a_feature_that_never_finishes_is_stopped() {
    let dir = scratch("stall");
    stall_script(&dir);
    let env = [("RCAD_TEST_STALL_FEATURE", "Stuck"), ("RCAD_FEATURE_TIMEOUT", "2")];
    let (code, lines) = run_within(&dir, &["stall.json"], &env, 60);
    assert_eq!(code, Some(1));
    assert_eq!(lines.len(), 7);
    assert!(lines[3]["error"].as_str().unwrap().contains("stopped on this feature after 2 s"), "{}", lines[3]);
    assert!(lines[6].get("error").is_none(), "{}", lines[6]);
    assert_eq!(lines[6]["result"]["parts"].as_array().unwrap().len(), 1);
}

/// The kernel worker ends with the program that started it, also when that is killed outright in the
/// middle of a feature (it used to go on at full speed with nobody waiting).
#[cfg(target_os = "linux")]
#[test]
fn the_kernel_worker_ends_with_its_parent() {
    let dir = scratch("orphan");
    stall_script(&dir);
    let mut child = Command::new(exe()).args(["run", "stall.json"]).env("RCAD_TEST_STALL_FEATURE", "Stuck").current_dir(&dir).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let pid = child.id();
    let start = std::time::Instant::now();
    let worker = loop {
        let kids = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
        if let Some(w) = kids.split_whitespace().next() {
            break w.to_string();
        }
        assert!(start.elapsed().as_secs() < 30, "no kernel worker");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    // let it get to the stuck feature
    std::thread::sleep(std::time::Duration::from_secs(1));
    child.kill().unwrap(); // SIGKILL
    child.wait().unwrap();
    let start = std::time::Instant::now();
    while Path::new(&format!("/proc/{worker}")).exists() && std::fs::read_to_string(format!("/proc/{worker}/stat")).map(|s| !s.contains(") Z ")).unwrap_or(false) {
        assert!(start.elapsed().as_secs() < 5, "the kernel worker {worker} outlived its parent");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// `n` separate cylinders, three calls each (the VTOL report's scaling repro), with a list_geometry
/// after the first half, which reads the built parts.
fn cylinders_script(n: usize, check_halfway: bool) -> Value {
    let mut steps = vec![json!({"tool": "new_document", "args": {"units": "mm"}})];
    for i in 0..n {
        steps.push(json!({"tool": "create_sketch", "args": {"plane": "top"}}));
        steps.push(json!({"tool": "sketch_add", "args": {"sketch_id": 2 * i + 1, "items": [{"type": "circle", "center": [i * 5, 0], "radius": 1.5}]}}));
        steps.push(json!({"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 2 * i + 1}], "depth": "10", "op": "new"}}}));
        if check_halfway && i == n / 2 {
            steps.push(json!({"tool": "list_geometry", "args": {"type": "faces", "normal": [0, 0, 1]}}));
        }
    }
    Value::Array(steps)
}

/// `run --defer` builds only where a call reads the parts and at the end, and ends with the same parts
/// as building after every call; `--no-parts` leaves the parts lists out.
#[test]
fn deferred_builds_give_the_same_parts() {
    let dir = scratch("defer");
    std::fs::write(dir.join("cyl.json"), cylinders_script(20, true).to_string()).unwrap();
    let (code, every) = run_within(&dir, &["cyl.json"], &[], 120);
    assert_eq!(code, Some(0));
    let (code, deferred) = run_within(&dir, &["--defer", "cyl.json"], &[], 120);
    assert_eq!(code, Some(0));
    let builds: Vec<&Value> = deferred.iter().filter(|l| l["tool"] == json!("(build)")).collect();
    assert_eq!(builds.len(), 2, "one before list_geometry, one at the end");
    assert_eq!(deferred[3]["result"]["deferred"], json!(true), "{}", deferred[3]);
    // list_geometry saw the eleven parts built so far, as without --defer
    let faces = |ls: &[Value]| ls.iter().find(|l| l["tool"] == json!("list_geometry")).unwrap()["result"]["bodies"].as_array().unwrap().len();
    assert_eq!(faces(&deferred), faces(&every));
    assert_eq!(deferred.last().unwrap()["result"]["parts"], every.last().unwrap()["result"]["parts"]);
    let (_, brief) = run_within(&dir, &["--defer", "--no-parts", "cyl.json"], &[], 120);
    let last = &brief.last().unwrap()["result"];
    assert!(last.get("parts").is_none() && last["part_count"] == json!(20), "{last}");
}

/// The batch tool: one build for many calls, and a feature the batch leaves failing is reported.
#[test]
fn batch_builds_once_and_reports_failing_features() {
    let dir = scratch("batch");
    let mut m = Mcp::start(&dir);
    m.req("initialize", json!({"protocolVersion": "2024-11-05", "capabilities": {}}));
    assert!(!m.call("new_document", json!({})).0);
    let calls: Vec<Value> = cylinders_script(5, false).as_array().unwrap()[1..].to_vec();
    let (err, text) = m.call("batch", json!({"calls": calls}));
    assert!(!err, "{text}");
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["parts"].as_array().unwrap().len(), 5, "{v}");
    assert_eq!(v["results"].as_array().unwrap().len(), 15);
    assert_eq!(v["results"][2]["result"]["deferred"], json!(true));
    // a fillet far too big for its edges: the batch's result says so
    let (err, text) = m.call("batch", json!({"parts": false, "calls": [
        {"tool": "add_feature", "args": {"kind": "fillet", "params": {"edges": [{"kind": "face", "point": [0, 0, 10], "normal": [0, 0, 1]}], "radius": 50}}},
    ]}));
    let v: Value = serde_json::from_str(&text).unwrap();
    assert!(err && v["ok"] == json!(false) && v["new_errors"][0]["name"] == json!("Fillet 1"), "{v}");
    assert!(v.get("parts").is_none() && v["part_count"] == json!(5), "{v}");
}

/// `run --defer`: a sketch on an offset plane takes the plane's frame from the document, so it waits for
/// the build like a sketch on an origin plane (each one used to build everything before it). A plane on a
/// built face still needs the build.
#[test]
fn deferred_sketches_on_offset_planes_need_no_build() {
    let dir = scratch("defer-planes");
    let mut steps = vec![json!({"tool": "new_document", "args": {"units": "mm"}}), json!({"tool": "set_variable", "args": {"name": "h", "expr": "12"}})];
    // offsets from each origin plane (one by a variable, one flipped), then a plane on a plane
    let planes = [
        json!({"base": {"kind": "origin_plane", "plane": "Top"}, "offset": "h"}),
        json!({"base": {"kind": "origin_plane", "plane": "Front"}, "offset": "-7.5"}),
        json!({"base": {"kind": "origin_plane", "plane": "Right"}, "offset": "30", "flip": true}),
        json!({"base": {"kind": "feature_plane", "feature": 1}, "offset": "h / 2"}),
    ];
    for (i, p) in planes.iter().enumerate() {
        let id = 3 * i + 1;
        steps.push(json!({"tool": "add_feature", "args": {"kind": "plane", "params": p}}));
        steps.push(json!({"tool": "create_sketch", "args": {"plane": {"kind": "feature_plane", "feature": id}}}));
        steps.push(json!({"tool": "sketch_add", "args": {"sketch_id": id + 1, "items": [{"type": "circle", "center": [40 * i, 60], "radius": 4}]}}));
        steps.push(json!({"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": id + 1}], "depth": "5", "op": "new"}}}));
    }
    // a plane on the first part's end face: this one is only known once that part is built
    steps.push(json!({"tool": "add_feature", "args": {"kind": "plane", "params": {"base": {"kind": "face", "point": [0, 60, 17], "normal": [0, 0, 1]}, "offset": "3"}}}));
    steps.push(json!({"tool": "create_sketch", "args": {"plane": {"kind": "feature_plane", "feature": 13}}}));
    std::fs::write(dir.join("planes.json"), Value::Array(steps).to_string()).unwrap();
    let (code, every) = run_within(&dir, &["planes.json"], &[], 120);
    assert_eq!(code, Some(0), "{every:?}");
    let (code, deferred) = run_within(&dir, &["--defer", "planes.json"], &[], 120);
    assert_eq!(code, Some(0), "{deferred:?}");
    let builds: Vec<&Value> = deferred.iter().filter(|l| l["tool"] == json!("(build)")).collect();
    assert_eq!(builds.len(), 2, "one before the sketch on the face's plane, one at the end: {deferred:?}");
    assert_eq!(builds[0]["step"], json!(19), "{}", builds[0]);
    // every sketch sits where it does when each call is built
    let frames = |ls: &[Value]| ls.iter().filter(|l| l["tool"] == json!("create_sketch")).map(|l| l["result"]["frame"].clone()).collect::<Vec<_>>();
    assert_eq!(frames(&deferred).len(), 5);
    for (a, b) in frames(&deferred).iter().zip(&frames(&every)) {
        for k in ["origin", "x", "y", "normal"] {
            for j in 0..3 {
                assert!((a[k][j].as_f64().unwrap() - b[k][j].as_f64().unwrap()).abs() < 1e-9, "{a} / {b}");
            }
        }
    }
    assert_eq!(deferred.last().unwrap()["result"]["parts"], every[every.len() - 3]["result"]["parts"]);
}

/// `run --defer`: import_file still gives the parts the names and colours of the file (it took them from
/// the build before the import, so a deferred import left them all unnamed and grey).
#[test]
fn deferred_import_keeps_the_names_from_the_file() {
    let dir = scratch("defer-import");
    let make = json!([
        {"tool": "new_document", "args": {}},
        {"tool": "create_sketch", "args": {"plane": "top"}},
        {"tool": "sketch_add", "args": {"sketch_id": 1, "items": [{"type": "rect", "corner1": [0, 0], "corner2": [20, 10]}]}},
        {"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": "5"}}},
        {"tool": "set_part", "args": {"body": [2, 0], "name": "Lid", "color": "#c81e1e"}},
        {"tool": "export", "args": {"format": "step", "path": "lid.step"}},
    ]);
    std::fs::write(dir.join("make.json"), make.to_string()).unwrap();
    assert_eq!(run_within(&dir, &["make.json"], &[], 120).0, Some(0));
    let import = json!([
        {"tool": "new_document", "args": {}},
        {"tool": "import_file", "args": {"path": "lid.step"}},
        {"tool": "save_document", "args": {"path": "imported.json"}},
    ]);
    std::fs::write(dir.join("import.json"), import.to_string()).unwrap();
    for flags in [vec![], vec!["--defer", "--no-parts"]] {
        let mut args = flags.clone();
        args.push("import.json");
        let (code, lines) = run_within(&dir, &args, &[], 120);
        assert_eq!(code, Some(0), "{lines:?}");
        let r = &lines.iter().find(|l| l["tool"] == json!("import_file")).unwrap()["result"];
        assert_eq!(r["named_from_file"], json!(1), "{flags:?}: {r}");
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("imported.json")).unwrap()).unwrap();
        let part = &doc["studios"][0]["doc"]["parts"]["1:0"];
        assert_eq!(part["name"], json!("Lid"), "{flags:?}: {doc}");
        assert_eq!(part["color"], json!([200, 30, 30]), "{flags:?}: {doc}");
    }
}

/// A Part Studio built while it was the active one is not built again for the assembly that takes its
/// parts. The kernel resumes only the last few documents it built, so with more Part Studios than that
/// the first assembly_insert from each early one used to build it a second time from scratch.
#[test]
fn part_studios_are_not_built_again_for_the_assembly() {
    let dir = scratch("asm-rebuild");
    let n = 8;
    let mut steps = vec![json!({"tool": "new_document", "args": {}})];
    for k in 0..n {
        if k > 0 {
            steps.push(json!({"tool": "new_part_studio", "args": {}}));
        }
        steps.push(json!({"tool": "create_sketch", "args": {"plane": "top"}}));
        steps.push(json!({"tool": "sketch_add", "args": {"sketch_id": 1, "items": [{"type": "circle", "center": [0, 0], "radius": 5 + k}]}}));
        steps.push(json!({"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": "10"}}}));
    }
    steps.insert(8, json!({"tool": "set_part", "args": {"body": [2, 0], "material": "ABS"}}));
    steps.push(json!({"tool": "create_assembly", "args": {}}));
    for k in 0..n {
        steps.push(json!({"tool": "assembly_insert", "args": {"assembly": 0, "studio": k, "body": [2, 0]}}));
    }
    steps.push(json!({"tool": "assembly_info", "args": {"assembly": 0}}));
    // the second Part Studio changes after it was built: that one is built again, and the assembly has
    // the longer part
    let mut changed = steps.clone();
    changed.push(json!({"tool": "switch_part_studio", "args": {"index": 1}}));
    changed.push(json!({"tool": "edit_feature", "args": {"id": 2, "params": {"depth": "25"}}}));
    changed.push(json!({"tool": "switch_part_studio", "args": {"index": 7}}));
    changed.push(json!({"tool": "assembly_info", "args": {"assembly": 0}}));
    std::fs::write(dir.join("asm.json"), Value::Array(steps).to_string()).unwrap();
    std::fs::write(dir.join("changed.json"), Value::Array(changed).to_string()).unwrap();
    // CAD_TIME makes the kernel print a line for every feature it runs
    let extrudes = |script: &str, flags: &[&str]| -> (usize, f64) {
        let o = Command::new(exe()).arg("run").args(flags).arg(script).env("CAD_TIME", "1").current_dir(&dir).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
        let last: Value = serde_json::from_str(String::from_utf8_lossy(&o.stdout).lines().last().unwrap()).unwrap();
        (String::from_utf8_lossy(&o.stderr).lines().filter(|l| l.contains("(extrude)")).count(), last["result"]["bom"][1]["mass_g"].as_f64().unwrap())
    };
    for flags in [vec![], vec!["--defer", "--no-parts"]] {
        let (runs, mass) = extrudes("asm.json", &flags);
        assert_eq!(runs, n, "{flags:?}: each Part Studio's extrude runs once");
        // switching back to the Part Studio builds it (the kernel no longer has it) and the edit once
        // more; deferred, that is one build
        let (runs, longer) = extrudes("changed.json", &flags);
        assert_eq!(runs, n + if flags.is_empty() { 2 } else { 1 }, "{flags:?}");
        assert!((longer / mass - 2.5).abs() < 1e-3, "{flags:?}: {mass} g, then {longer} g");
    }
}

/// Time the scaling repro (60, 120, 240 cylinders) with and without --defer:
/// `cargo test --release --test agent_cli scaling_bench -- --ignored --nocapture`.
#[test]
#[ignore]
fn scaling_bench() {
    let dir = scratch("bench");
    for n in [60, 120, 240] {
        std::fs::write(dir.join(format!("s{n}.json")), cylinders_script(n, false).to_string()).unwrap();
        for flags in [vec![], vec!["--defer"]] {
            let t = std::time::Instant::now();
            let mut args = flags.clone();
            let f = format!("s{n}.json");
            args.push(&f);
            let (code, _) = run_within(&dir, &args, &[], 1200);
            assert_eq!(code, Some(0));
            println!("{n} bodies {flags:?}: {:.1} s", t.elapsed().as_secs_f64());
        }
    }
}
