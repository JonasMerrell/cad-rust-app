package org.rcad.mobile

import android.annotation.SuppressLint
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.os.Bundle
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException

/**
 * Slicing for the SimpleCore from the phone. netdash asks Jonas's filament hub for the printer,
 * process and filament presets and the spools (with its own hub token: the phone never has one),
 * and the printer's Moonraker for which spool is on which Trad Rack lane (read only). Slice runs
 * orca-slice on netdash with the chosen presets and lane; the result says how long, how many
 * grams and whether the spool has that much left, and shows the toolpaths. Nothing here sends
 * anything to the printer.
 */
class PrintActivity : Activity() {
    private lateinit var prefs: Prefs
    private lateinit var docId: String
    private var studio = 0
    private lateinit var status: TextView
    private lateinit var body: LinearLayout
    private var info: JSONObject? = null
    private var printer = ""
    private var process = ""
    private var filament = ""
    private var lane: Int? = null
    private var support: String? = null
    private var job: String? = null
    private var poll = 0
    private var result: JSONObject? = null
    private var error: String? = null
    private var progress = ""

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        prefs = Prefs(this)
        docId = intent.getStringExtra("doc") ?: run { finish(); return }
        studio = intent.getIntExtra("studio", 0)
        val name = intent.getStringExtra("name") ?: "Document"
        val back = Ui.iconButton(this, "chevronRight", Ui.BAR_TEXT, desc = "Back") { finish() }.apply { rotation = 180f }
        val titles = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(Ui.text(context, "Print on the SimpleCore", 16f, Ui.BAR_TEXT, bold = true))
            addView(Ui.text(context, listOfNotNull(name, intent.getStringExtra("studioName")).joinToString(" · "), 12f, Ui.BAR_DIM).apply {
                isSingleLine = true; ellipsize = android.text.TextUtils.TruncateAt.END
            })
            layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
        }
        val bar = Ui.topBar(this, back, titles, Ui.iconButton(this, "history", Ui.BAR_TEXT, desc = "Refresh") { load(fresh = true) })
            .apply { layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, Ui.dp(context, 52)) }
        status = Ui.text(this, "", 12.5f, Ui.MUTED).apply { setPadding(Ui.dp(context, 14), Ui.dp(context, 8), Ui.dp(context, 14), Ui.dp(context, 4)) }
        body = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Ui.SHEET)
            setPadding(0, 0, 0, Ui.dp(context, 24))
        }
        setContentView(Ui.screen(this, LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(bar)
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                setBackgroundColor(Ui.SCENE)
                addView(status)
                addView(ScrollView(context).apply { setBackgroundColor(Ui.SHEET); isFillViewport = true; addView(body) },
                    LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
            }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
        }))
        load(fresh = false)
    }

    override fun onDestroy() {
        poll++
        super.onDestroy()
    }

    private fun note(t: String, err: Boolean = false) {
        status.text = t
        status.setTextColor(if (err) Ui.ERR else Ui.MUTED)
        status.visibility = if (t.isEmpty()) View.GONE else View.VISIBLE
    }

    private fun toast(msg: String) = Toast.makeText(this, msg, Toast.LENGTH_LONG).show()

    private fun background(work: (Api) -> Unit, failed: (String) -> Unit = { note(it, err = true) }) {
        Thread {
            try {
                work(Api.connect(prefs))
            } catch (e: IOException) {
                runOnUiThread { failed(if (e is ApiException && e.code == 404) "netdash's rCAD service is too old for printing: update it" else e.message ?: "Can't reach netdash") }
            }
        }.start()
    }

    // ---------------------------------------------------------------- what netdash has

    private fun load(fresh: Boolean) {
        note("Asking netdash for the presets, spools and lanes…")
        background({ api ->
            val r = api.get("/api/print" + if (fresh) "?fresh=1" else "", readMs = 60000)
            runOnUiThread {
                info = r
                pickDefaults(r)
                val probs = listOf("hub" to "Filament hub", "moonraker" to "Printer", "netdash" to "orca-slice")
                    .mapNotNull { (k, label) -> r.optJSONObject(k)?.takeIf { !it.optBoolean("ok") }?.let { "$label: ${it.optString("error")}" } }
                note(probs.joinToString("\n"), err = probs.isNotEmpty())
                show()
            }
        })
    }

    private fun objs(a: JSONArray?): List<JSONObject> = (0 until (a?.length() ?: 0)).mapNotNull { a!!.optJSONObject(it) }
    private fun JSONObject.str(k: String): String? = optString(k).takeIf { has(k) && !isNull(k) && it.isNotEmpty() }
    private fun usable(key: String): List<String> = objs(info?.optJSONArray(key)).filter { it.optBoolean("netdash") }.map { it.optString("name") }
    private fun lanes() = objs(info?.optJSONArray("lanes"))

    /** First visit: the last choices, else the loaded lane and its filament, else netdash's defaults. */
    private fun pickDefaults(r: JSONObject) {
        val d = r.optJSONObject("defaults") ?: JSONObject()
        fun choose(cur: String, saved: String, key: String, def: String): String {
            val ok = usable(key)
            return listOf(cur, saved, d.optString(def)).firstOrNull { it.isNotEmpty() && (ok.isEmpty() || it in ok) } ?: ok.firstOrNull() ?: d.optString(def)
        }
        printer = choose(printer, "", "printers", "printer")
        process = choose(process, prefs.printProcess, "processes", "process")
        if (support == null) support = prefs.printSupport.takeIf { it.isNotEmpty() }
        if (lane == null && filament.isEmpty()) {
            val ls = lanes()
            val loaded = ls.firstOrNull { it.optBoolean("loaded") && it.str("preset") != null }
            val saved = prefs.printLane.takeIf { it >= 0 }?.let { s -> ls.firstOrNull { it.optInt("lane") == s && it.str("preset") != null } }
            val l = saved ?: loaded
            if (l != null) {
                lane = l.optInt("lane")
                filament = l.optString("preset")
            }
        }
        filament = choose(filament, "", "filaments", "filament")
    }

    // ---------------------------------------------------------------- the screen

    private fun show() {
        body.removeAllViews()
        val r = info ?: return
        val mr = r.optJSONObject("moonraker")
        val state = mr?.str("state")
        body.addView(Ui.sectionRow(this, "printer", "Presets", Ui.text(this, r.optJSONObject("hub")?.str("user")?.let { "hub: $it" } ?: "", 12f, Ui.FAINT))
            .apply { (layoutParams as LinearLayout.LayoutParams).topMargin = 0 })
        body.addView(field("Printer", printer) { pick("Printer", "printers", printer) { printer = it } })
        body.addView(field("Process", process) { pick("Process", "processes", process) { process = it; prefs.printProcess = it } })
        body.addView(field("Filament", filament) { pick("Filament", "filaments", filament) { filament = it } })
        body.addView(supportRow())

        body.addView(Ui.sectionRow(this, "camTools", "Trad Rack lanes", Ui.text(this, listOfNotNull("read only", state).joinToString(" · "), 12f, Ui.FAINT)))
        if (mr?.optBoolean("ok") == false) body.addView(pad(Ui.text(this, "The printer didn't answer: ${mr.optString("error")}", 13f, Ui.ERR)))
        lanes().forEach { body.addView(laneRow(it)) }

        body.addView(Ui.sectionRow(this, "play", "Slice"))
        body.addView(sliceBox())

        val inv = objs(r.optJSONArray("inventory"))
        body.addView(Ui.sectionRow(this, "folder", "Spools", Ui.text(this, "${inv.sumOf { objs(it.optJSONArray("spools")).size }}", 12.5f, Ui.MUTED)))
        if (inv.isEmpty()) body.addView(pad(Ui.text(this, if (r.optJSONObject("hub")?.optBoolean("ok") == false) "The filament hub didn't answer." else "The hub lists no spools.", 13f, Ui.MUTED)))
        inv.sortedByDescending { it.optDouble("remaining_g", 0.0) }.forEach { body.addView(spoolRow(it)) }
    }

    private fun pad(v: View) = LinearLayout(this).apply {
        setPadding(Ui.dp(context, 14), Ui.dp(context, 8), Ui.dp(context, 14), Ui.dp(context, 8))
        addView(v, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
    }

    private fun field(label: String, value: String, onTap: () -> Unit): View = LinearLayout(this).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        setPadding(Ui.dp(context, 14), Ui.dp(context, 6), Ui.dp(context, 14), Ui.dp(context, 6))
        addView(Ui.text(context, label, 14f, Ui.MUTED), LinearLayout.LayoutParams(Ui.dp(context, 76), ViewGroup.LayoutParams.WRAP_CONTENT))
        addView(Ui.combo(context, value.ifEmpty { "—" }) { onTap() }, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
    }

    private fun pick(title: String, key: String, cur: String, set: (String) -> Unit) {
        val all = objs(info?.optJSONArray(key))
        if (all.isEmpty()) return toast("netdash has no ${title.lowercase()} presets")
        val labels = all.map { p ->
            val n = p.optString("name")
            (if (n == cur) "✓ " else "") + n.trim() + if (p.optBoolean("netdash")) "" else "  (on the hub, not on netdash yet)"
        }.toTypedArray()
        AlertDialog.Builder(this).setTitle(title).setItems(labels) { _, i ->
            val p = all[i]
            if (!p.optBoolean("netdash")) {
                toast("${p.optString("name").trim()} is on the hub but netdash's OrcaSlicer hasn't synced it yet")
            } else {
                set(p.optString("name"))
                result = null
                show()
            }
        }.setNegativeButton("Cancel", null).show()
    }

    private fun supportRow(): View {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(Ui.dp(context, 14), Ui.dp(context, 6), Ui.dp(context, 14), Ui.dp(context, 10))
            addView(Ui.text(context, "Supports", 14f, Ui.MUTED), LinearLayout.LayoutParams(Ui.dp(context, 76), ViewGroup.LayoutParams.WRAP_CONTENT))
        }
        val chips = LinearLayout(this).apply { orientation = LinearLayout.HORIZONTAL }
        listOf(null to "Preset", "off" to "Off", "normal" to "Normal", "tree" to "Tree").forEach { (v, label) ->
            val on = support == v
            chips.addView(Ui.text(this, label, 13.5f, if (on) Ui.ACCENT else Ui.TEXT, bold = on).apply {
                gravity = Gravity.CENTER
                setPadding(Ui.dp(context, 10), 0, Ui.dp(context, 10), 0)
                background = Ui.pressable(Ui.rounded(if (on) Ui.ACCENT_SOFT else Ui.SHEET, Ui.dp(context, 14).toFloat(), if (on) Ui.ACCENT else Ui.LINE, Ui.dp(context, 1)))
                isClickable = true
                setOnClickListener { support = v; prefs.printSupport = v ?: ""; result = null; show() }
            }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, Ui.dp(this, 32)).apply { marginEnd = Ui.dp(this@PrintActivity, 6) })
        }
        row.addView(android.widget.HorizontalScrollView(this).apply { isHorizontalScrollBarEnabled = false; addView(chips) },
            LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        return row
    }

    private fun swatch(hex: String?, size: Int = 22): View = View(this).apply {
        val c = hex?.let { try { (0xFF000000 or it.take(6).toLong(16)).toInt() } catch (e: NumberFormatException) { null } }
        background = Ui.rounded(c ?: 0xFFF2F2F2.toInt(), Ui.dp(context, size / 2).toFloat(), if (c == null) Ui.FAINT else 0x33000000, Ui.dp(context, 1))
        layoutParams = LinearLayout.LayoutParams(Ui.dp(context, size), Ui.dp(context, size)).apply { marginEnd = Ui.dp(context, 12) }
    }

    private fun grams(g: Double) = if (g >= 100) "%.0f g".format(g) else "%.1f g".format(g)

    private fun laneRow(l: JSONObject): View {
        val i = l.optInt("lane")
        val empty = l.str("spool_id") == null && l.str("name") == null
        val selected = lane == i
        val sub = buildList {
            l.str("material")?.let { add(it) }
            if (l.has("remaining_g") && !l.isNull("remaining_g")) add("${grams(l.optDouble("remaining_g"))} left")
            l.str("spool_id")?.let { add("spool #$it") }
            if (l.optBoolean("loaded")) add("in the toolhead")
        }.joinToString(" · ")
        val texts = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(Ui.text(context, "${l.optString("tool")}  " + (l.str("name") ?: "empty"), 15f, if (empty) Ui.FAINT else Ui.TEXT, bold = selected))
            if (sub.isNotEmpty()) addView(Ui.text(context, sub, 12.5f, if (l.optDouble("remaining_g", 1.0) <= 0.0) Ui.ERR else Ui.MUTED))
        }
        return LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(Ui.dp(context, 14), Ui.dp(context, 9), Ui.dp(context, 14), Ui.dp(context, 9))
            background = Ui.pressable(if (selected) Ui.rounded(Ui.ACCENT_SOFT, 0f) else null)
            addView(swatch(l.str("colour")))
            addView(texts, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
            if (selected) addView(Ui.text(context, "✓", 18f, Ui.ACCENT, bold = true))
            isClickable = true
            setOnClickListener {
                if (selected) {
                    lane = null
                } else {
                    lane = i
                    val pre = l.str("preset")
                    if (pre != null && pre in usable("filaments")) filament = pre
                    else if (pre != null) toast("netdash has no filament preset $pre: pick one")
                }
                prefs.printLane = lane ?: -1
                result = null
                show()
            }
        }
    }

    private fun spoolRow(f: JSONObject): View {
        val spools = objs(f.optJSONArray("spools"))
        val sub = spools.joinToString(" · ") { s ->
            "#${s.optInt("id")} " + (if (s.isNull("remaining_g")) "?" else grams(s.optDouble("remaining_g"))) +
                (s.str("lane")?.let { " on T$it" } ?: "")
        }
        return LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(Ui.dp(context, 14), Ui.dp(context, 8), Ui.dp(context, 14), Ui.dp(context, 8))
            addView(swatch(f.str("colour"), 18))
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                addView(Ui.text(context, f.optString("name"), 14.5f))
                addView(Ui.text(context, listOfNotNull(f.str("vendor"), f.str("material")).joinToString(" ") + if (sub.isNotEmpty()) " · $sub" else "", 12.5f, Ui.MUTED))
            }, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
            if (!f.isNull("remaining_g")) addView(Ui.text(context, grams(f.optDouble("remaining_g")), 13.5f, Ui.TEXT, bold = true))
        }
    }

    private fun sliceBox(): View {
        val box = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(Ui.dp(context, 14), Ui.dp(context, 10), Ui.dp(context, 14), Ui.dp(context, 12))
        }
        val what = listOfNotNull(process.ifEmpty { null }, filament.trim().ifEmpty { null }, lane?.let { "lane T$it" } ?: "T0 (no lane picked)").joinToString(" · ")
        box.addView(Ui.text(this, what, 13f, Ui.MUTED))
        if (job != null) {
            box.addView(Ui.text(this, progress.ifEmpty { "Slicing on netdash…" }, 14f).apply { setPadding(0, Ui.dp(context, 8), 0, Ui.dp(context, 4)) })
            box.addView(ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
                isIndeterminate = true
                indeterminateTintList = android.content.res.ColorStateList.valueOf(Ui.ACCENT)
            }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, Ui.dp(this, 6)))
            box.addView(Ui.outlineButton(this, "Stop") { stopSlice() }.apply { layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = Ui.dp(context, 10) } })
        } else {
            box.addView(Ui.accentButton(this, "Slice on netdash") { slice() }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, Ui.dp(this, 44)).apply { topMargin = Ui.dp(this@PrintActivity, 8) })
            box.addView(Ui.text(this, "Only slices: nothing is sent to the printer. Brims are always off.", 12f, Ui.FAINT).apply { setPadding(0, Ui.dp(context, 6), 0, 0) })
        }
        error?.let { box.addView(Ui.text(this, it, 13.5f, Ui.ERR).apply { setPadding(0, Ui.dp(context, 10), 0, 0); setTextIsSelectable(true) }) }
        result?.let { box.addView(resultCard(it)) }
        return box
    }

    private fun resultCard(r: JSONObject): View {
        val card = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            background = Ui.rounded(Ui.SECTION, Ui.dp(context, 8).toFloat(), Ui.LINE, Ui.dp(context, 1))
            setPadding(Ui.dp(context, 14), Ui.dp(context, 12), Ui.dp(context, 14), Ui.dp(context, 12))
            layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = Ui.dp(context, 12) }
        }
        card.addView(Ui.text(this, r.str("time") ?: "?", 26f, Ui.TEXT, bold = true))
        val g = if (r.isNull("filament_g")) null else r.optDouble("filament_g")
        card.addView(Ui.text(this, listOfNotNull(g?.let { grams(it) }, r.str("layers")?.let { "$it layers" },
            r.str("height_mm")?.let { "${it} mm tall" }).joinToString(" · "), 14.5f))
        r.optJSONObject("spool")?.let { s ->
            val left = if (s.isNull("remaining_g")) null else s.optDouble("remaining_g")
            val who = listOfNotNull(s.str("lane")?.let { "T$it" }, s.str("spool_id")?.let { "spool #$it" }, s.str("name")).joinToString(" · ")
            val (text, colour) = when {
                left == null || g == null -> "$who: how much is left isn't known" to Ui.MUTED
                s.optBoolean("enough") -> "$who has ${grams(left)} left: enough (${grams(left - g)} to spare)" to 0xFF2E7D32.toInt()
                else -> "$who has only ${grams(left)} left: not enough for ${grams(g)}" to Ui.ERR
            }
            card.addView(Ui.row(this, swatch(s.str("colour"), 14), Ui.text(this, text, 13.5f, colour, bold = true).apply {
                layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f)
            }).apply { setPadding(0, Ui.dp(context, 8), 0, 0) })
        } ?: card.addView(Ui.text(this, "No spool of ${r.optString("filament").trim()} on record to check against.", 13f, Ui.MUTED).apply { setPadding(0, Ui.dp(context, 8), 0, 0) })
        val warns = r.optJSONArray("warnings")
        for (i in 0 until (warns?.length() ?: 0)) card.addView(Ui.text(this, "⚠ " + warns!!.optString(i), 13f, Ui.ORANGE).apply { setPadding(0, Ui.dp(context, 6), 0, 0) })
        card.addView(Ui.text(this, listOfNotNull(r.str("gcode"), r.str("size_bytes")?.toLongOrNull()?.let { "%.1f MB".format(it / 1e6) }, "on netdash").joinToString(" · ") + "\n" +
            r.optString("note", "Nothing was sent to the printer."), 12f, Ui.FAINT).apply { setPadding(0, Ui.dp(context, 8), 0, 0) })
        if (r.optBoolean("preview")) {
            card.addView(Ui.outlineButton(this, "Show the toolpaths") { preview(r.optString("slice")) }.apply {
                layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = Ui.dp(context, 10) }
            })
        }
        return card
    }

    // ---------------------------------------------------------------- slicing

    private fun slice() {
        if (job != null) return
        val req = JSONObject().put("studio", studio).put("printer", printer).put("process", process).put("filament", filament)
        lane?.let { req.put("lane", it) }
        support?.let { req.put("support", it) }
        error = null
        result = null
        progress = "Starting…"
        job = ""
        show()
        val mine = ++poll
        background({ api ->
            val jid = api.post("/api/doc/${Api.enc(docId)}/slice", req, readMs = 60000).getString("job")
            runOnUiThread { if (mine == poll) job = jid }
            var after = 0
            while (mine == poll) {
                val r = api.get("/api/jobs/${Api.enc(jid)}?after=$after", readMs = 40000)
                after = r.optInt("next", after)
                val evs = objs(r.optJSONArray("events"))
                runOnUiThread {
                    if (mine != poll) return@runOnUiThread
                    evs.forEach { e ->
                        when (e.optString("type")) {
                            "progress" -> progress = e.optString("text")
                            "slice" -> result = e
                        }
                    }
                    if (r.optBoolean("done")) {
                        job = null
                        error = r.str("error")?.let { if (it == "stopped") "Stopped." else "The slice failed: $it" }
                    }
                    show()
                }
                if (r.optBoolean("done")) break
            }
        }, failed = { msg -> if (mine == poll) { job = null; error = msg; show() } })
    }

    private fun stopSlice() {
        val jid = job?.takeIf { it.isNotEmpty() } ?: return
        background({ api -> api.post("/api/jobs/${Api.enc(jid)}/stop", JSONObject()) })
    }

    private fun preview(slice: String) {
        background({ api ->
            val url = "${api.base}/api/slices/${Api.enc(slice)}/preview?t=${Api.enc(api.token)}"
            runOnUiThread { startActivity(Intent(this, SlicePreviewActivity::class.java).putExtra("url", url).putExtra("title", result?.str("time") ?: "Toolpaths")) }
        })
    }
}

/** The toolpath preview orca-slice wrote (the OrcaSlicer fork's G-code page: layers, moves, colours). */
class SlicePreviewActivity : Activity() {
    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val url = intent.getStringExtra("url") ?: run { finish(); return }
        val back = Ui.iconButton(this, "chevronRight", Ui.BAR_TEXT, desc = "Back") { finish() }.apply { rotation = 180f }
        val title = Ui.text(this, "Toolpaths · ${intent.getStringExtra("title") ?: ""}", 16f, Ui.BAR_TEXT, bold = true)
            .apply { layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f) }
        val bar = Ui.topBar(this, back, title).apply { layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, Ui.dp(context, 52)) }
        val web = WebView(this).apply {
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            setBackgroundColor(Ui.SCENE)
            webViewClient = WebViewClient()
            loadUrl(url)
        }
        setContentView(Ui.screen(this, LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(bar)
            addView(web, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
        }))
    }
}
