package org.rcad.mobile

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Base64

class ListingTest {
    private fun id(rel: String, root: Int = 0) = "$root-" + Base64.getUrlEncoder().withoutPadding().encodeToString(rel.toByteArray())

    private fun doc(rel: String, folder: String, project: String, modified: Long = 0) =
        RDoc(id(rel), rel.substringAfterLast('/').removeSuffix(".json"), project, folder, modified)

    /** What netdash lists (rcad serve behind the receiver): the folders of the live server, plus
     *  two projects of the same name in different folders and a git project with its own folders. */
    private val live = """
        {"documents": [
          {"id": "${id("Tool rack/Lock rings/softjaw.json")}", "name": "softjaw", "project": "Lock rings", "folder": "Tool rack", "modified": 300, "chats": 2},
          {"id": "${id("Tool rack/Lock rings/Lock rings.json")}", "name": "Lock rings", "project": "Lock rings", "folder": "Tool rack", "modified": 200},
          {"id": "${id("Tool rack/Rack rev G/rack open.json")}", "name": "rack open", "project": "Rack rev G", "folder": "Tool rack", "modified": 100},
          {"id": "${id("CNC/test/test.json")}", "name": "test", "project": "test", "folder": "CNC", "modified": 50},
          {"id": "${id("Archive/test/test.json")}", "name": "test", "project": "test", "folder": "Archive", "modified": 40},
          {"id": "${id("test/test.json")}", "name": "test", "project": "test", "folder": "", "modified": 30, "remote": null},
          {"id": "${id("simplecore/lid/jigs/lid-drill-jigs.json")}", "name": "lid-drill-jigs", "project": "simplecore", "folder": "", "modified": 20, "git": true, "remote": "JonasMerrell/simplecore"}
        ],
        "projects": [
          {"id": "0-TR", "name": "Lock rings", "folder": "Tool rack", "files": [{"path": "export/soft jaw.step", "size": 2048, "modified": 5}]},
          {"id": "0-RG", "name": "Rack rev G", "folder": "Tool rack", "files": []},
          {"id": "0-CT", "name": "test", "folder": "CNC", "files": [{"path": "drawing.pdf", "size": 10}]},
          {"id": "0-AT", "name": "test", "folder": "Archive", "files": [{"path": "drawing.pdf", "size": 11}]},
          {"id": "0-T", "name": "test", "folder": ""},
          {"id": "0-SC", "name": "simplecore", "folder": "", "git": true, "files": [{"path": "README.md"}, {"path": "k3-hinge/arm.stl"}]}
        ],
        "folders": [{"id": "0-a", "path": "Tool rack"}, {"id": "0-b", "path": "CNC"}, {"id": "0-c", "path": "CNC/Fixtures"}, {"id": "0-d", "path": "Archive"}]}
    """.trimIndent()

    @Test
    fun idsDecodeToPaths() {
        assertEquals("Tool rack/Lock rings/softjaw.json", Listing.relPath(id("Tool rack/Lock rings/softjaw.json")))
        assertEquals("bracket-example/bracket.json", Listing.relPath("0-YnJhY2tldC1leGFtcGxlL2JyYWNrZXQuanNvbg"))
        assertEquals("über/ä b.json", Listing.relPath(id("über/ä b.json", 1)))
        // not an id, or a path leaving the projects folder
        assertNull(Listing.relPath("bracket.json"))
        assertNull(Listing.relPath("0-!!"))
        assertNull(Listing.relPath(id("../secret.json")))
        assertNull(Listing.relPath(id("a//b.json")))
    }

    @Test
    fun treeKeepsFoldersProjectsAndFilesWhereTheyAre() {
        val l = Listing.parse(JSONObject(live))
        val top = Listing.tree(l)
        // folders of projects first, then projects, by name
        assertEquals(listOf("Archive", "CNC", "Tool rack", "simplecore", "test"), top.sortedDirs().map { it.name })
        val rings = top.at("Tool rack/Lock rings")
        assertTrue(rings.project)
        assertEquals("0-TR", rings.projectId)
        assertEquals(listOf("Lock rings", "softjaw"), rings.sortedDocs().map { it.name })
        assertEquals("Lock rings", rings.mainDoc()?.name)
        // a project's file sits in its own folder of the project
        assertEquals(listOf("soft jaw.step"), rings.dirs.getValue("export").files.map { it.name })
        assertEquals(3, rings.count())
        // an empty folder of projects is still shown
        val fixtures = top.at("CNC").dirs.getValue("Fixtures")
        assertFalse(fixtures.project)
        assertEquals(0, fixtures.count())
        // the same project name in two folders: two projects, each with its own document and file
        assertEquals(id("CNC/test/test.json"), top.at("CNC/test").docs.single().id)
        assertEquals(id("Archive/test/test.json"), top.at("Archive/test").docs.single().id)
        assertEquals("0-AT", top.at("Archive/test").files.single().projectId)
        // a git project's own folders belong to it: no new project can go there
        val sc = top.at("simplecore")
        assertTrue(sc.git && sc.project)
        assertTrue(top.at("simplecore/lid/jigs").inProject)
        assertFalse(top.at("simplecore/lid/jigs").project)
        assertEquals("lid-drill-jigs", top.at("simplecore/lid/jigs").docs.single().name)
        assertEquals(listOf("README.md"), sc.files.map { it.path })
        assertFalse(top.at("CNC").inProject)
        assertEquals(listOf("Tool rack", "CNC", "CNC/Fixtures", "Archive"), l.folders)
    }

