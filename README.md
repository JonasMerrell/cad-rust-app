<h1 align="center">rCAD</h1>

<p align="center">
  <b>A parametric CAD/CAM program written in Rust.</b><br>
  Design a part, assemble it, draw it, machine it, test its strength and lay out its circuit board,
  all in one document, with an AI assistant and an agent interface built in.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: AGPL-3.0-only" src="https://img.shields.io/badge/license-AGPL--3.0--only-blue"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-egui%20%2B%20wgpu-orange">
  <img alt="Kernel" src="https://img.shields.io/badge/kernel-OpenCascade%207.8-green">
  <img alt="Releases" src="https://img.shields.io/badge/releases-Linux%20%7C%20macOS%20%7C%20Windows-lightgrey">
</p>

<p align="center">
  <img alt="A 6-axis robot arm with printed cycloidal gearboxes in rCAD, with its parts list" src="docs/screenshots/arm-6dof.png" width="100%">
</p>

rCAD is a native desktop program built on egui and wgpu, with the
[OpenCascade](https://dev.opencascade.org/) 7.8 kernel running in a separate worker process, so a
failed operation can't crash the editor. A document is a set of tabs that all work from the same
parts:

- **Part Studios**: sketches and features that build parts
- **Assemblies**: parts joined by mates, with motion
- **Drawings**: dimensioned sheets of the parts
- **Manufacture**: CAM for a CNC mill
- **Simulation**: finite element analysis of the parts
- **PCB**: a schematic and board, with circuit and firmware simulation

Alongside the tabs are a chat assistant (Claude, Gemini or Codex) and an MCP server (`rcad mcp`),
so AI agents can do anything the editor can. A project server makes the same documents available
to rCAD on other computers and to an Android app.

The arm above is
[`examples/robot-arm-6dof`](examples/robot-arm-6dof/README.md), a 6-axis arm with 500 mm reach,
NEMA 17 steppers and 3D-printed cycloidal gearboxes, built entirely in rCAD. The screenshots below
follow it through the other tabs.

**Contents:** [Install](#install) · [Build from source](#build-from-source) ·
[Workspaces](#a-tour-of-the-workspaces) · [Assistant](#the-design-assistant) ·
[Agents and scripting](#agents-mcp-and-scripting) ·
[Projects across computers](#projects-across-computers) · [Controls](#controls) ·
[Contributing](#contributing) · [License](#license)

## Install

Download a build for Linux (x86-64), macOS (Apple silicon) or Windows (x86-64) from
[Releases](https://github.com/JonasMerrell/cad-rust-app/releases) (`rcad-<platform>`), unpack it and run
`rcad`. The archive also contains `AGENTS.md`, `SCRIPTING.md`, `.mcp.json` and the examples. On Linux,
run `./install.sh` in the unpacked folder to add rCAD and its icon to your app menu
(`./install.sh --uninstall` removes it). The Linux archive also includes `rcad-web`, the viewer for
machine web pages, which needs `libwebkit2gtk-4.1` (installed on most desktops;
`sudo apt install libwebkit2gtk-4.1-0`).

### macOS

Open `rcad-macos-arm64.dmg` and drag rCAD to Applications. rCAD isn't signed by an Apple developer
account, so the first time you open it macOS says *"Apple could not verify rCAD is free of malware"*.
Click **Done**, then allow it once:

- **macOS 15 (Sequoia) and later:** open System Settings → Privacy & Security, scroll down to
  *"rCAD" was blocked to protect your Mac*, click **Open Anyway** and enter your password.
- **macOS 14 and earlier:** Control-click rCAD in Applications, choose **Open**, then **Open** again.
- **Or, in Terminal:** `xattr -dr com.apple.quarantine /Applications/rCAD.app`

After that it opens normally, until you install a newer version. To run `rcad` from a terminal too:
`sudo ln -sf /Applications/rCAD.app/Contents/MacOS/rcad /usr/local/bin/rcad`.
`rcad-macos-arm64.tar.xz` has the program alone, with the docs and examples. After unpacking it, run
`xattr -d com.apple.quarantine rcad` once, or macOS stops it.

`rcad --help` lists the command-line modes and `rcad --version` prints the version. Settings, tools
and templates live in `~/.config/cad-rust-app/`.

## Build from source

You need a Rust toolchain and CMake. On Linux you also need the usual windowing development
packages; the release workflow (`.github/workflows/release.yml`) installs these on Ubuntu:

    sudo apt install cmake libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxrandr-dev \
        libxi-dev libgl1-mesa-dev libvulkan1 mesa-vulkan-drivers libwebkit2gtk-4.1-dev

Then:

    cargo build --release        # the first build compiles OpenCascade (about 20 minutes)
    ./target/release/rcad [part.json]

OpenCascade is built once into `target/OCCT` and reused by later builds. The web-page viewer is a
separate program, so `rcad` itself doesn't need WebKitGTK:

    cargo build --release -p rcad-web     # Linux; needs libwebkit2gtk-4.1-dev (Fedora: webkit2gtk4.1-devel)

`cargo test --release` runs the tests.

## A tour of the workspaces

### Part Studio

<img alt="A bearing mount in the Part Studio with its feature tree and a driven bore dimension" src="docs/screenshots/part-studio.png" width="100%">

Sketch with a constraint solver. Driving dimensions accept expressions and variables. Build the part
from a feature tree with a rollback bar.

- **Sketch:** lines, rectangles, circles, arcs, slots, polygons, ellipses, splines and text; trim,
  extend, offset, mirror, project and patterns; DXF and SVG import. Constraints include coincident,
  parallel, tangent, equal, symmetric and the rest, plus dimensions.
- **Features:** extrude, revolve, sweep, loft, fillet, chamfer, shell, hole (counterbore, countersink,
  ISO sizes), draft, thicken, rib, move and delete face, helix, planes, patterns and mirror, boolean,
  split, transform, sheet metal with flat patterns, and imports of STEP, Parasolid `.x_t`, IGES, STL
  and OBJ.
- **Around them:** variables and configurations, part names, colours, materials and mass properties,
  raw stock sizes, measure (M), section view, X-ray, isolate, notes pinned to faces (T), and command
  search (S).
- **Custom features** are small [Rhai](SCRIPTING.md) scripts stored in the document, and the
  **Library** inserts parametric standard parts: ISO/DIN screws, nuts, washers, pins, bearings,
  NEMA steppers and T-slot extrusions. Its GrabCAD and McMaster-Carr tabs bring in downloaded STEP files.
- **Scan from photos** turns 20–100 photos of a part into a mesh to model against, using COLMAP and
  OpenMVS installed separately ([docs/photogrammetry.md](docs/photogrammetry.md)).

### Assemblies

<img alt="A 5-axis robot arm assembly in rCAD, with its instances, mates and bill of materials" src="docs/screenshots/robot-arm.png" width="100%">

Insert parts and join them with fastened, revolute, slider, cylindrical, planar and ball mates, then
drag them to see the mechanism move. Gear, rack and screw relations carry motion between mates. An
interference check, exploded views, a bill of materials and STEP export (with the parts in place,
or fused into one body) are built in. **Motions** link a slider to several mates, and **timelines**
play motions in sequence. Both also play in the exported web page.

### Drawings

<img alt="A drawing sheet with projected, isometric and section views, dimensions, a GD&T frame and a title block" src="docs/screenshots/drawing.png" width="100%">

Hidden-line projected views, section and detail views, dimensions that follow the model, notes,
tolerances, GD&T frames and datums, BOM tables and a title block, exported to PDF, DXF or SVG.

### Manufacture (CAM)

<table>
  <tr>
    <td width="50%"><img alt="Toolpaths for the arm's 8 mm aluminium base plate: helical bores, a contour with tabs and chamfers, with clamps the paths lift over" src="docs/screenshots/cam-base-plate.png"></td>
    <td width="50%"><img alt="The stock simulation of the base plate, coloured by operation, with no crashes or gouges found" src="docs/screenshots/cam-base-plate-sim.png"></td>
  </tr>
  <tr>
    <td>The arm's base plate in the Manufacture tab: facing, helical bores, a contour with tabs and chamfers, with the clamps the paths lift over (<a href="examples/robot-arm-6dof/cam-base-plate.json"><code>cam-base-plate.json</code></a>).</td>
    <td>The stock simulation colours each operation's cuts and checks every move for crashes, gouges, rapids into stock and overloaded tools.</td>
  </tr>
  <tr>
    <td width="50%"><img alt="3D adaptive clearing, parallel and pencil toolpaths on a filleted mould block" src="docs/screenshots/cam-adaptive.png"></td>
    <td width="50%"><img alt="The second setup of a part held in printed soft jaws mounted on Gen3 insert bars, with its toolpaths" src="docs/screenshots/cam-soft-jaws.png"></td>
  </tr>
  <tr>
    <td><b>3D toolpaths</b>: adaptive clearing, parallel, waterline, scallop, pencil and deburr, plus rest machining.</td>
    <td><b>Soft jaws</b> shaped to the part, either machined in their own tab or 3D printed, for the second side.</td>
  </tr>
</table>

- **Setups:** stock, work zero, 3+2 tilts, fixtures and vises, and later setups that start from
  the stock an earlier one left.
- **Tools:** a preset library of end mills, drills, chamfer mills, thread mills, taps and more,
  with holder outlines. You can also add your own tools or import Fusion 360 libraries.
- **Operations:** facing, clearing, pockets, contours with tabs and lead arcs, chamfers, drilling,
  helical boring, thread milling, tapping, probing, engraving and V-carving.
- **Machines:** import a STEP model of your mill so the simulation checks the head, table and vise
  against the work and the travel limits.
- **Feeds:** feed scheduling adjusts roughing feeds move by move from the simulated cut to a power
  target ([docs/cutting-model.md](docs/cutting-model.md)).
- **Output:** G-code for GRBL, LinuxCNC, Fanuc, Mach3 and **rcnc**. The rcnc post adds probing (touch
  plate or tool setter after a tool change), Find stock from a saved vise location, audio
  recording and a guard check. **Send to rcnc** loads the program, its tools and its setup sheet
  into the controller.
- **Two-station part jobs:** `plan_part_job` builds op 1 and op 2 in a two-station vise from the part
  and the measured blank, with first, cycle and last programs ([docs/part-job.md](docs/part-job.md)).
- **Sharing:** setup sheets, toolpath playback as a web page, and `compare_gcode` to check a re-post
  against the program that was actually cut.

### Simulation (FEA)

<img alt="Von Mises stress on a loaded aluminium bracket, with the legend, the mesh settings and the results summary" src="docs/screenshots/fea-static.png" width="100%">

Linear elastic static, modal and transient analysis on automatic 10-node tetrahedral meshes. Pick
supports and loads on faces, then read stress, deflection, factor of safety, reaction forces,
natural frequencies and mode shapes. Parts made of different materials are bonded where they touch.
3D-printed plastics can be modelled as printed, with walls, infill and weaker layer bonds
([docs/fea-printed-plastics.md](docs/fea-printed-plastics.md)). The arm's printed brackets were
sized this way (`examples/robot-arm-6dof/fea.json`).

### PCB and circuit simulation

<table>
  <tr>
    <td width="50%"><img alt="The arm controller board: a Raspberry Pi Pico, three A4988 stepper drivers, home switches and servo headers, autorouted on two layers with a ground pour" src="docs/screenshots/pcb-arm-controller.png"></td>
    <td width="50%"><img alt="The same board as a 3D Part Studio with a body for every component" src="docs/screenshots/pcb-arm-controller-3d.png"></td>
  </tr>
  <tr>
    <td>A controller board for the arm firmware's pinout: a Raspberry Pi Pico, three A4988 drivers, home switches and servo headers, autorouted on two layers (<a href="examples/robot-arm/controller/board.json"><code>board.json</code></a>).</td>
    <td>The same board as a 3D Part Studio, ready to put in an assembly or export as STEP.</td>
  </tr>
</table>

A PCB tab holds a schematic and a two-layer board that share the same parts. Place parts from the
built-in library or KiCad's official libraries, route by hand (with push and shove) or with the
autorouter, add copper pours, and run the design rule check. Then export Gerbers, drill files, a BOM
and pick-and-place files. Digi-Key parts come in by part number or from a CSV, and the trace solver
checks track current, heating and impedance.

<img alt="A Raspberry Pi Pico running its firmware drives a motor and a servo; the plots show the arm angle, motor current and limit switch" src="docs/screenshots/circuit-firmware.png" width="100%">

The **Simulate** view runs the schematic as a circuit: DC operating point, transient and AC sweep.
A Raspberry Pi Pico in the schematic runs real firmware on an emulated RP2040, and motors, steppers,
servos and sensors can be linked to an assembly's mates, so the firmware moves the mechanism. In
the screenshot, [`examples/pico-arm.json`](examples/pico-arm.json) runs
[`firmware/arm.c`](examples/firmware/arm.c) to drive an arm until its limit switch trips.

### Printing and machine pages

**Print in OrcaSlicer** sends parts to the
[OrcaSlicer fork](https://github.com/JonasMerrell/OrcaSlicer) as linked STEP files
([docs/orcaslicer.md](docs/orcaslicer.md)). `simulate_gcode` runs a printer's G-code through its
Klipper config on the printer's own assembly, checking for collisions
([docs/gcode-simulation.md](docs/gcode-simulation.md)). The globe button opens your machines' web pages
(the printer's Mainsail, the CNC's page) inside rCAD, in `rcad-web` on Linux and in the browser
elsewhere. rCAD only opens these pages; it never uploads a file or starts a print.

## The design assistant

<img alt="The chat panel building a mounting plate from a plain-language request, step by step" src="docs/screenshots/claude-chat.png" width="100%">

Press Ctrl+L and describe a part or a change. The assistant builds it in the open document with the
same tools as the MCP server, checks its work with renders, and lets you undo each request from the
panel. You can draw on the model with the pencil (P) or attach files and pictures to show what you
mean. It connects through:

- **Claude:** the Claude Code CLI (your Claude plan), an Anthropic API key, or a Claude Console account.
  By default, Opus plans the work and hands the edits to Sonnet or Haiku.
- **Gemini:** the Gemini CLI or Google's Antigravity CLI, with your Google account.
- **Codex:** OpenAI's Codex CLI, with your ChatGPT plan.

The assistant gets rCAD's own tools only, with no shell, file or web access. Chats are saved next to
the document, so a conversation can continue on another computer or on the phone.

## Agents, MCP and scripting

- **MCP server:** `rcad mcp` gives Claude Code, or any MCP client, tools for every workspace, from
  sketches to toolpaths, FEA and PCBs. Add it with `claude mcp add --scope user rcad -- rcad mcp`, or
  use the repository's `.mcp.json`. [AGENTS.md](AGENTS.md) describes the tools and conventions.
- **Tool scripts:** `rcad run script.json` runs a list of tool calls without a window, which suits CI.
  Every `.json` file in [`examples/`](examples) is one, including a bracket with a drawing, CAM plates,
  FEA studies and PCBs.
- **Rhai scripting:** `rcad script file.rhai` builds and analyses shapes on the same kernel
  ([SCRIPTING.md](SCRIPTING.md)). Both robot arms and the
  [cycloidal gearbox prototype](examples/cycloidal-gearbox-prototype/README.md) are scripts.
- **Python:** [`python/`](python/README.md) builds `cadrust`, bindings for scripting, renders, STEP
  assemblies and finite elements.
- **Web pages:** `export_web` writes an interactive 3D page of a Part Studio or an assembly, with
  mates that move, motions and section planes. Simulations and CAM have their own pages.

## Projects across computers

- **Project server:** `rcad serve` shares one computer's `~/rCAD Projects` with rCAD on other computers
  on the network. Pair with it from the start screen, then browse its folders, projects and documents
  as a tree. Saves go back to the server, and a save is refused if someone else changed the document
  in the meantime. In that case you can reload their version, keep yours, or save yours as a copy.
  Projects that are git repositories are committed and synced after each save.
- **Version control:** any document folder can become a git repository, with a commit for each save,
  history to compare or reopen, and sync through GitHub.
- **Android app:** [`mobile/`](mobile/README.md) is a phone app for viewing documents (3D, drawings, CAM
  playback, FEA results, PCBs) and designing with the assistant. The modelling runs on the server
  computer. [`capture/`](capture/README.md) is a separate app that sends photos for scan-from-photos.

## Controls

| | |
|---|---|
| Orbit / pan / zoom | right-drag / middle-drag or Shift+right-drag / wheel at the cursor |
| Start a feature | Shift+S sketch, Shift+E extrude, Shift+R revolve, Shift+F fillet, Shift+H hole |
| Views | 0–3, F to fit; Shift+K hides sketches, Shift+P reference geometry |
| Values | the wheel over a value box (feature dialog, sketch dimension) steps it by 1 mm or 1°, Shift 0.1, Ctrl 10 mm or 15°, and the model follows |
| Handles | while editing an extrude, chamfer, fillet or revolve, drag the handle in the viewport to change its depth, distance, radius or angle (snaps 1 mm / 1°, Shift 0.1, Ctrl 10 mm / 15°) |
| General | M measure, T notes, P pencil, S command search, Ctrl+L assistant, Ctrl+Z / Ctrl+Shift+Z undo/redo, Ctrl+S save |
| Sketch tools | L line, R rectangle, C circle, A arc, P point, D dimension, K trim, O offset, U project, Q construction, G grid snap, N normal-to |
| Sketch constraints | with a selection, I/H/V/T/E/M/X; Enter finishes, Esc steps back |

## Contributing

Issues and pull requests are welcome at
[JonasMerrell/cad-rust-app](https://github.com/JonasMerrell/cad-rust-app). Open pull requests against
`master`, make sure `cargo build --release` and `cargo test --release` pass, and format only the files
you change, following the repository's `rustfmt.toml`.

Where to find things:

| area | files |
|---|---|
| editor, tabs, viewport | `src/app.rs`, `src/workspace.rs`, `src/viewport.rs`, `src/render.rs`, `src/theme.rs` |
| sketches and features | `src/sketch*.rs`, `src/doc.rs`, `src/kernel.rs` and `src/worker.rs` (the OpenCascade worker) |
| assemblies, drawings | `src/assembly.rs`, `src/asm_*.rs`, `src/drawing*.rs` |
| CAM | `src/cam*.rs`, `src/rcnc.rs` |
| FEA | `src/fea*.rs`, `crates/crackh3d-fe` |
| PCB and circuits | `src/pcb*.rs`, `src/circuit*.rs`, `src/mcu_*.rs`, `src/kicad*.rs`, `src/digikey*.rs` |
| assistant and agents | `src/claude*.rs`, `src/agent*.rs` |
| scripting | `src/script*.rs`, `python/` |
| projects and sync | `src/serve.rs`, `src/remote*.rs`, `src/vcs*.rs`, `src/github_*.rs` |
| other programs | `crates/rcad-web` (web viewer), `mobile/` (Android), `capture/` (scan capture app and its service) |

`tools/gui/` is a headless Xvfb setup for taking screenshots of the editor. The screenshots in
`docs/screenshots/` are all made by rCAD.

## License

Copyright (C) 2026 Jonas Merrell.

rCAD is licensed under the [GNU Affero General Public License v3.0 only](LICENSE)
(`AGPL-3.0-only`). You may use, modify and redistribute it. If you distribute it, or let people use a
modified version over a network, you must make the complete corresponding source available under the
same license.

The exceptions are the vendored `crates/opencascade` and `crates/opencascade-sys` bindings, which keep
their original LGPL-2.1 license. The app also links [Open CASCADE Technology](https://dev.opencascade.org/),
which is LGPL-2.1 with an additional exception. Anyone distributing binaries of the app must meet the
LGPL terms for those parts, for example by pointing to their source and allowing them to be replaced.
