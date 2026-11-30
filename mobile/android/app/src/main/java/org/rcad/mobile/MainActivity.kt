package org.rcad.mobile

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.os.Bundle
import android.text.InputType
import android.view.View
import android.view.ViewGroup
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import org.json.JSONObject
import java.io.IOException

/** The documents on netdash: tap one to view it and chat with Claude about it. */
class MainActivity : Activity() {
    private lateinit var prefs: Prefs
    private lateinit var list: LinearLayout
    private lateinit var status: TextView
    private lateinit var search: EditText
    private lateinit var header: TextView
    private var listing = RListing(emptyList())
    private var top = RDir("", "")
    private var openDirs: MutableSet<String> = mutableSetOf()
    /** A file being fetched to open it (one at a time). */
    private var fetching: String? = null
    private var loading = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        prefs = Prefs(this)
        openDirs = prefs.openDirs.toMutableSet()
        val logo = android.widget.ImageView(this).apply {
            setImageResource(R.drawable.ic_launcher)
            layoutParams = LinearLayout.LayoutParams(Ui.dp(context, 30), Ui.dp(context, 30)).apply { marginStart = Ui.dp(context, 4); marginEnd = Ui.dp(context, 10) }
        }
        val title = Ui.text(this, "rCAD", 19f, Ui.BAR_TEXT, bold = true).apply { layoutParams = LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f) }
        val bar = Ui.topBar(
            this, logo, title,
            Ui.iconButton(this, "branch", Ui.BAR_TEXT, desc = "GitHub") { startActivity(Intent(this, GitHubActivity::class.java)) },
            Ui.accentButton(this, "New project") { newProjectDialog() },
            Ui.iconButton(this, "more", Ui.BAR_TEXT, desc = "More") { v -> moreMenu(v) },
        ).apply { layoutParams = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, Ui.dp(context, 52)) }
        status = Ui.text(this, "", 12.5f, Ui.MUTED).apply { setPadding(Ui.dp(context, 14), Ui.dp(context, 8), Ui.dp(context, 14), Ui.dp(context, 4)) }
        search = EditText(this).apply {
            hint = "Search documents and files"
            setSingleLine()
            textSize = 14f
            setTextColor(Ui.TEXT)
            setHintTextColor(Ui.FAINT)
            background = Ui.rounded(Ui.SHEET, Ui.dp(context, 4).toFloat(), Ui.LINE, Ui.dp(context, 1))
            setCompoundDrawablesRelative(Icon(context, "search", Ui.FAINT, 18), null, null, null)
            compoundDrawablePadding = Ui.dp(context, 8)
            setPadding(Ui.dp(context, 10), Ui.dp(context, 9), Ui.dp(context, 10), Ui.dp(context, 9))
            addTextChangedListener(object : android.text.TextWatcher {
                override fun afterTextChanged(s: android.text.Editable?) = show()
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            })
        }
        val searchWrap = LinearLayout(this).apply {
            setBackgroundColor(Ui.SHEET)
            setPadding(Ui.dp(context, 12), Ui.dp(context, 10), Ui.dp(context, 12), Ui.dp(context, 10))
            addView(search, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        }
        header = Ui.text(this, "", 12.5f, Ui.MUTED)
        list = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Ui.SHEET)
        }
        val body = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(Ui.SHEET)
            setPadding(0, 0, 0, Ui.dp(context, 24))
            addView(Ui.sectionRow(context, "folder", "Documents", header).apply {
                (layoutParams as LinearLayout.LayoutParams).topMargin = 0
            })
            addView(searchWrap)
            addView(Ui.divider(context))
            addView(list)
        }
        val scroll = ScrollView(this).apply {
            setBackgroundColor(Ui.SHEET)
            isFillViewport = true
            addView(body)
        }
        setContentView(Ui.screen(this, LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(bar)
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                setBackgroundColor(Ui.SCENE)
                addView(status)
                addView(scroll, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
            }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
        }))
        handlePairing(intent)
    }

    private fun moreMenu(anchor: View) {
        val m = android.widget.PopupMenu(this, anchor)
        m.menu.add(0, 1, 0, "Refresh")
        m.menu.add(0, 3, 1, "Projects on GitHub…")
        m.menu.add(0, 2, 2, "Settings")
        m.setOnMenuItemClickListener {
            when (it.itemId) {
                1 -> refresh()
                3 -> startActivity(Intent(this, GitHubActivity::class.java))
                else -> settingsDialog()
            }
            true
        }
        m.show()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handlePairing(intent)
    }

    override fun onResume() {
        super.onResume()
        refresh()
    }

    private fun handlePairing(intent: Intent?) {
        val uri = intent?.data ?: return
        if (uri.scheme != "rcad" || uri.host != "pair") return
        val urls = uri.getQueryParameter("url").orEmpty()
        val token = uri.getQueryParameter("token").orEmpty()
        if (urls.isBlank() || token.isBlank()) {
            toast("That pairing link is missing the address or token")
            return
        }
        prefs.urls = urls.split(',').map { it.trim() }
        prefs.token = token
        prefs.lastGoodUrl = ""
        toast("Paired with ${prefs.urls.first()}")
        refresh()
    }

    private fun refresh() {
        if (loading) return
        if (!prefs.paired) {
            status.visibility = View.VISIBLE
            status.text = "Not paired. On the phone, open the pairing link from netdash (rcad_capture_receiver.py pair-url) and tap Open in rCAD, or fill in Settings."
            return
        }
        loading = true
        status.text = "Loading from netdash…"
        status.visibility = View.VISIBLE
        Thread {
            try {
                val api = Api.connect(prefs)
                val res = api.get("/api/projects")
                val out = Listing.parse(res)
                val notes = mutableListOf<String>()
                if (!res.optBoolean("rcad", true)) notes += "rcad isn't installed on netdash, so models can't be shown"
                if (!res.optBoolean("claude", true)) notes += "Claude Code isn't on netdash's PATH, so chats won't work"
                runOnUiThread {
                    listing = out
                    top = Listing.tree(out)
                    header.text = "${out.documents.size} on ${api.base.removePrefix("http://").removePrefix("https://")}"
                    status.text = notes.joinToString(". ")
                    status.visibility = if (notes.isEmpty()) View.GONE else View.VISIBLE
                    show()
                }
            } catch (e: IOException) {
                runOnUiThread {
                    status.visibility = View.VISIBLE
                    status.text = e.message ?: "Can't reach netdash"
                }
            } finally {
                runOnUiThread { loading = false }
            }
        }.start()
    }

    private fun show() {
        list.removeAllViews()
        val q = search.text.toString().trim()
        val docs = listing.documents
        if (docs.isEmpty() && listing.projects.isEmpty() && prefs.paired && !loading) {
            list.addView(Ui.text(this, "No rCAD documents in netdash's project folders yet. Tap New project to start one, open one from GitHub (the branch button), or save a document into rCAD Projects on netdash.", 14f, Ui.MUTED)
                .apply { setPadding(Ui.dp(context, 14), Ui.dp(context, 14), Ui.dp(context, 14), 0) })
            return
        }
        if (q.isNotEmpty()) {
            // a search: every matching document and file, with where it is
            val hits = Listing.search(listing, q)
            if (hits.isEmpty()) list.addView(Ui.text(this, "Nothing matches.", 14f, Ui.MUTED).apply { setPadding(Ui.dp(context, 14), Ui.dp(context, 14), 0, 0) })
            for (h in hits) list.addView(when (h) {
                is Hit.Doc -> docRow(h.doc, 0, withPlace = true)
                is Hit.File -> fileRow(h.file, 0, h.place)
            })
            return
        }
        // the newest few first, then every folder and project
        if (docs.size > 6) {
            list.addView(subHeader("Recent"))
            for (d in Listing.recent(listing, 4)) list.addView(docRow(d, 0, withPlace = true))
            list.addView(subHeader(if (listing.folders != null) "Folders and projects" else "Projects"))
        }
        showDir(top, 0)
    }

    private fun subHeader(t: String) = Ui.text(this, t.uppercase(), 11.5f, Ui.MUTED, bold = true).apply {
        letterSpacing = 0.06f
        setPadding(Ui.dp(context, 14), Ui.dp(context, 14), Ui.dp(context, 14), Ui.dp(context, 4))
    }

    private fun showDir(dir: RDir, depth: Int) {
        for (d in dir.sortedDirs()) {
            val open = d.path in openDirs
            list.addView(dirRow(d, depth, open))
            if (open) showDir(d, depth + 1)
        }
        for (doc in dir.sortedDocs()) list.addView(docRow(doc, depth, withPlace = false))
        for (f in dir.sortedFiles()) list.addView(fileRow(f, depth, null))
    }

    private fun indent(depth: Int) = Ui.dp(this, 14 + 18 * depth.coerceAtMost(6))

    /** A row with an icon, a title and a line under it; [right] at the end. */
    private fun row(depth: Int, icon: String, iconColor: Int, title: String, sub: String, subColor: Int = Ui.MUTED, titleColor: Int = Ui.TEXT,
                    right: View? = null, onLong: (() -> Unit)? = null, onClick: () -> Unit): View {
        val texts = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(Ui.text(context, title, 15.5f, titleColor, bold = titleColor == Ui.TEXT).apply { isSingleLine = true; ellipsize = android.text.TextUtils.TruncateAt.END })
            if (sub.isNotEmpty()) addView(Ui.text(context, sub, 12.5f, subColor).apply { isSingleLine = true; ellipsize = android.text.TextUtils.TruncateAt.END })
        }
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = android.view.Gravity.CENTER_VERTICAL
            background = Ui.pressable(null)
            setPadding(indent(depth), Ui.dp(context, 10), Ui.dp(context, 10), Ui.dp(context, 10))
            addView(android.widget.ImageView(context).apply { setImageDrawable(Icon(context, icon, iconColor, 22)) },
                LinearLayout.LayoutParams(Ui.dp(context, 22), Ui.dp(context, 22)).apply { marginEnd = Ui.dp(context, 12) })
            addView(texts, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
            if (right != null) addView(right)
            isClickable = true
            setOnClickListener { onClick() }
            if (onLong != null) setOnLongClickListener { onLong(); true }
        }
        return LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(row)
            addView(Ui.divider(context).apply { (layoutParams as LinearLayout.LayoutParams).marginStart = indent(depth) + Ui.dp(context, 34) })
        }
    }

    private fun chevron(open: Boolean) = android.widget.ImageView(this).apply {
        setImageDrawable(Icon(context, if (open) "chevronDown" else "chevronRight", Ui.FAINT, 18))
    }

    /** A folder of projects or a project: tap to open or close it; a project's own document opens from its row. */
    private fun dirRow(d: RDir, depth: Int, open: Boolean): View {
        val n = d.count()
        val sub = if (d.project) {
            listOfNotNull("$n file${if (n == 1) "" else "s"}", "git".takeIf { d.git }).joinToString(" · ")
        } else {
            val items = d.dirs.size + d.docs.size
            "$items item${if (items == 1) "" else "s"}"
        }
        val main = d.mainDoc()
        val right = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = android.view.Gravity.CENTER_VERTICAL
            if (main != null) addView(Ui.outlineButton(context, "Open") { open(main.id, main.name, main.place) }.apply { minHeight = Ui.dp(context, 32) },
                LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, Ui.dp(context, 32)).apply { marginEnd = Ui.dp(context, 6) })
            addView(chevron(open))
        }
        return row(depth, if (d.project) "project" else "folder", if (d.project) Ui.ACCENT else Ui.MUTED, d.name, sub, right = right,
            onLong = if (!d.project && !d.inProject && listing.folders != null) ({ newProjectDialog(d.path) }) else null) {
            if (open) openDirs.removeAll { it == d.path || it.startsWith(d.path + "/") } else openDirs.add(d.path)
            prefs.openDirs = openDirs
            show()
        }
    }

    private fun docRow(d: RDoc, depth: Int, withPlace: Boolean): View {
        val sub = buildList {
            if (withPlace && d.place.isNotEmpty()) add(d.place)
            add(Ui.ago(d.modified))
            if (d.chats > 0) add("${d.chats} chat${if (d.chats == 1) "" else "s"}")
            if (d.remote != null) add("GitHub ${d.remote}") else if (d.git && withPlace) add("git")
            if (d.busy) add("Claude is working")
        }.filter { it.isNotEmpty() }.joinToString(" · ")
        return row(depth, "partStudio", Ui.ACCENT, d.name, sub, if (d.busy) Ui.ACCENT else Ui.MUTED) { open(d.id, d.name, d.place) }
    }

    /** Another file of a project (a drawing, an export, a STEP): tap to fetch it and open it in an app for it. */
    private fun fileRow(f: RFile, depth: Int, place: String?): View {
        val sub = listOfNotNull(place?.takeIf { it.isNotEmpty() }, Ui.ago(f.modified).takeIf { it.isNotEmpty() }, Listing.size(f.size)).joinToString(" · ")
        val key = f.projectId + "/" + f.path
        val right = if (fetching == key) android.widget.ProgressBar(this).apply { isIndeterminate = true; layoutParams = LinearLayout.LayoutParams(Ui.dp(context, 22), Ui.dp(context, 22)) } else null
        return row(depth, "file", Ui.FAINT, f.name, sub, titleColor = Ui.MUTED, right = right) { openFile(f) }
    }

    private fun openFile(f: RFile) {
        if (fetching != null) return
        val key = f.projectId + "/" + f.path
        fetching = key
        show()
        Thread {
            try {
                val api = Api.connect(prefs)
                // kept by project and path, so two projects' "drawing.pdf" don't overwrite each other
                val dir = java.io.File(cacheDir, "files/" + f.projectId.replace(Regex("[^A-Za-z0-9_-]"), "_") + "/" + f.path.substringBeforeLast('/', ""))
                val dest = java.io.File(dir, f.name)
                api.download(Listing.fileUrlPath(f.projectId, f.path), dest)
                runOnUiThread { viewFile(dest) }
            } catch (e: IOException) {
                runOnUiThread { toast(e.message ?: "Couldn't fetch ${f.name}") }
            } finally {
                runOnUiThread { fetching = null; show() }
            }
        }.start()
    }

    private fun viewFile(file: java.io.File) {
        val uri = androidx.core.content.FileProvider.getUriForFile(this, "$packageName.files", file)
        val type = Listing.mimeType(file.name)
        val view = Intent(Intent.ACTION_VIEW).setDataAndType(uri, type).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        try {
            startActivity(view)
        } catch (e: android.content.ActivityNotFoundException) {
            // nothing on the phone opens it (a STEP file, say): offer to send it somewhere instead
            val send = Intent(Intent.ACTION_SEND).setType(type).putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            try {
                startActivity(Intent.createChooser(send, "No app here opens ${file.name}. Send it to…"))
            } catch (e2: android.content.ActivityNotFoundException) {
                toast("No app on this phone opens ${file.name}")
            }
        }
    }

    private fun open(id: String, name: String, place: String = "") {
        startActivity(Intent(this, DocActivity::class.java).putExtra("doc", id).putExtra("name", name).putExtra("place", place))
    }

    private fun field(hint: String, value: String = "", type: Int = InputType.TYPE_CLASS_TEXT) = EditText(this).apply {
        this.hint = hint
        setText(value)
        inputType = type
    }

    /** A new project, kept in [inFolder] ("" at the top) or a folder picked here when netdash has folders. */
    private fun newProjectDialog(inFolder: String = "") {
        val name = field("Project name, e.g. hex tray")
        val folders = listing.folders
        var folder = inFolder
        val views = mutableListOf<View>(name)
        if (folders != null) {
            val choices = listOf("") + folders.sortedBy { it.lowercase() }
            lateinit var pick: TextView
            pick = Ui.combo(this, folderLabel(folder)) { v ->
                val m = android.widget.PopupMenu(this, v)
                choices.forEachIndexed { i, f -> m.menu.add(0, i, i, folderLabel(f)) }
                m.setOnMenuItemClickListener { folder = choices[it.itemId]; pick.text = folderLabel(folder); true }
                m.show()
            }
            views += Ui.text(this, "In the folder", 12.5f, Ui.MUTED).apply { setPadding(0, Ui.dp(context, 12), 0, Ui.dp(context, 4)) }
            views += pick
        }
        AlertDialog.Builder(this)
            .setTitle("New project")
            .setMessage("Makes a project folder with an empty document in netdash's rCAD Projects. Then ask Claude to design something.")
            .setView(Ui.column(this, 20, *views.toTypedArray()))
            .setPositiveButton("Create") { _, _ ->
                val n = name.text.toString().trim()
                if (n.isEmpty()) return@setPositiveButton
                Thread {
                    try {
                        val api = Api.connect(prefs)
                        val body = JSONObject().put("name", n)
                        if (folder.isNotEmpty()) body.put("folder", folder)
                        val res = api.post("/api/projects", body, readMs = 130000)
                        // the server may have cleaned the name up or numbered it ("hex tray 2")
                        val project = res.optString("project").ifEmpty { n }
                        val where = res.optString("folder", folder).let { if (it == "null") folder else it }
                        runOnUiThread {
                            if (where.isNotEmpty()) {
                                // show it where it went when coming back to the list
                                where.split('/').runningReduce { a, b -> "$a/$b" }.forEach { openDirs.add(it) }
                                prefs.openDirs = openDirs
                            }
                            open(res.getString("id"), project, Listing.place(where, project, project))
                        }
                    } catch (e: IOException) {
                        runOnUiThread { toast(e.message ?: "Could not make the project") }
                    }
                }.start()
            }
            .setNegativeButton("Cancel", null)
            .show()
    }

    private fun folderLabel(f: String) = if (f.isEmpty()) "Top level (no folder)" else f.replace("/", " / ")

    private fun settingsDialog() {
        val urls = field("netdash address(es), comma separated", prefs.urls.joinToString(", "), InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI)
        val token = field("Token", prefs.token)
        val help = TextView(this).apply {
            text = "The same address and token as rCAD Capture. The pairing link from netdash fills these in. Example address: http://192.168.0.247:8765"
            setPadding(0, 16, 0, 0)
        }
        AlertDialog.Builder(this)
            .setTitle("Settings")
            .setView(Ui.column(this, 20, urls, token, help))
            .setPositiveButton("Save") { _, _ ->
                prefs.urls = urls.text.toString().split(',', ' ', '\n').map { it.trim() }.filter { it.isNotEmpty() }
                    .map { if (it.startsWith("http")) it else "http://$it" }
                prefs.token = token.text.toString()
                prefs.lastGoodUrl = ""
                refresh()
            }
            .setNegativeButton("Cancel", null)
            .show()
    }

    private fun toast(msg: String) = Toast.makeText(this, msg, Toast.LENGTH_SHORT).show()
}
