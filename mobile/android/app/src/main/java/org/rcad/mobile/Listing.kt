package org.rcad.mobile

import org.json.JSONArray
import org.json.JSONObject
import java.util.Base64

/**
 * What netdash's `GET /api/projects` lists, as the tree the desktop's netdash tab shows
 * (`src/remote_ui.rs`): folders of projects, projects, then the documents and other files in
 * each, at their real places ("Tool rack/Lock rings/softjaw.json"). No Android classes here, so
 * the unit tests run it on the JVM.
 */
data class RDoc(
    val id: String,
    val name: String,
    /** The project it belongs to and the folder that project is kept in ("" at the top). */
    val project: String,
    val folder: String,
    val modified: Long = 0,
    val size: Long = 0,
    val chats: Int = 0,
    val git: Boolean = false,
    val remote: String? = null,
    val busy: Boolean = false,
) {
    /** Its path below the projects folder ("Tool rack/Lock rings/softjaw.json"), from its id. */
    val rel: String? get() = Listing.relPath(id)

    /** Where it is, for a row that doesn't sit in the tree: its folders, then its project when not named after it. */
    val place: String get() = Listing.place(folder, project, name)
}

/** A project's file that isn't a document (a drawing, an export, a render…). */
data class RFile(val projectId: String, val path: String, val size: Long = 0, val modified: Long = 0) {
    val name: String get() = path.substringAfterLast('/')
}

data class RProject(val id: String, val name: String, val folder: String, val git: Boolean = false, val files: List<RFile> = emptyList()) {
    val path: String get() = Listing.join(folder, name)
}

data class RListing(
    val documents: List<RDoc>,
    val projects: List<RProject> = emptyList(),
    /** Null from a receiver without folders (no rcad serve behind it). */
    val folders: List<String>? = null,
)

/** A folder in the tree: a folder of projects, a project, or a folder inside a project. */
class RDir(val name: String, val path: String) {
    val dirs = sortedMapOf<String, RDir>()
    val docs = mutableListOf<RDoc>()
    val files = mutableListOf<RFile>()
    /** This folder is a project (its id is null from a receiver that doesn't list projects). */
    var project = false
    var projectId: String? = null
    var git = false
    /** A folder inside a project (its own "renders" or "jigs"): new projects can't go there. */
    var inProject = false

    fun at(path: String): RDir = path.split('/').filter { it.isNotEmpty() }.fold(this) { d, p ->
        d.dirs.getOrPut(p) { RDir(p, join(d.path, p)) }
    }

    /** Documents and files in it and below it. */
    fun count(): Int = docs.size + files.size + dirs.values.sumOf { it.count() }

    /** Folders first, then projects, each by name whatever the case (as on the desktop). */
    fun sortedDirs(): List<RDir> = dirs.values.sortedWith(compareBy<RDir>({ it.project }, { it.name.lowercase() }))
    fun sortedDocs(): List<RDoc> = docs.sortedBy { it.name.lowercase() }
    fun sortedFiles(): List<RFile> = files.sortedBy { it.path.lowercase() }

    /** A project's own document, named after it: its row opens it. */
    fun mainDoc(): RDoc? = if (project) docs.firstOrNull { it.name == name } else null

    private fun join(a: String, b: String) = Listing.join(a, b)
}

/** One search result: a document or a file, with where it is. */
sealed class Hit {
    data class Doc(val doc: RDoc) : Hit()
    data class File(val file: RFile, val place: String) : Hit()
}

object Listing {
    fun join(a: String, b: String) = if (a.isEmpty()) b else if (b.isEmpty()) a else "$a/$b"

    /** "Tool rack / Lock rings": the folders, then the project when it isn't named like the document. */
    fun place(folder: String, project: String, name: String): String {
        val parts = folder.split('/').filter { it.isNotEmpty() }.toMutableList()
        if (project.isNotEmpty() && project != name) parts.add(project)
        return parts.joinToString(" / ")
    }

    /**
     * A document id's path below its projects folder: ids are `<root index>-<base64url path>`
     * (rcad_projects.py `doc_id`). Null for anything else, or a path that would leave the folder.
     */
    fun relPath(id: String): String? {
        val m = Regex("""(\d+)-([A-Za-z0-9_-]+)""").matchEntire(id) ?: return null
        val rel = try {
            String(Base64.getUrlDecoder().decode(m.groupValues[2]), Charsets.UTF_8)
        } catch (e: IllegalArgumentException) {
            return null
        }
        val parts = rel.replace('\\', '/').split('/')
        if (parts.any { it.isEmpty() || it == "." || it == ".." }) return null
        return parts.joinToString("/")
    }

    /** The address of one of a project's other files: each part of its path encoded (spaces, #, ?). */
    fun fileUrlPath(projectId: String, path: String): String =
        "/api/project/${Api.enc(projectId)}/file/" + path.split('/').filter { it.isNotEmpty() }.joinToString("/") { Api.enc(it) }

