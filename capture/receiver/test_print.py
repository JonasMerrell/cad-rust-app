"""Tests for the phone app's printing routes (python3 -m unittest capture/receiver/test_print.py).

A stub filament hub and Moonraker answer on local ports, a stub `orca-slice` writes G-code and a
preview page and prints orca-slice's JSON, and a stub `rcad` writes the STL.
"""
import http.client
import json
import os
import stat
import sys
import tempfile
import textwrap
import threading
import time
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import rcad_capture_receiver as r  # noqa: E402
import rcad_print  # noqa: E402
import rcad_projects as rp  # noqa: E402

HUB_TOKEN = "hub-secret-token-123"

RCAD = textwrap.dedent('''\
    #!/usr/bin/env python3
    import json, sys
    steps = json.load(open(sys.argv[-1]))
    for s in steps:
        if s["tool"] == "export":
            open(s["args"]["path"], "w").write("solid part\\nendsolid part\\n")
        print(json.dumps({"tool": s["tool"], "result": {"ok": True}}))
''')

ORCA = textwrap.dedent('''\
    #!/usr/bin/env python3
    import json, os, sys
    a = sys.argv[1:]
    log = os.environ["STUB_ORCA_LOG"]
    open(log, "a").write(json.dumps(a) + "\\n")
    if a == ["--list"]:
        print("machine:\\n  SimpleCore\\nprocess:\\n  SimpleCore Parts 0.2\\n  SimpleCore Parts 0.25\\n"
              "filament:\\n  SimpleCore ABS Sunlu\\n  SimpleCore ASA\\n  SimpleCore Fiberon PET-CF \\n")
        sys.exit(0)
    if "SimpleCore Parts 0.25" in a and "draft_shield=disabled" not in a:
        sys.stderr.write("orca-slice: slice FAILED (exit 206, No object is fully inside the print volume.)\\n"
                         "hint: this process has draft_shield=enabled ...; retry with --set draft_shield=disabled\\n")
        sys.exit(1)
    out = a[a.index("-o") + 1]
    open(out, "w").write("; generated\\nT0\\n")
    html = os.path.splitext(out)[0] + ".html"
    open(html, "w").write("<html>toolpaths</html>")
    print(json.dumps({"gcode": out, "slice_seconds": 1.0, "size_bytes": 20, "time": "1h 2m 3s",
                      "filament_g": "120.5", "layers": "240", "height_mm": "48", "html": html}, indent=1))
''')

INVENTORY = [
    {"filament_id": 8, "name": "SimpleCore ABS Sunlu", "vendor": "Sunlu", "material": "ABS", "color_hex": "000000",
     "remaining_g": 1100.0, "orca_preset": "SimpleCore ABS Sunlu",
     "spools": [{"id": 21, "remaining_g": 100.0}, {"id": 15, "remaining_g": 1000.0}]},
    {"filament_id": 9, "name": "SimpleCore ASA", "vendor": "Generic", "material": "ASA", "color_hex": "FFFFFF",
     "remaining_g": 1000.0, "orca_preset": "SimpleCore ASA", "spools": [{"id": 9, "remaining_g": 1000.0}]},
]
LANES = {"T0": {"lane": "0", "spool_id": 21, "name": "SimpleCore ABS Sunlu", "orca_preset": "SimpleCore ABS Sunlu", "color": "000000"},
         "T6": {"lane": "6", "spool_id": 9, "name": "SimpleCore ASA", "orca_preset": "SimpleCore ASA", "color": "FFFFFF"}}


class Stub(BaseHTTPRequestHandler):
    seen = []

    def log_message(self, *a):
        pass

    def do_GET(self):
        Stub.seen.append((self.command, self.path, self.headers.get("Authorization")))
        if self.path.startswith("/api/v1/"):
            if self.headers.get("Authorization") != "Bearer " + HUB_TOKEN:
                return self.reply(401, {"error": "no"})
            if self.path == "/api/v1/me":
                return self.reply(200, {"id": "orca-netdash", "name": "orca-netdash"})
            if self.path == "/api/v1/inventory":
                return self.reply(200, INVENTORY)
            kind = self.path.split("type=")[-1]
            names = {"printer": ["SimpleCore"], "print": ["SimpleCore Parts 0.2", "SimpleCore Parts 0.25", "SimpleCore DRAFT"],
                     "filament": ["SimpleCore ABS Sunlu", "SimpleCore ASA", "SimpleCore Fiberon PET-CF "]}[kind]
            return self.reply(200, [{"id": n, "name": n, "type": kind} for n in names])
        if self.path.startswith("/server/database/item"):
            return self.reply(200, {"result": {"namespace": "lane_data", "value": LANES}})
        if self.path.startswith("/printer/objects/query"):
            return self.reply(200, {"result": {"status": {"save_variables": {"variables": {"tr_active_lane": 6, "tr_lane3_spool_id": 9}},
                                                          "print_stats": {"state": "standby"}}}})
        self.reply(404, {})

    def do_POST(self):
        Stub.seen.append((self.command, self.path, None))
        self.reply(405, {})

    def reply(self, code, obj):
        data = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def script(path, text):
    with open(path, "w") as f:
        f.write(text)
    os.chmod(path, os.stat(path).st_mode | stat.S_IEXEC)


class PrintTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp()
        proj = os.path.join(self.tmp, "rCAD Projects", "Block")
        os.makedirs(proj)
        with open(os.path.join(proj, "block.json"), "w") as f:
            json.dump({"format": "cad-rust-app/workspace-1", "studios": [{"name": "Body", "doc": {}}]}, f)
        script(os.path.join(self.tmp, "rcad"), RCAD)
        script(os.path.join(self.tmp, "orca-slice"), ORCA)
        self.orca_log = os.path.join(self.tmp, "orca.log")
        self.stub = ThreadingHTTPServer(("127.0.0.1", 0), Stub)
        threading.Thread(target=self.stub.serve_forever, daemon=True).start()
        stub_url = f"http://127.0.0.1:{self.stub.server_address[1]}"
        conf = os.path.join(self.tmp, "OrcaSlicer.conf")
        with open(conf, "w") as f:
            json.dump({"app": {"filament_hub_url": stub_url, "filament_hub_token": HUB_TOKEN}}, f)
        self.env = {"RCAD_ORCA_CONF": conf, "RCAD_MOONRAKER": stub_url, "RCAD_ORCA_SLICE": os.path.join(self.tmp, "orca-slice"),
                    "STUB_ORCA_LOG": self.orca_log, "RCAD_PRINT_CONFIG": os.path.join(self.tmp, "none.json"),
                    "RCAD_FILAMENT_HUB": ""}
        self.old_env = {k: os.environ.get(k) for k in self.env}
        os.environ.update(self.env)
        rp.CACHE_DIR = os.path.join(self.tmp, "cache")
        Stub.seen = []
        projects = rp.Projects([os.path.join(self.tmp, "rCAD Projects")], os.path.join(self.tmp, "rcad"))
        r.Handler.app = r.App(os.path.join(self.tmp, "scans"), "tok", (), projects)
        self.srv = ThreadingHTTPServer(("127.0.0.1", 0), r.Handler)
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()
        self.port = self.srv.server_address[1]

    def tearDown(self):
        self.srv.shutdown()
        self.stub.shutdown()
        self.srv.server_close()
        self.stub.server_close()
        for k, v in self.old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def req(self, method, path, body=None, token="tok"):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)
        h = {"Authorization": "Bearer " + token} if token else {}
        c.request(method, path, body=json.dumps(body).encode() if body is not None else None, headers=h)
        resp = c.getresponse()
        data = resp.read()
        c.close()
        try:
            return resp.status, json.loads(data or b"{}")
        except ValueError:
            return resp.status, data.decode()

    def doc(self):
        return self.req("GET", "/api/projects")[1]["documents"][0]["id"]

    def slice(self, body):
        st, res = self.req("POST", f"/api/doc/{self.doc()}/slice", body)
        self.assertEqual(st, 200, res)
        after, evs = 0, []
        for _ in range(40):
            st, res2 = self.req("GET", f"/api/jobs/{res['job']}?after={after}&wait=5")
            evs += res2["events"]
            after = res2["next"]
            if res2["done"]:
                return res["job"], evs, res2["error"]
        self.fail("slice never finished")

    def orca_calls(self):
        with open(self.orca_log) as f:
            return [json.loads(l) for l in f if l.strip()]

    def test_status_lists_presets_spools_and_lanes_without_the_token(self):
        st, res = self.req("GET", "/api/print")
        self.assertEqual(st, 200)
        self.assertTrue(res["hub"]["ok"], res["hub"])
        self.assertEqual(res["hub"]["user"], "orca-netdash")
        self.assertNotIn(HUB_TOKEN, json.dumps(res))
        self.assertEqual([p["name"] for p in res["printers"]], ["SimpleCore"])
        procs = {p["name"]: p["netdash"] for p in res["processes"]}
        self.assertEqual(procs, {"SimpleCore Parts 0.2": True, "SimpleCore Parts 0.25": True, "SimpleCore DRAFT": False})
        self.assertIn("SimpleCore Fiberon PET-CF ", [p["name"] for p in res["filaments"]])  # its own trailing space
        lanes = res["lanes"]
        self.assertEqual(len(lanes), 9)
        self.assertEqual((lanes[0]["spool_id"], lanes[0]["remaining_g"], lanes[0]["colour"]), (21, 100.0, "000000"))
        self.assertTrue(lanes[6]["loaded"])
        self.assertEqual(lanes[3]["spool_id"], 9)  # from the save variable when lane_data has no entry
        self.assertIsNone(lanes[4]["spool_id"])
        self.assertEqual(res["moonraker"]["state"], "standby")
        self.assertEqual(len(res["inventory"]), 2)
        # nothing but reads went to the printer or the hub
        self.assertTrue(all(m == "GET" for m, _p, _a in Stub.seen))
        self.assertFalse([p for _m, p, a in Stub.seen if not p.startswith("/api/v1/") and a])  # the hub token stays with the hub

    def test_status_says_when_the_hub_refuses(self):
        with open(os.environ["RCAD_ORCA_CONF"], "w") as f:
            json.dump({"app": {"filament_hub_url": f"http://127.0.0.1:{self.stub.server_address[1]}", "filament_hub_token": "wrong"}}, f)
        res = self.req("GET", "/api/print?fresh=1")[1]
        self.assertFalse(res["hub"]["ok"])
        self.assertIn("refused", res["hub"]["error"])
        self.assertNotIn("wrong", json.dumps(res))
        self.assertTrue(res["processes"])  # netdash's own presets still show

    def test_slice_on_a_lane(self):
        sid, evs, err = self.slice({"process": "SimpleCore Parts 0.2", "filament": "SimpleCore ABS Sunlu", "lane": 0})
        self.assertIsNone(err)
        res = next(e for e in evs if e["type"] == "slice")
        self.assertEqual((res["time"], res["filament_g"], res["layers"], res["height_mm"]), ("1h 2m 3s", 120.5, 240, 48.0))
        self.assertEqual(res["spool"]["spool_id"], 21)
        self.assertFalse(res["spool"]["enough"])  # 100 g left, 120.5 g needed
        self.assertTrue(res["preview"])
        call = self.orca_calls()[-1]
        self.assertEqual(call[call.index("--lane") + 1], "1")  # T0 is orca-slice's lane 1
        self.assertIn("--html", call)
        self.assertFalse([a for a in call if "brim" in a])
        st, page = self.req("GET", f"/api/slices/{sid}/preview?t=tok", token=None)
        self.assertEqual((st, page), (200, "<html>toolpaths</html>"))
        self.assertEqual(self.req("GET", f"/api/slices/{sid}/preview", token=None)[0], 401)
        self.assertEqual(self.req("GET", "/api/slices/../../etc/preview")[0], 404)

    def test_slice_warns_about_a_lane_holding_another_filament_and_retries_the_draft_shield(self):
        _sid, evs, err = self.slice({"process": "SimpleCore Parts 0.25", "filament": "SimpleCore ABS Sunlu", "lane": 6, "support": "tree"})
        self.assertIsNone(err)
        res = next(e for e in evs if e["type"] == "slice")
        self.assertTrue(any("Draft shield" in w for w in res["warnings"]))
        self.assertTrue(any("holds SimpleCore ASA" in w for w in res["warnings"]))
        self.assertTrue(res["spool"]["enough"])
        calls = self.orca_calls()
        self.assertIn("draft_shield=disabled", calls[-1])
        self.assertEqual(calls[-1][calls[-1].index("--support") + 1], "tree")
        self.assertEqual(calls[-1][calls[-1].index("--lane") + 1], "7")

    def test_slice_without_a_lane_checks_the_fullest_spool(self):
        _sid, evs, _err = self.slice({"filament": "SimpleCore ABS Sunlu"})
        res = next(e for e in evs if e["type"] == "slice")
        self.assertEqual(res["spool"]["spool_id"], 15)
        self.assertNotIn("--lane", self.orca_calls()[-1])

    def test_bad_requests(self):
        d = self.doc()
        self.assertEqual(self.req("POST", f"/api/doc/{d}/slice", {"process": "SimpleCore DRAFT"})[0], 400)  # on the hub only
        self.assertEqual(self.req("POST", f"/api/doc/{d}/slice", {"lane": 12})[0], 400)
        self.assertEqual(self.req("POST", f"/api/doc/{d}/slice", {"support": "brim"})[0], 400)
        self.assertEqual(self.req("POST", "/api/doc/0-bm9wZQ/slice", {})[0], 404)
        self.assertEqual(self.req("GET", "/api/print", token="nope")[0], 401)


if __name__ == "__main__":
    unittest.main()
