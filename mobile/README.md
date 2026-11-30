# rCAD for Android

A phone app for looking at rCAD designs and designing with Claude. The phone does no modelling
and holds no Claude sign-in: everything runs on a computer at home (netdash), and the phone talks
to the same small service the rCAD Capture app uploads photos to.

- **Documents**: every rCAD document in netdash's project folders as the same tree as the
  editor's netdash tab: folders of projects ("Tool rack"), projects ("Lock rings", with *Open* for
  the document named after the project) and in each its documents and other files (drawings,
  STEP and STL exports…), with the newest few under *Recent*. Tap a folder or project to open or
  close it (the app remembers which are open). Search matches every word of the path (`cnc test`,
  `lock soft`) across documents and files and says where each one is. Tap a file to fetch it
  and open it in an app for it (or send it on when nothing opens it). The document screen shows
  its folders under its name, so two projects of the same name in different folders are told
  apart. *New project* makes a project with an empty document, in a folder picked there or, from
  a long press on a folder, in that one.
- **Look**: the OrcaSlicer phone app's: a dark top bar with the Features and Claude tabs, the model
  on a light scene, and a white tray you drag up from the bottom (the model stays framed above it),
  with a blue accent. The icons are the editor's own (`gen_icons.py` copies them from
  `src/icon_paths.rs`).
- **Feature tree** (Features tab): the Part Studio's features in order with the rollback bar
  (failing ones in red with the error, suppressed ones struck through), its parts and variables;
  for an assembly, its instances and mates. Tap a feature to ask Claude about it, suppress it or
  delete it (Claude does the edit on netdash).
- **Viewer**: rCAD's own interactive web page of the document (the page *File → Export web
  viewer* writes), built on netdash with `export_web` and cached until the document changes. Pick
  any Part Studio or Assembly; assemblies keep their mate sliders and animations.
- **Manufacture tabs**: the toolpath playback page (`export_cam_simulation`: stock being cut,
  tool, fixtures, time line) with a chip for the setup sheet. The tray lists the simulation's
  problems (grouped by operation and kind), the operations with tool and time, the tools and the
  operator's notes; tap a row to ask Claude about it. The app remembers the last tab per document.
- **Drawing tabs**: each sheet as vector graphics (`export_drawing` SVG): pinch to zoom, drag to
  pan, double-tap to zoom in or back out; chips switch sheets. The tray lists the sheet's views,
  dimensions, GD&T, notes and the title block.
- **Simulation tabs** (FEA): netdash solves in the background while the phone shows how far it is
  (a transient solve can take minutes), then shows the result in 3D (`export_simulation_web`): the
  part coloured by stress, displacement or factor of safety with a deformation slider, each mode
  swinging for a modal study, the response playing over time for a transient one, and tap to read
  a value. A Pictures chip shows rCAD's colour-map pictures from the same solve (and the response
  over time as a chart). The tray lists the results,
  supports and loads, material and mesh. Results are cached until the document changes.
- **PCB tabs**: the board's top and bottom copper, the schematic and, when the board has a circuit
  simulation set up, its probes' waveforms; a 3D chip shows the board with its parts in 3D
  (`pcb_3d`, not saved to the document). The tray lists unrouted connections, the probes'
  results, the parts and the nets with their lengths.
- **Claude**: a chat under the viewer. Requests run on netdash as `rcad chat`, which is the
  editor's chat panel without the window: the same tools and instructions, signed in through
  Claude Code with your own Claude plan. Claude edits the document file, and the viewer reloads
  when the request finishes. Chats are saved in the document's `.rcad-chats/` exactly as the
  editor saves them, so a chat started on the phone continues in rCAD on the computer and the
  other way round. Requests keep running if the phone locks or loses the network; reopen the
  document to pick the reply up again. *Stop* stops a request and keeps what it changed.
- **Photos and the pencil**: the camera button by the chat box adds photos (camera or gallery,
  up to six, scaled to 1600 px) or a drawing to the next request; Claude gets them as pictures
  with a note that they're reference photos. The pencil button over the view draws on the model;
  *Add to chat* sends the view with the strokes and names the parts under them.