    fun parse(o: JSONObject): RListing {
        val docs = objs(o.optJSONArray("documents")).map { d ->
            RDoc(
                id = d.optString("id"),
                name = d.optString("name"),
                project = d.optString("project"),
                folder = d.optString("folder").let { if (it == "null") "" else it },
                modified = d.optLong("modified"),
                size = d.optLong("size"),
                chats = d.optInt("chats"),
                git = d.optBoolean("git"),
                remote = d.optString("remote").takeIf { d.has("remote") && !d.isNull("remote") && it.isNotEmpty() },
                busy = d.optBoolean("busy"),
            )
        }.filter { it.id.isNotEmpty() }
        val projects = objs(o.optJSONArray("projects")).map { p ->
            val id = p.optString("id")
            RProject(
                id = id,
                name = p.optString("name"),
                folder = p.optString("folder"),
                git = p.optBoolean("git"),
                files = objs(p.optJSONArray("files")).map { f -> RFile(id, f.optString("path"), f.optLong("size"), f.optLong("modified")) }
                    .filter { it.path.isNotEmpty() },
            )
        }
        val folders = o.optJSONArray("folders")?.let { a -> objs(a).map { it.optString("path") }.filter { it.isNotEmpty() } }
        return RListing(docs, projects, folders)
    }

    private fun objs(a: JSONArray?): List<JSONObject> = (0 until (a?.length() ?: 0)).mapNotNull { a!!.optJSONObject(it) }

    /** The file tree of a listing (`tree` in src/remote_ui.rs). */
    fun tree(l: RListing): RDir {
        val top = RDir("", "")
        l.folders?.forEach { top.at(it) }
        for (p in l.projects) {
            val d = top.at(p.path)
            d.project = true
            d.projectId = p.id
            d.git = p.git
            for (f in p.files) d.at(f.path.substringBeforeLast('/', "")).files.add(f)
        }
        for (doc in l.documents) {
            val rel = doc.rel ?: continue
            val dir = rel.substringBeforeLast('/', "")
            val d = top.at(dir)
            // from a receiver that lists no projects: the document's project (or a folder holding documents) is one
            if (!d.project && dir.isNotEmpty() && l.projects.isEmpty()) {
                val projectDir = join(doc.folder, doc.project)
                val p = if (projectDir.isNotEmpty() && (dir == projectDir || dir.startsWith("$projectDir/"))) top.at(projectDir) else d
                p.project = true
                p.git = p.git || doc.git
            }
            d.docs.add(doc)
        }
        fun mark(d: RDir, inside: Boolean) {
            d.inProject = inside
            d.dirs.values.forEach { mark(it, inside || d.project) }
        }
        mark(top, false)
        return top
    }

    /** The newest documents, for the Recent section. */
    fun recent(l: RListing, n: Int): List<RDoc> = l.documents.sortedByDescending { it.modified }.take(n)

    /**
     * A search: every document whose path (folders, project, its own folders and name) holds every
     * word of [query], then every such file; whatever the case.
     */
    fun search(l: RListing, query: String): List<Hit> {
        val words = query.lowercase().split(' ', '/').filter { it.isNotEmpty() }
        if (words.isEmpty()) return emptyList()
        fun matches(s: String) = s.lowercase().let { t -> words.all { t.contains(it) } }
        val docs = l.documents.filter { matches(it.rel ?: join(join(it.folder, it.project), it.name)) }
            .sortedByDescending { it.modified }.map { Hit.Doc(it) }
        val files = l.projects.flatMap { p ->
            p.files.filter { matches(join(p.path, it.path)) }.map { Hit.File(it, place(p.folder, p.name, "")) }
        }
        return docs + files
    }

    /** What to tell Android a downloaded file is, from its name. */
    fun mimeType(name: String): String = when (name.substringAfterLast('.', "").lowercase()) {
        "pdf" -> "application/pdf"
        "html", "htm" -> "text/html"
        "png" -> "image/png"
        "jpg", "jpeg" -> "image/jpeg"
        "svg" -> "image/svg+xml"
        "gif" -> "image/gif"
        "webp" -> "image/webp"
        "txt", "md", "log", "rhai", "py", "kicad_pcb" -> "text/plain"
        "csv" -> "text/csv"
        "json" -> "application/json"
        "gcode", "nc", "ngc", "tap" -> "text/x.gcode"
        "stl" -> "model/stl"
        "step", "stp" -> "model/step"
        "obj" -> "model/obj"
        "3mf" -> "model/3mf"
        "dxf" -> "image/vnd.dxf"
        "zip" -> "application/zip"
        "mp4" -> "video/mp4"
        else -> "application/octet-stream"
    }

    /** "12 kB", "3.4 MB". */
    fun size(b: Long): String = when {
        b < 1024 -> "$b B"
        b < 1024 * 1024 -> "${(b + 512) / 1024} kB"
        else -> String.format(java.util.Locale.ROOT, "%.1f MB", b / (1024.0 * 1024.0))
    }
}