    @Test
    fun receiverWithoutFoldersStillNests() {
        // no rcad serve: only documents, but each says its folder and project
        val l = RListing(listOf(
            doc("Tool rack/Lock rings/softjaw.json", "Tool rack", "Lock rings"),
            doc("Tool rack/Lock rings/jigs/jig.json", "Tool rack", "Lock rings"),
            doc("bracket/bracket.json", "", "bracket"),
        ))
        val top = Listing.tree(l)
        assertNull(l.folders)
        assertFalse(top.at("Tool rack").project)
        assertTrue(top.at("Tool rack/Lock rings").project)
        assertFalse("a project's own folder isn't another project", top.at("Tool rack/Lock rings/jigs").project)
        assertTrue(top.at("Tool rack/Lock rings/jigs").inProject)
        assertTrue(top.at("bracket").project)
    }

    @Test
    fun placeTellsSameNamesApart() {
        val l = Listing.parse(JSONObject(live))
        val places = l.documents.filter { it.name == "test" }.map { it.place }
        assertEquals(listOf("CNC", "Archive", ""), places)
        assertEquals("Tool rack / Lock rings", l.documents.first { it.name == "softjaw" }.place)
        assertEquals("Tool rack / Lock rings", Listing.place("Tool rack", "Lock rings", "softjaw"))
        assertEquals("Tool rack", Listing.place("Tool rack", "Lock rings", "Lock rings"))
        assertEquals("CNC / Fixtures / Vise", Listing.place("CNC/Fixtures", "Vise", "jaw"))
        assertEquals("", Listing.place("", "", "x"))
        assertNull(l.documents.first { it.name == "test" && it.folder == "" }.remote)
        assertEquals("JonasMerrell/simplecore", l.documents.last().remote)
    }

    @Test
    fun searchMatchesEveryWordOfThePath() {
        val l = Listing.parse(JSONObject(live))
        fun names(q: String) = Listing.search(l, q).map {
            when (it) {
                is Hit.Doc -> it.doc.rel!!
                is Hit.File -> "file " + it.place + ": " + it.file.path
            }
        }
        assertEquals(listOf("Tool rack/Lock rings/softjaw.json", "Tool rack/Lock rings/Lock rings.json", "Tool rack/Rack rev G/rack open.json"), names("tool rack").take(3))
        assertEquals(listOf("Tool rack/Lock rings/softjaw.json", "file Tool rack / Lock rings: export/soft jaw.step"), names("lock soft"))
        assertEquals(listOf("CNC/test/test.json", "file CNC / test: drawing.pdf"), names("cnc test"))
        assertEquals(listOf("file CNC / test: drawing.pdf", "file Archive / test: drawing.pdf"), names("drawing"))
        assertEquals(listOf("simplecore/lid/jigs/lid-drill-jigs.json"), names("simplecore/jigs"))
        assertEquals(emptyList<String>(), names("  "))
        assertEquals(emptyList<String>(), names("nothing like this"))
    }

    @Test
    fun recentIsNewestFirst() {
        val l = Listing.parse(JSONObject(live))
        assertEquals(listOf("softjaw", "Lock rings"), Listing.recent(l, 2).map { it.name })
    }

    @Test
    fun fileAddressesEncodeEachPart() {
        assertEquals("/api/project/0-TR/file/export/soft%20jaw.step", Listing.fileUrlPath("0-TR", "export/soft jaw.step"))
        assertEquals("/api/project/0-x/file/a%23b%3F.pdf", Listing.fileUrlPath("0-x", "a#b?.pdf"))
        assertEquals("/api/project/0-x/file/%C3%BCber/r%C3%A9sum%C3%A9.pdf", Listing.fileUrlPath("0-x", "über/résumé.pdf"))
    }

    @Test
    fun mimeTypesAndSizes() {
        assertEquals("application/pdf", Listing.mimeType("Drawing.PDF"))
        assertEquals("model/step", Listing.mimeType("soft jaw.step"))
        assertEquals("application/octet-stream", Listing.mimeType("noext"))
        assertEquals("512 B", Listing.size(512))
        assertEquals("2 kB", Listing.size(2048))
        assertEquals("3.5 MB", Listing.size(3_670_016))
    }
}
