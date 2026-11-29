"""Printing from the rCAD phone app: Jonas's filament hub, the Trad Rack lanes and orca-slice.

Part of the netdash receiver (rcad_projects.handle hands these routes over). The phone talks only
to the receiver; the receiver talks to the hub with netdash's own hub token, which it reads from
netdash's OrcaSlicer config and never sends anywhere but the hub (not to the phone, not to the log).

    GET  /api/print[?fresh=1]          presets (printer, process, filament), spools, Trad Rack lanes
    POST /api/doc/<id>/slice {"studio", "printer", "process", "filament", "lane", "support"}  → {"job"}
                                       the job's events (GET /api/jobs/<job>) end with a "slice" one
    GET  /api/slices/<slice>/preview   the toolpath preview page orca-slice wrote (--html)

Read only, on purpose: Moonraker is only asked for its lane database and save variables (never
sent G-code, never told to print, load or unload), and the hub and Spoolman only for presets and
spools. Slicing goes through orca-slice, which forces brims off; the phone can't pass other
settings. The G-code stays on netdash.

Configuration (all optional):
    ~/.config/OrcaSlicer/OrcaSlicer.conf   app.filament_hub_url, app.filament_hub_token (netdash's
                                           OrcaSlicer is signed in to the hub as orca-netdash)
    ~/.config/rcad-capture/printing.json   {"hub_url", "moonraker", "orca_conf", "orca_slice"} to
                                           override the defaults below
    RCAD_FILAMENT_HUB, RCAD_MOONRAKER, RCAD_ORCA_CONF, RCAD_ORCA_SLICE   the same, from the environment
"""
import concurrent.futures
import json
import os
import re
import secrets
import shutil
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

DEFAULT_HUB = "http://192.168.0.157:7913"
DEFAULT_MOONRAKER = "http://192.168.0.169:7125"
DEFAULT_ORCA_CONF = "~/.config/OrcaSlicer/OrcaSlicer.conf"
CONFIG = "~/.config/rcad-capture/printing.json"
DEFAULTS = {"printer": "SimpleCore", "process": "SimpleCore Parts 0.2", "filament": "SimpleCore ABS Sunlu"}
SUPPORTS = ("off", "normal", "tree")
LANES = 9  # Trad Rack lane_count on the SimpleCore
STATUS_TTL = 20
NET_TIMEOUT = 6
EXPORT_TIMEOUT = 10 * 60
SLICE_TIMEOUT = 15 * 60
KEEP_SLICES = 20


def _expand(p):
    return os.path.abspath(os.path.expanduser(p)) if p else p


def load_config():
    """Where the hub, Moonraker, the OrcaSlicer config and orca-slice are (no token in here)."""
    cfg = {}
    try:
        with open(_expand(os.environ.get("RCAD_PRINT_CONFIG") or CONFIG)) as f:
            v = json.load(f)
        if isinstance(v, dict):
            cfg = v
    except (OSError, ValueError):
        pass
    env = lambda k: os.environ.get(k) or None
    orca_slice = env("RCAD_ORCA_SLICE") or cfg.get("orca_slice") or shutil.which("orca-slice") or _expand("~/bin/orca-slice")
    return {
        "hub_url": (env("RCAD_FILAMENT_HUB") or cfg.get("hub_url") or "").rstrip("/") or None,
        "moonraker": (env("RCAD_MOONRAKER") or cfg.get("moonraker") or DEFAULT_MOONRAKER).rstrip("/"),
        "orca_conf": _expand(env("RCAD_ORCA_CONF") or cfg.get("orca_conf") or DEFAULT_ORCA_CONF),
        "orca_slice": orca_slice,
    }


def hub_login(orca_conf):
    """(hub URL, token) from netdash's OrcaSlicer config; either may be None."""
    try:
        with open(orca_conf) as f:
            app = (json.load(f) or {}).get("app") or {}
    except (OSError, ValueError, AttributeError):
        return None, None
    tok = app.get("filament_hub_token")
    url = app.get("filament_hub_url")
    return (url.rstrip("/") if isinstance(url, str) and url else None), (tok if isinstance(tok, str) and tok else None)


class Unreachable(Exception):
    pass