- **Notes**: the note button over a Part Studio pins a note where you tap; notes show as pins on
  the model and in the tray, tap one to change or delete it. They are saved with the document
  (rCAD's `note` tool), so the editor shows them and Claude sees them with every request.
- **GitHub**: the branch button on the document list. It shows the GitHub account rCAD on
  netdash uses (the editor's own sign-in, else the GitHub CLI's) and lets you sign in with a code
  on github.com, so the token stays on netdash. It lists the account's repositories, rCAD
  projects first; tap one to clone it into rCAD Projects on netdash and open it (an empty one
  becomes a new project). In a project that syncs, every phone chat pulls from GitHub first and
  afterwards commits Claude's change (its message lists what changed and quotes the request) and
  pushes it. The document's menu has *Sync with GitHub*, which asks which side to keep when both
  changed the same thing.
- **Gemini through Antigravity**: the model picker also has Gemini 4 Neon and Gemini 3.8 Flash.
  These run Google's Antigravity CLI (`agy`) on netdash with your Google account (the Gemini CLI
  no longer takes personal accounts), with only rCAD's tools: its shell, file and web-page tools
  are denied. It can't be sent photos or drawings. Setup on netdash: install agy
  (`curl -fsSL https://antigravity.google/cli/install.sh | bash`), run `agy` once to sign in; its
  sign-in is kept in the keyring (gnome-keyring as a user service, see
  `~/.config/systemd/user/gnome-keyring-daemon.service.d/unlock.conf`).
- **Print on the SimpleCore**: the printer button over the view (or the menu's *Slice for the
  SimpleCore…*). netdash asks Jonas's filament hub for its printer, process and filament presets
  and its spools (grams left, colour), and the printer's Moonraker which spool is on which Trad
  Rack lane and which lane is in the toolhead (read only). Pick a process, a lane (its filament
  preset comes with it) or a filament, and supports; *Slice on netdash* runs `orca-slice` there on
  the Part Studio's parts. The result shows the time, grams, layers and height, whether that lane's
  spool (or, with no lane, the fullest spool of that filament) has enough left, warnings (a lane
  holding another filament, a draft shield the slicer's command line can't do), and *Show the
  toolpaths*, the OrcaSlicer fork's G-code preview page. It only slices: nothing is uploaded to the
  printer or started, brims stay off, and the G-code stays on netdash. The hub token stays on
  netdash too (see Setup).
- **Model**: Opus (plans and hands the work to Sonnet or Haiku, as the editor does), Sonnet or
  Haiku, or whatever the editor on netdash is set to.

The viewer pages load three.js 0.147.0 and its OrbitControls from cdn.jsdelivr.net. The app ships
the same two files (`app/src/main/assets/three/`, MIT licence in `LICENSE.txt` there) and hands
them to its web view itself, so the viewer doesn't wait for the internet or need it. The menu's
*How long the view took* shows where the time went the last time a tab was opened (netdash, the
scripts, the first frame); the same goes to logcat under `rcad-view`.

## Setup on netdash

1. Build rCAD (`cargo build --release`) or unpack a release, so `rcad` is on the PATH, at
   `~/src/cad-rust-app/target/release/rcad`, or named by `RCAD_BIN`.
2. Install Claude Code and sign in once (`claude`, then `/login`). The service finds `claude` on
   its PATH; `CLAUDE_CODE_PATH` can name it instead.