def _get(url, headers=None, timeout=NET_TIMEOUT):
    """GET JSON. Errors name the address only (never a header)."""
    host = urllib.parse.urlparse(url).netloc
    try:
        with urllib.request.urlopen(urllib.request.Request(url, headers=headers or {}), timeout=timeout) as r:
            return json.loads(r.read() or b"null")
    except urllib.error.HTTPError as e:
        if e.code in (401, 403):
            raise Unreachable(f"{host} refused netdash's token")
        raise Unreachable(f"{host} answered {e.code}")
    except (urllib.error.URLError, OSError) as e:
        raise Unreachable(f"can't reach {host}: {getattr(e, 'reason', e)}")
    except ValueError:
        raise Unreachable(f"{host} sent something that isn't JSON")


def _num(v):
    try:
        return float(re.sub(r"[^0-9.eE+\-]", "", str(v)) or "x")
    except ValueError:
        return None


def _colour(c):
    c = (c or "").strip().lstrip("#") if isinstance(c, str) else ""
    return c.upper()[:6] if re.fullmatch(r"[0-9A-Fa-f]{6}([0-9A-Fa-f]{2})?", c) else None


def local_presets(orca_slice):
    """Preset names orca-slice can use on netdash ({"machine": [...], "process": [...], "filament": [...]}), or None."""
    try:
        r = subprocess.run([orca_slice, "--list"], capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired):
        return None
    if r.returncode != 0:
        return None
    out, cur = {}, None
    for ln in r.stdout.splitlines():
        m = re.fullmatch(r"(\w+):", ln.strip())
        if m and not ln.startswith(" "):
            cur = out.setdefault(m.group(1), [])
        elif cur is not None and ln.startswith("  "):
            cur.append(ln[2:])  # names keep their own spaces (one has a trailing one)
    return out


class Printing:
    def __init__(self, projects):
        self.projects = projects
        self.lock = threading.Lock()
        self.cached = None  # (time, status)
        self.slices = {}  # slice id -> folder

    @property
    def dir(self):
        import rcad_projects
        return os.path.join(rcad_projects.CACHE_DIR, "slices")

    def _hub(self, cfg):
        url, tok = hub_login(cfg["orca_conf"])
        return cfg["hub_url"] or url or DEFAULT_HUB, tok

    # ---------------------------------------------------------------- what there is

    def status(self, fresh=False):
        with self.lock:
            if not fresh and self.cached and time.time() - self.cached[0] < STATUS_TTL:
                return self.cached[1]
        cfg = load_config()
        hub_url, tok = self._hub(cfg)
        hdr = {"Authorization": f"Bearer {tok}"} if tok else {}
        mr = cfg["moonraker"]
        calls = {
            "me": lambda: _get(hub_url + "/api/v1/me", hdr),
            "printer": lambda: _get(hub_url + "/api/v1/profiles?type=printer", hdr),
            "print": lambda: _get(hub_url + "/api/v1/profiles?type=print", hdr),
            "filament": lambda: _get(hub_url + "/api/v1/profiles?type=filament", hdr),
            "inventory": lambda: _get(hub_url + "/api/v1/inventory", hdr),
            "lanes": lambda: _get(mr + "/server/database/item?namespace=lane_data"),
            "vars": lambda: _get(mr + "/printer/objects/query?save_variables&print_stats"),
            "local": lambda: local_presets(cfg["orca_slice"]),
        }
        got, errs = {}, {}
        with concurrent.futures.ThreadPoolExecutor(len(calls)) as ex:
            futs = {k: ex.submit(f) for k, f in calls.items()}
            for k, f in futs.items():
                try:
                    got[k] = f.result()
                except Unreachable as e:
                    errs[k] = str(e)
                except Exception as e:  # a hub or printer answer of an unexpected shape
                    errs[k] = f"{type(e).__name__}"
        st = self._assemble(got, errs, hub_url, bool(tok), mr)
        with self.lock:
            self.cached = (time.time(), st)
        return st

    @staticmethod
    def _assemble(got, errs, hub_url, have_token, mr):
        local = got.get("local") or {}
        hub_err = None if have_token else "netdash's OrcaSlicer isn't signed in to the filament hub (no filament_hub_token)"
        hub_err = hub_err or next((errs[k] for k in ("me", "printer", "print", "filament", "inventory") if k in errs), None)

        def presets(kind, local_kind):
            here = local.get(local_kind)
            names = [p.get("name") for p in got.get(kind) or [] if isinstance(p, dict) and p.get("name")]
            if not names and here:  # hub unreachable: what netdash has (it syncs with the hub)
                names = list(here)
            out = [{"name": n, "netdash": here is None or n in here} for n in names]
            out.sort(key=lambda p: (not p["netdash"], p["name"].lower()))
            return out

        spools = {}
        filaments = []
        for f in got.get("inventory") or []:
            if not isinstance(f, dict):
                continue
            row = {"id": f.get("filament_id"), "name": f.get("name") or "", "vendor": f.get("vendor") or "",
                   "material": f.get("material") or "", "colour": _colour(f.get("color_hex")),
                   "preset": f.get("orca_preset") or None, "remaining_g": _num(f.get("remaining_g")), "spools": []}
            for s in f.get("spools") or []:
                if isinstance(s, dict) and isinstance(s.get("id"), int):
                    sp = {"id": s["id"], "remaining_g": _num(s.get("remaining_g")), "location": s.get("location"),
                          "filament": row["name"], "material": row["material"], "colour": row["colour"], "preset": row["preset"]}
                    spools[s["id"]] = sp
                    row["spools"].append(sp)
            filaments.append(row)

        lane_data = ((got.get("lanes") or {}).get("result") or {}).get("value") or {}
        status = ((got.get("vars") or {}).get("result") or {}).get("status") or {}
        svars = (status.get("save_variables") or {}).get("variables") or {}
        active = svars.get("tr_active_lane")
        lanes = []
        n = max([LANES] + [int(k[1:]) + 1 for k in lane_data if re.fullmatch(r"T\d+", k)])
        for i in range(n):
            d = lane_data.get(f"T{i}") if isinstance(lane_data.get(f"T{i}"), dict) else {}
            sid = d.get("spool_id") if isinstance(d.get("spool_id"), int) else svars.get(f"tr_lane{i}_spool_id")
            sid = sid if isinstance(sid, int) else None
            sp = spools.get(sid) or {}
            lanes.append({
                "lane": i, "tool": f"T{i}", "spool_id": sid,
                "name": d.get("name") or sp.get("filament") or None,
                "material": d.get("material") or sp.get("material") or None,
                "colour": _colour(d.get("color")) or sp.get("colour"),
                "preset": d.get("orca_preset") or sp.get("preset") or None,
                "remaining_g": sp.get("remaining_g"),
                "loaded": active == i,
            })
            if sid in spools:
                spools[sid]["lane"] = i
        state = (status.get("print_stats") or {}).get("state")
        mr_err = errs.get("lanes") or errs.get("vars")
        return {
            "hub": {"url": hub_url, "ok": hub_err is None, "user": (got.get("me") or {}).get("name"), "error": hub_err},
            "moonraker": {"url": mr, "ok": mr_err is None, "error": mr_err, "state": state},
            "netdash": {"ok": "local" in got and got["local"] is not None,
                        "error": None if got.get("local") is not None else "orca-slice isn't working on netdash"},
            "printers": presets("printer", "machine"),
            "processes": presets("print", "process"),
            "filaments": presets("filament", "filament"),
            "inventory": filaments,
            "lanes": lanes,
            "defaults": dict(DEFAULTS),
            "supports": list(SUPPORTS),
        }

    # ---------------------------------------------------------------- slicing

    def start(self, did, body):
        import rcad_projects
        path = self.projects.resolve(did)
        if not path:
            return 404, {"error": "no such document"}
        rcad = self.projects.rcad
        if not rcad:
            return 500, {"error": "rcad is not installed on this computer"}
        cfg = load_config()
        st = self.status()
        names = lambda key: {p["name"] for p in st[key] if p["netdash"]}
        opts = {}
        for key, field in (("printers", "printer"), ("processes", "process"), ("filaments", "filament")):
            v = body.get(field) or DEFAULTS[field]
            if not isinstance(v, str) or (st["netdash"]["ok"] and v not in names(key)):
                return 400, {"error": f"netdash has no {field} preset {v!r}"}
            opts[field] = v
        lane = body.get("lane")
        if lane is not None and (not isinstance(lane, int) or isinstance(lane, bool) or not 0 <= lane < len(st["lanes"])):
            return 400, {"error": "lane is a Trad Rack lane number, T0 = 0"}
        support = body.get("support")
        if support is not None and support not in SUPPORTS:
            return 400, {"error": f"support is one of {', '.join(SUPPORTS)}"}
        studio = body.get("studio") if isinstance(body.get("studio"), int) and body.get("studio") >= 0 else 0

        sid = secrets.token_hex(8)
        out = os.path.join(self.dir, sid)
        os.makedirs(out, exist_ok=True)
        self._prune()
        job = SliceJob(sid, path)
        with self.projects.lock:
            self.projects.jobs[sid] = job
            self.slices[sid] = out
        name = re.sub(r"[^A-Za-z0-9._-]", "_", os.path.splitext(os.path.basename(path))[0])[:60] or "part"
        threading.Thread(target=self._run, args=(job, rcad, cfg, path, studio, opts, lane, support, out, name, st),
                         daemon=True).start()
        return 200, {"job": sid, "slice": sid}

    def _run(self, job, rcad, cfg, path, studio, opts, lane, support, out, name, st):
        import rcad_projects
        try:
            stl = os.path.join(out, name + ".stl")
            job.add({"type": "progress", "text": "Making an STL of the parts"})
            steps = [{"tool": "open_document", "args": {"path": path}}]
            if studio:
                steps.append({"tool": "switch_part_studio", "args": {"index": studio}})
            steps.append({"tool": "export", "args": {"format": "stl", "path": stl}})
            err = self.projects._run_script(rcad, steps, os.path.dirname(path), EXPORT_TIMEOUT, stop_on_error=True)
            if job.cancelled:
                return job.finish("stopped")
            if err or not os.path.isfile(stl):
                return job.finish(f"couldn't make the STL: {err or 'rcad wrote none'}")
            job.add({"type": "progress", "text": f"Slicing with {opts['process']} and {opts['filament']}"})
            cmd = [cfg["orca_slice"], stl, "-p", opts["printer"], "-P", opts["process"], "-f", opts["filament"],
                   "--html", "-o", os.path.join(out, name + ".gcode")]
            if lane is not None:
                cmd += ["--lane", str(lane + 1)]  # orca-slice counts lanes from 1 (T0 is lane 1)
            if support:
                cmd += ["--support", support]
            notes = []
            rc, so, se = self._slice(job, cmd, out)
            if rc != 0 and not job.cancelled and "draft_shield=disabled" in se:
                # the fork's command line rejects a draft shield (the GUI slices it): once more without
                notes.append("Draft shield turned off: the slicer's command line can't slice this process with one")
                job.add({"type": "progress", "text": "Slicing again without the draft shield"})
                rc, so, se = self._slice(job, cmd + ["--set", "draft_shield=disabled"], out)
            if job.cancelled:
                return job.finish("stopped")
            if rc is None:
                return job.finish(se)
            if rc != 0:
                lines = []
                for l in se.splitlines():
                    l = l.strip().replace("orca-slice: ", "")
                    if l and l not in lines and not l.startswith(("work dir kept", "hint:", "run found error")):
                        lines.append(l)
                return job.finish("\n".join(lines[:3]) or f"orca-slice failed ({rc})")
            try:
                res = json.loads(so)
            except ValueError:
                return job.finish("orca-slice's answer wasn't understood")
            try:
                os.remove(stl)
            except OSError:
                pass
            r = self._result(job.id, res, opts, lane, support, st)
            r["warnings"] = notes + r["warnings"]
            job.add({"type": "slice", **r})
            job.finish(None)
        except Exception as e:  # never leave the phone waiting
            job.finish(f"slicing failed: {type(e).__name__}: {e}")

    @staticmethod
    def _slice(job, cmd, cwd):
        """Run orca-slice: (exit code, stdout, stderr), or (None, "", why) when it didn't run."""
        try:
            job.proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, stdin=subprocess.DEVNULL, text=True,
                                        cwd=cwd)  # the slicer leaves a log in its working folder
            so, se = job.proc.communicate(timeout=SLICE_TIMEOUT)
        except subprocess.TimeoutExpired:
            job.proc.kill()
            job.proc.communicate()
            return None, "", "the slicer took too long"
        except OSError as e:
            return None, "", f"couldn't run orca-slice: {e}"
        return job.proc.returncode, so, se

    @staticmethod
    def _result(sid, res, opts, lane, support, st):
        grams = _num(res.get("filament_g"))
        r = {"slice": sid, "printer": opts["printer"], "process": opts["process"], "filament": opts["filament"],
             "support": support, "lane": lane, "time": res.get("time"), "filament_g": grams,
             "layers": int(_num(res.get("layers")) or 0) or None, "height_mm": _num(res.get("height_mm")),
             "gcode": os.path.basename(res.get("gcode") or ""), "size_bytes": res.get("size_bytes"),
             "preview": bool(res.get("html") and os.path.isfile(res["html"])), "warnings": [], "spool": None}
        if lane is not None and lane < len(st["lanes"]):
            ln = st["lanes"][lane]
            left = ln.get("remaining_g")
            r["spool"] = {"lane": lane, "spool_id": ln.get("spool_id"), "name": ln.get("name"), "colour": ln.get("colour"),
                          "remaining_g": left, "enough": None if left is None or grams is None else left >= grams}
            if ln.get("spool_id") is None:
                r["warnings"].append(f"Lane T{lane} has no spool on record")
            if ln.get("preset") and ln["preset"] != opts["filament"]:
                r["warnings"].append(f"Lane T{lane} holds {ln.get('name') or ln['preset']} ({ln['preset']}), not {opts['filament']}")
        else:
            have = [s for f in st["inventory"] if f.get("preset") == opts["filament"] for s in f["spools"]]
            best = max(have, key=lambda s: s.get("remaining_g") or 0, default=None)
            if best:
                left = best.get("remaining_g")
                r["spool"] = {"lane": best.get("lane"), "spool_id": best["id"], "name": best.get("filament"),
                              "colour": best.get("colour"), "remaining_g": left,
                              "enough": None if left is None or grams is None else left >= grams}
        if res.get("clearance", {}).get("collisions"):
            r["warnings"].append(f"Toolhead clearance: {res['clearance']['collisions']} colliding move(s)")
        r["note"] = "Sliced on netdash only: nothing was sent to the printer."
        return r

    def preview(self, sid):
        """The preview page of a slice, or None."""
        if not re.fullmatch(r"[0-9a-f]{16}", sid or ""):
            return None
        d = os.path.join(self.dir, sid)
        try:
            pages = [n for n in os.listdir(d) if n.endswith(".html")]
        except OSError:
            return None
        return os.path.join(d, pages[0]) if pages else None

    def _prune(self):
        try:
            ds = sorted((os.path.join(self.dir, n) for n in os.listdir(self.dir)), key=os.path.getmtime)
        except OSError:
            return
        for d in ds[:-KEEP_SLICES]:
            shutil.rmtree(d, ignore_errors=True)