3. Install or update the service (it is the rCAD Capture receiver, which now also serves this app):

   ```sh
   cp capture/receiver/rcad_capture_receiver.py capture/receiver/rcad_projects.py capture/receiver/rcad_print.py ~/.local/share/rcad-capture/
   cp capture/receiver/rcad-capture-receiver.service ~/.config/systemd/user/
   cp mobile/android/app/build/outputs/apk/release/app-release.apk ~/.local/share/rcad-capture/rcad.apk
   systemctl --user daemon-reload && systemctl --user restart rcad-capture-receiver
   ```

   Documents are looked for (four folders deep) in `RCAD_PROJECTS`, `~/Documents/rCAD Projects`
   and `~/rCAD Projects`; add others with `serve --projects DIR` (repeatable). `--model` sets the
   default Claude model for phone chats, and `--auth api-key` uses an API key instead of Claude Code.

   Printing reads the filament hub's address and token from netdash's OrcaSlicer config
   (`~/.config/OrcaSlicer/OrcaSlicer.conf`, `app.filament_hub_url` / `app.filament_hub_token`: its
   OrcaSlicer is signed in to the hub), finds `orca-slice` on the PATH or in `~/bin`, and asks
   Moonraker at `http://192.168.0.169:7125`. `~/.config/rcad-capture/printing.json`
   (`hub_url`, `moonraker`, `orca_conf`, `orca_slice`) or `RCAD_FILAMENT_HUB`, `RCAD_MOONRAKER`,
   `RCAD_ORCA_CONF`, `RCAD_ORCA_SLICE` change those.

## Setup on the phone

1. Open `http://192.168.0.247:8765/` and tap *Download rCAD*.
2. Open the pairing link (`python3 ~/.local/share/rcad-capture/rcad_capture_receiver.py pair-url`,
   as a QR code) and tap *Open in rCAD*. It's the same token as rCAD Capture. Or type the address
   and token in Settings.

## Build

CI (workflow `capture-apk`) builds `app-release.apk` as the artifact `rcad-apk`. Locally:
`cd mobile/android && ./gradlew assembleRelease` with `ANDROID_HOME` set. The APK is signed with
the same public sideload key as rCAD Capture, so new builds install over old ones.

## API

All on the receiver's port and token (see `capture/receiver/rcad_projects.py`):

    GET  /api/projects                     documents (each with its "project" and "folder"), and from
                                           rcad serve the "projects" (with their other "files") and "folders"
    POST /api/projects {"name", "folder"?} new project → {"id", "project", "folder"}
    GET  /api/project/<pid>/file/<path>    one of a project's other files
    GET  /api/doc/<id>                     tabs, saved chats, running request
    GET  /api/doc/<id>/view?studio=N|assembly=N|cam=N|drawing=N|simulation=N|pcb=N[&page=P]&t=<token>
    GET  /api/doc/<id>/tree?studio=N|assembly=N|cam=N|drawing=N|simulation=N|pcb=N   feature tree, variables, parts / instances, mates /
                                                    for other tabs: summary, pages and sections of rows
    GET  /api/doc/<id>/chats/<chat>
    POST /api/doc/<id>/chat {"text", "chat_id"?, "studio"?, "model"?, "effort"?, "images"?: [base64 JPEG/PNG]}  → {"job"}
    GET  /api/jobs/<job>?after=N           events (long poll)
    POST /api/jobs/<job>/stop
    POST /api/doc/<id>/note {"action": "add"|"edit"|"delete", "studio", "at", "normal", "text", "id"}
    POST /api/doc/<id>/sync                commit and sync with GitHub
    POST /api/doc/<id>/resolve {"keep": "mine"|"theirs"}
    GET  /api/github                       account
    POST /api/github/login, /login/poll, /logout
    GET  /api/github/repos                 repositories (with "doc" when netdash has a copy)
    POST /api/github/clone {"url"}         → {"id"}
    GET  /api/print[?fresh=1]              hub presets, spools, Trad Rack lanes (rcad_print.py)
    POST /api/doc/<id>/slice {"studio", "printer", "process", "filament", "lane"?, "support"?}  → {"job"}
                                           its events end with {"type": "slice", time, filament_g, layers, spool…}
    GET  /api/slices/<slice>/preview?t=<token>   the toolpath preview page

`rcad chat --doc part.json --prompt "…"` can be used on its own too; it prints one JSON object
per line (see `src/claude_cli.rs`). So can `rcad github status|repos|clone|sync|…`, which prints
one JSON object (see `src/github_cli.rs`).

## Not done yet

- The phone reaches netdash only on the home network (port 8765 isn't open on WireGuard).
- If the document is open in the editor on netdash while Claude changes it from the phone, the
  editor doesn't reload it by itself: reopen it there.