class SliceJob:
    """A slice in the background, polled like a chat request (/api/jobs/<id>)."""

    def __init__(self, jid, doc):
        import rcad_projects
        self._job = rcad_projects.Job(jid, doc, None, None, "slice")
        self.proc = None
        self.cancelled = False

    def __getattr__(self, k):
        return getattr(self._job, k)

    def add(self, ev):
        self._job.add(ev)

    def finish(self, error):
        self._job.finish(error)

    def since(self, after, wait):
        return self._job.since(after, wait)

    def cancel(self):
        self.cancelled = True
        if self.proc and self.proc.poll() is None:
            self.proc.terminate()


def printing(projects):
    p = getattr(projects, "_printing", None)
    if p is None:
        p = projects._printing = Printing(projects)
    return p


def handle(h, method, p, projects, body=None):
    """The printing routes (already authorised). True if handled."""
    if p == ["api", "print"] and method == "GET":
        q = urllib.parse.parse_qs(urllib.parse.urlparse(h.path).query)
        h.send_json(200, printing(projects).status(fresh="fresh" in q))
        return True
    if len(p) == 4 and p[:2] == ["api", "doc"] and p[3] == "slice" and method == "POST":
        h.send_json(*printing(projects).start(p[2], body or {}))
        return True
    if len(p) == 4 and p[:2] == ["api", "slices"] and p[3] == "preview" and method == "GET":
        page = printing(projects).preview(p[2])
        if not page:
            h.send_json(404, {"error": "no such slice"})
            return True
        gz = projects.gzipped(page) if "gzip" in (h.headers.get("Accept-Encoding") or "") else None
        if gz:
            h.send_file(gz, "text/html; charset=utf-8", encoding="gzip")
        else:
            h.send_file(page, "text/html; charset=utf-8")
        return True
    if len(p) == 4 and p[:2] == ["api", "jobs"] and p[3] == "stop" and method == "POST":
        job = projects.jobs.get(p[2])
        if isinstance(job, SliceJob):
            job.cancel()
            h.send_json(200, {"ok": True})
            return True
    return False
