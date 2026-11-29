<h1 align="center">rCAD</h1>

<p align="center">
  <b>Parametric CAD, CAM, FEA and electronics in one native desktop app, written in Rust.</b><br>
  Model a part, assemble it, draw it, machine it, stress it, design its circuit board and run its firmware,
  all in the same document.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: AGPL-3.0-only" src="https://img.shields.io/badge/license-AGPL--3.0--only-blue"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-egui%20%2B%20wgpu-orange">
  <img alt="Kernel" src="https://img.shields.io/badge/kernel-OpenCascade%207.8-green">
  <img alt="Platforms" src="https://img.shields.io/badge/platforms-Linux%20%7C%20Windows-lightgrey">
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/robot-arm-dark.png">
    <img alt="A 5-axis robot arm assembly in rCAD, with its instances, mates and bill of materials" src="docs/screenshots/robot-arm.png" width="100%">
  </picture>
</p>

rCAD works the way Onshape does: a document holds tabs for Part Studios, Assemblies and Drawings,
and next to them Manufacture (CAM), Simulation (FEA) and PCB tabs that all work from the same parts.
It is built on egui/eframe with a wgpu viewport and the [OpenCascade](https://dev.opencascade.org/)
(OCCT 7.8) kernel, which runs in its own process so a failing operation can't take the editor down.

**Contents:** [Features](#features) ·
[Robot arm example](#the-robot-arm-example) ·
[Automation](#automation-claude-mcp-scripting-python) ·
[Install](#install) · [Controls](#controls) · [Source layout](#source-layout) · [License](#license)

## Features

### Part Studio

<img alt="A bearing mount in the Part Studio with its feature tree and a driven bore dimension" src="docs/screenshots/part-studio.png" width="100%">

Sketch with a constraint solver and driving dimensions that take expressions and variables, then
build the part from features with a rollback bar, configurations, materials and mass properties.

<details>
<summary>Everything in the Part Studio</summary>

- **Sketch tools:** line, rectangles, circle, arcs, tangent arc, slot, polygon, ellipse, spline, text and
  point; trim, extend, sketch fillet, offset, mirror, project, sketch patterns, construction geometry,
  and DXF and SVG import.
- **Constraints:** coincident, horizontal, vertical, parallel, perpendicular, tangent, equal, midpoint,
  concentric, fix and symmetric, plus driving dimensions.
- **Features:** extrude (blind, symmetric, through all, up to face, second direction,
  add/remove/intersect), revolve, sweep (including along a helix), loft, fillet (constant or variable),
  chamfer, shell, hole (simple, counterbore, countersink, ISO sizes), draft, thicken, rib, move face,
  delete face, helix, planes (offset, angle, 3 points, normal to curve, mid plane), linear and circular
  patterns and mirror of parts or features, boolean, split, transform/copy, delete body, sheet metal
  (bent profile or plate, K-factor flat pattern DXF), and STEP/Parasolid (.x_t)/IGES import.
- **Around them:** variables and configurations, rollback bar, suppress and hide, part names,
  colours, materials and mass properties, raw stock sizes (the smallest standard plate, bar or
  round bar a part fits in, shown in the BOM, the title block and as a CAM stock preset),
  measure (M: click faces, edges, vertices or parts for a window with their diameter, length,
  area or volume, and between two picks the minimum and centre distances with ΔX/ΔY/ΔZ and the
  angle), section view, X-ray, isolate (I: show only the selected parts or instances), and notes
  (T: click a face to pin a note to it; notes are saved with the document and Claude reads them).
- **Command search** like Fusion 360: press S (or / or Ctrl+K while sketching) to find and run any
  command by name.
- **Scan from photos** (File menu): photogrammetry turns 20-100 photos of a part into a mesh
  reference body to measure and model against. rCAD runs [COLMAP](https://colmap.github.io) for
  the cameras (and the dense surface on an NVIDIA GPU) and [OpenMVS](https://github.com/cdcseacave/openMVS)
  for the dense surface on the CPU, as separate programs you install. It cuts away the table,
  stands the part on XY and sets the scale from a 1-2-3 block (or any block or ball) beside the
  part, from two ruler marks clicked on a photo, or from a number. See [docs/photogrammetry.md](docs/photogrammetry.md).

</details>

### Assemblies and standard parts

<img alt="The standard parts catalogue: ISO screws, nuts, washers, bearings, a NEMA 17 stepper and a T-slot extrusion" src="docs/screenshots/standard-parts.png" width="100%">

Insert parts and join them with fastened, revolute, slider, cylindrical, planar and ball mates; drag
them to see the mechanism move, explode it, section it and export the bill of materials. Gear, rack
and screw relations carry motion from one mate to another.

**Animation** turns that motion into something to show. A motion is a slider linked to joints: each
link moves one mate between two values over part of the slider's travel, so one slider can drive
several joints at their own rates, one after another, or drive other motions. A timeline then runs
motions as clips, in sequence or overlapping, once, looped or back and forth, and the animation plays
in the exported web page too.

The **Library** inserts parametric standard parts: ISO/DIN socket, button, countersunk, hex and set
screws; hex, thin and nyloc nuts; washers; dowel pins and shafts; ball, thrust and linear bearings;
NEMA 8–23 steppers; and 2020–4080 T-slot extrusions. For anything else, its **GrabCAD** tab opens a
search in your browser, and the STEP or ZIP you download goes in from the recent downloads list or by
dropping it on the window.

The **McMaster-Carr** tab works the same way: search (words or a part number) opens mcmaster.com, and
the 3-D STEP you download is listed by part number and goes in named after it, in a Part Studio called
`McMaster-Carr <part number>`. Approved McMaster-Carr API customers can instead save their API login and
client certificate under **API settings** and insert a part by its number; McMaster grants API access on
request (eCommerce@mcmaster.com). McMaster's terms don't allow sharing their CAD, or designs that include
it, with others, so the Version control window and project export warn when a project holds some.

### Drawings

<img alt="A drawing sheet with projected, isometric and section views, dimensions, a GD&T frame and a title block" src="docs/screenshots/drawing.png" width="100%">

Hidden-line projected views in a standard layout, section views with hatching, detail views,
dimensions, notes, tolerances, a BOM table and a title block, exported to PDF, DXF or SVG.

### Manufacture (CAM)

<table>
  <tr>
    <td width="50%"><img alt="The second setup of a part held in printed soft jaws mounted on Gen3 insert bars, with its toolpaths" src="docs/screenshots/cam-soft-jaws.png"></td>
    <td width="50%"><img alt="3D adaptive clearing, parallel and pencil toolpaths on a filleted mould block" src="docs/screenshots/cam-adaptive.png"></td>
  </tr>
  <tr>
    <td>Flip the part into <b>automatic soft jaws</b>: a pocket shaped to the part, machined in a tab of its own or 3D printed, with screw holes for Gen3 insert bars or top jaws.</td>
    <td><b>3D toolpaths</b>: adaptive clearing with cycloidal loops, parallel, waterline, scallop, pencil and deburr, plus rest machining of what earlier operations left.</td>
  </tr>
</table>

Set up the stock and work zero, pick tools from a library of about 80 presets (or import a Fusion 360
library), add operations with feeds and speeds suggested for your spindle, simulate the result with
crash detection, and post G-code for GRBL, LinuxCNC, Fanuc, Mach3 or rcnc.

<details>
<summary>Everything in the Manufacture tab</summary>

- **Work tree:** every setup in the document, and under the open one its stock, work zero,
  fixtures, machine, tools and operations, each with what it is set to. Pick a node to edit it in
  the panel below the tree (drag the bar between them to resize); the simulation's results sit on a
  card of their own over the view.
- **Setups:** orientation, 3+2 tilts for angle blocks and compound-angle features, stock, work zero,
  material and the spindle's speed range; multiple setups that flip the part and carry on from the
  leftover stock.
- **Tools:** flat, ball, bull nose, tapered ball, chamfer, slot, V-bits, face mills, drills, spot and
  centre drills, reamers, thread mills and taps, with holder outlines (ER collets, shrink-fit,
  side-lock). Your own tools, and Fusion 360 libraries (.json or .tools).
- **2.5D operations:** face, clearing, pocket, contour with tabs and arc leads, chamfer, drill/peck,
  bore, thread mill and tap (also in a self-reversing tapping head).
- **3D operations:** adaptive clearing with cycloidal loops, parallel, waterline, scallop, pencil
  clean-up of corners a bigger tool left, and deburr/3D chamfer of picked or all sharp edges.
- **Engraving:** trace and V-carve along sketch curves, for lines, text and logos.
- **Fixtures and soft jaws:** clamps, vise jaws and screws that toolpaths lift over. Soft jaws get a
  pocket with clearance and corner reliefs, a tab that machines them or a Part Studio of 3D printable
  jaws (or a one-piece printed block) to export as STEP, screw holes for the vise, and a check that
  the flipped part fits.
- **Machines:** presets with travel, feed and tool-changer limits, your own machine saved for new
  setups, and setup coolant that tools inherit.
- **Simulation:** a stock simulator that colours each operation's cuts and catches rapids into stock,
  shank and holder collisions, fixture hits and gouges.
- **Output:** G-code with G2/G3 arcs (including helices), tool probing after a change, your own start,
  tool-change and end code, operation templates, printable setup sheets (with pictures of the setup,
  each toolpath and the simulation), and **Send to rcnc**, which loads the
  program, its tools and its setup sheet straight into the controller.

</details>

### Simulation (FEA)

<img alt="Von Mises stress on a loaded aluminium bracket, with the legend, the mesh settings and the results summary" src="docs/screenshots/fea-static.png" width="100%">

Linear elastic analysis of a Part Studio's parts with automatic 10-node tetrahedral meshing, refined
at holes and fillets or by your own mesh controls. Pick supports and loads on faces, then press
**Start simulation** (it shows the unknowns, memory and time the solve should take first):

- **Static:** von Mises stress, deflection, factor of safety and reaction forces.
- **Modal:** natural frequencies, mode shapes and effective mass, free-free when nothing holds the part.
- **Transient:** step, ramp, impact or shaking loads with damping.

Parts of different materials are bonded where they touch, material loss factors give each mode's
damping and ring-down time, and results show as colour maps on the deformed shape with probes and
animation. **Advanced** mode runs the crackh3d finite element solver with periodic boundary pairs for
unit cells.

**3D-printed plastics** (PLA, PETG, ABS, ASA, PC, nylon and carbon-fibre grades) can be modelled as
printed: solid walls and top/bottom layers around a sparse infill (grid, triangles, honeycomb or gyroid
at any density), either layered (weaker across the layers, about a build direction you choose) or
effective isotropic. The defaults come from makers' X-Y and Z data and Gibson–Ashby infill scaling, and
the factor of safety uses a pressure-sensitive polymer criterion plus a layer-bond check with an
adjustable bond factor; see
[docs/fea-printed-plastics.md](docs/fea-printed-plastics.md).

### PCB design

<table>
  <tr>
    <td width="50%"><img alt="A 555 blinker board with routed top and bottom tracks, silkscreen and mounting holes" src="docs/screenshots/pcb-board.png"></td>
    <td width="50%"><img alt="The same board as a 3D Part Studio with a body for every component" src="docs/screenshots/pcb-3d.png"></td>
  </tr>
</table>

A PCB tab holds a schematic and a two-layer board that share the same parts. Wire symbols from the
library, name nets with labels and power ports, then place footprints by hand or automatically and
route them with 45° tracks and vias or with the autorouter. While you route by hand, other nets'
tracks and vias are pushed out of the way (push and shove, ported from KiCad's router). Copper pours, a ratsnest and a design
rule check are there, and the output is a Gerber and Excellon ZIP for board makers such as JLCPCB,
BOM and pick-and-place CSVs, and a **3D board** Part Studio to put in your assemblies or export as STEP.

Every part property can be edited in the sidebar: reference, value, type, footprint, package,
schematic pose, MPN, manufacturer, description, datasheet, Digi-Key number, your own BOM fields
(tolerance, LCSC number …) and the simulation model's parameters. **Digi-Key** parts come in by
part number, product link or keywords through Digi-Key's API (with your own free API app's client ID
and secret), or without keys from a table, cart or list CSV downloaded from digikey.com: use one for
the selected part or place it as a new one, with its value, footprint and BOM data filled in.
**Export BOM** writes a CSV that Digi-Key's BOM Manager reads as it is (also part of the output job).

**KiCad libraries:** press A on the schematic to search KiCad's official libraries (about 23,000
symbols and 15,000 footprints) by name, keyword or description, see the symbol and its footprint,
pick another footprint from those that fit, and place it. "KiCad footprints…" in the selection does
the same for a part's footprint, and the 3D board uses the footprints' KiCad STEP models. rCAD uses
an installed KiCad's libraries, or downloads release 10.0.8 from gitlab.com/kicad/libraries into
`~/.cache/cad-rust-app/kicad` on first use (about 60 MB, 470 MB unpacked). The libraries are © the
KiCad Libraries Team and contributors under CC-BY-SA 4.0, with an exception that leaves designs
made with them, and their outputs, free of the share-alike terms.

**Digi-Key parts:** "Add Digi-Key's library…" in the same window downloads Digi-Key's KiCad library
(about 1,000 orderable parts, each with its footprint, from github.com/Digi-Key/digikey-kicad-library,
© Digi-Key Corporation, CC-BY-SA 4.0 with the same design exception). Its parts can be searched by
Digi-Key or manufacturer part number, "Digi-Key parts only" lists just them, and a placed part takes
its Digi-Key number, MPN and manufacturer, ready for the Digi-Key BOM. Digi-Key no longer updates
that library, so check stock. Any other symbol has a "Find on Digi-Key" link that searches digikey.com.

### Circuit and firmware simulation

<img alt="A Raspberry Pi Pico running its firmware drives a motor and a servo; the plots show the arm angle, motor current and limit switch" src="docs/screenshots/circuit-firmware.png" width="100%">

The PCB tab's **Simulate** view runs the schematic as a SPICE-style circuit: a DC operating point, a
transient from power-on and an AC sweep, with models for common resistors, capacitors, diodes, LEDs,
transistors, MOSFETs, 555 timers, op amps and regulators taken from the part values.

- **Sources:** DC, pulse and sine sources, or any signal: piecewise-linear points (drawn on the
  source's preview, typed as `PWL(0 0 1m 5 2m 0) R=0` to repeat, or imported from a scope or
  generator CSV) or an expression of time such as `2*sin(2*pi*50*t) + 0.2*noise(5k*t)` or
  `t < 1m ? 0 : 3.3*sqr(1k*t)`.
- **Firmware:** a Raspberry Pi Pico in the schematic runs its real firmware (UF2, ELF, HEX or BIN from
  the Pico SDK or Arduino-Pico) on an emulated RP2040: both cores, GPIO, timers, PWM, the ADC, the
  UARTs and the watchdog. It reads the circuit's voltages and drives its pins back into it, and the
  serial output appears with timestamps.
- **Mechanisms:** link a DC motor, a stepper on an A4988, DRV8825 or TMC2209 driver, a servo, a
  potentiometer, a limit switch or an encoder to a mate of an assembly. The motors turn their mates
  against the load, the sensors read them back, and **Play** shows the assembly moving as it did in
  the run. In the screenshot, `examples/pico-arm.json` drives an arm until its limit switch trips,
  then sweeps a servo.

### Design with Claude

<img alt="The Claude panel building a mounting plate from a plain-language request, step by step" src="docs/screenshots/claude-chat.png" width="100%">

Press Ctrl+L (or the chat button in the header) and describe a part or a change in plain language.
Claude builds it in the open document with the same tools as the MCP server and checks its work with
renders, and each request can be undone from the panel. It connects through the Claude Code CLI on
your computer (so requests use your Claude plan), an Anthropic API key, or a Claude Console account
signed in with the `ant` CLI. A key is kept in `~/.config/cad-rust-app/claude.json`, readable only by you.

The same panel can run Google's **Gemini CLI** or OpenAI's **Codex CLI** instead, so requests use a
Gemini plan (Google account sign-in) or a ChatGPT plan. Install the CLI (`npm install -g
@google/gemini-cli` or `npm install -g @openai/codex`), sign in once (`gemini`, or `codex login`), and
pick it under Connect in the panel's settings. rCAD gives it only its own cad tools (no shell, files
or web): for Gemini through a run folder in `~/.config/cad-rust-app/gemini-run/` (settings, a tool
policy and `GEMINI.md`), for Codex through a `rcad` profile, `~/.codex/rcad.config.toml`. Conversations
resume like Claude Code's, and switching program partway through a chat carries on from its text.
Codex gets pencil drawings as pictures; the Gemini CLI can't take a picture headless, so it gets the
faces under the strokes only. Set `GEMINI_CLI_PATH` or `CODEX_PATH` if they aren't on PATH.

To show Claude what you mean, press P (or the pencil beside the viewport) and draw on the part:
the strokes stick to the model as you turn the view, and **Send to Claude** attaches a picture of the
view with your drawing, plus the faces the strokes cross, to your next message.

To keep costs down, Opus (or Fable) plans by default and cheaper models do the work: it looks at the
document, writes each change as a task with exact values, names and refs, and hands it to Sonnet or
Haiku, which make the edits and report back. The panel shows each handed-off task, the worker's notes
and the tokens each model used. Turn it off under "Opus plans, Sonnet and Haiku do the work" in the
panel's settings to have the chosen model do everything itself.

### Machine web pages

The globe button in the header (also *Web pages* in the document menu and command search) opens the
web pages of your machines inside rCAD: the 3D printer's Mainsail (`http://192.168.0.169/` to start
with), the CNC's page, a router. Each page is a live tab in rCAD's web viewer window, with the webcam,
the temperatures and the buttons working as in a browser, and stays connected while you work in rCAD.
*Edit web pages…* keeps the list (name and address) in `~/.config/cad-rust-app/web-pages.json`; the CNC
entry starts without an address for you to fill in. After *Send to slicer* (or saving CAM G-code) a
button offers the machine's page. rCAD only opens the page: it never uploads or starts a print.
`rcad web [NAME | URL]` opens a page without the editor.

The viewer is a small separate program, `rcad-web` (WebKitGTK, Linux), in the release next to `rcad`;
it needs `libwebkit2gtk-4.1` (installed on most desktops; `sudo apt install libwebkit2gtk-4.1-0`).
Without it, on Windows and on macOS, pages open in the browser instead.

## The robot arm example

The arm at the top of this page is a full design done in rCAD: a 5-axis desktop arm with a
gear-coupled gripper, built by [`examples/robot-arm/parts.rhai`](examples/robot-arm/README.md). Its
plates and links are machined from 6061 in two or three setups (the second sides held in printed soft
jaws), the yoke and links were checked with FEA, the cover and gripper are printed in PETG, and the
Pico controller firmware homes the steppers and runs a pick-and-place cycle in the circuit simulator.

    mkdir out && rcad script examples/robot-arm/parts.rhai out

## Automation: Claude, MCP, scripting, Python

- **MCP server:** `rcad mcp` gives Claude Code (or any MCP client) tools for every part of the app,
  from sketches to toolpaths, FEA and PCBs. Add it with
  `claude mcp add --scope user rcad -- rcad mcp`, or use the repository's `.mcp.json`. See [AGENTS.md](AGENTS.md).
- **Tool scripts:** `rcad run script.json` runs a list of those tool calls with no window. Every file in
  [`examples/`](examples) is one, from a bracket with a PDF drawing to a CAM plate, an FEA bracket and
  the 555 blinker board.
- **Rhai scripting:** `rcad script file.rhai` runs a script on the same kernel: shapes, 2D regions and
  offsets, booleans, fillets on chosen edges, mass properties, ray casting and renders. See
  [SCRIPTING.md](SCRIPTING.md); [`examples/zerotorque/`](examples/zerotorque) builds a putter head,
  then machines and analyses it.
- **Python:** [`python/`](python/README.md) builds `cadrust`, bindings with a FreeCAD-style API,
  offscreen renders, STEP assemblies and finite elements.
- **Export:** STEP, IGES, STL, OBJ, PNG, G-code, and an interactive web page of an assembly whose
  slider and revolute mates move within their limits and whose motions and animations play. An assembly exports as STEP with its parts in
  place, or (File → Export → STEP as one body) with every part fused into a single solid.

## Install

Download a build for Linux or Windows from
[Releases](https://github.com/JonasMerrell/cad-rust-app/releases) (`rcad-<platform>`), unpack it and run
`rcad`. The archive also has `AGENTS.md`, `SCRIPTING.md`, `.mcp.json` and the examples.
On Linux, `./install.sh` in the unpacked folder adds rCAD with its icon to your app menu (`./install.sh --uninstall` removes it).

Or build from source:

    cargo build --release        # the first build compiles OpenCascade (about 20 minutes)
    ./target/release/rcad [part.json]

The web viewer is its own program: `cargo build --release -p rcad-web` (Linux; needs
`libwebkit2gtk-4.1-dev`, on Fedora `webkit2gtk4.1-devel`) puts `rcad-web` next to `rcad`.

`rcad --help` lists the command line modes and `rcad --version` prints the version. Settings, tools
and templates live in `~/.config/cad-rust-app/`.

## Controls

| | |
|---|---|
| Orbit / pan / zoom | right-drag / middle-drag or Shift+right-drag / wheel at the cursor |
| Start a feature | Shift+S sketch, Shift+E extrude, Shift+R revolve, Shift+F fillet, Shift+H hole |
| Views | 0–3, F to fit |
| General | M measure, T notes, P pencil (draw for Claude), S command search, Ctrl+L Claude, Ctrl+Z / Ctrl+Shift+Z undo/redo, Ctrl+S save |
| Sketch tools | L line, R rectangle, C circle, A arc, P point, D dimension, K trim, O offset, U project, Q construction, G grid snap, N normal-to |
| Sketch constraints | with a selection, I/H/V/T/E/M/X; Enter finishes, Esc steps back |

## Source layout

<details>
<summary>Where things are in <code>src/</code></summary>

| file | what |
|---|---|
| `src/app.rs` | app state, toolbar, feature tree, variables, status bar, undo/redo, files |
| `src/workspace.rs` | the document's tabs: Part Studios, Assemblies, Drawings, Manufacture, Simulation and PCB |
| `src/home.rs` | the start screen with recent documents |
| `src/theme.rs` | colours, fonts and the card style of the panels |
| `src/viewport.rs` | navigation, scene assembly, picking, measure, overlays |
| `src/notes.rs` | notes pinned to faces, and the pencil that draws on the model for Claude |
| `src/measure.rs` | the measure tool's numbers (sizes, min/centre distances, angles) and its window |
| `src/render.rs` | wgpu pipelines (shaded meshes, thick lines, points, section clipping) |
| `src/sketcher.rs` | sketch mode tools, constraints, dimensions |
| `src/sketch.rs` | sketch data model and constraint solver |
| `src/sketch_import.rs` | DXF and SVG drawings into sketches |
| `src/regions.rs` | closed-region detection (planar arrangement) |
| `src/palette.rs` | command search (S, / or Ctrl+K) |
| `src/dialog.rs` | feature dialog |
| `src/doc.rs` | document model (features, references, variables), JSON format |
| `src/kernel.rs` | feature evaluation on OpenCascade, meshing |
| `src/import.rs` | STEP and IGES import |
| `src/photogrammetry.rs`, `src/photo_mesh.rs`, `src/photo_ui.rs` | Scan from photos: runs COLMAP/OpenMVS, cleans, levels, scales and thins the mesh, and its window |
| `src/parasolid.rs` | Parasolid text (.x_t) reader, turned into STEP on import |
| `src/worker.rs` | kernel worker process protocol |
| `src/expr.rs` | expressions and units |
| `src/assembly.rs`, `src/asm_ui.rs` | assemblies, the mate solver and the Assembly tab |
| `src/asm_anim.rs`, `src/asm_anim_ui.rs` | motion sliders linked to mates, animation timelines and their sidebar section |
| `src/drawing.rs`, `src/drawing_ui.rs`, `src/drawing_export.rs` | drawings, the Drawing tab and PDF/DXF/SVG export |
| `src/web_export.rs`, `src/web_asm.rs` | interactive web page export |
| `src/web_pages.rs`, `crates/rcad-web` | machine web pages (Mainsail, the CNC) and the WebKitGTK viewer window |
| `src/stock_size.rs` | raw stock for a part: smallest box or cylinder around it, rounded up to standard metric or imperial plate and bar sizes |
| `src/stdparts.rs`, `src/stdparts_ui.rs` | standard parts library (dimension tables as custom feature scripts) and its window |
| `src/grabcad.rs` | GrabCAD search link, ZIP reading, recent downloads |
| `src/mcmaster.rs`, `src/mcmaster_ui.rs` | McMaster-Carr search link, download names, Product Information API (client certificate), the library tab |
| `src/cam.rs` | CAM model: tools, presets, operations, setups |
| `src/cam_paths.rs` | 2.5D toolpath generation (shadow slicing, offsets, holes) |
| `src/cam_3d.rs` | 3D toolpaths: drop cutter, adaptive, parallel, waterline, scallop, pencil, deburr |
| `src/cam_engrave.rs` | trace and V-carve along sketch curves |
| `src/cam_jaws.rs` | soft jaws: the pocket, the machining tab and the printed jaws |
| `src/cam_sim.rs` | heightmap simulator and collision checks |
| `src/cam_stock.rs` | leftover stock between operations and setups (rest machining, flipping) |
| `src/cam_post.rs` | G-code post processors |
| `src/cam_sheet.rs`, `src/cam_template.rs`, `src/cam_tool_import.rs` | setup sheets, operation templates, Fusion 360 tool import |
| `src/rcnc.rs` | sending G-code to the rcnc controller |
| `src/cam_ui.rs` | Manufacture tab |
| `src/fea.rs` | Simulation model (supports, loads, materials) and running a study |
| `src/fea_mesh.rs` | automatic tetrahedral meshing (isosurface stuffing, 10-node elements) |
| `src/fea_solve.rs` | linear elastic solver: static, modal (Lanczos) and transient (Newmark) |
| `src/fea_adv.rs`, `src/fea_adv_ui.rs` | Advanced mode on the crackh3d solver, periodic pairs |
| `src/fea_ui.rs` | Simulation tab |
| `src/pcb.rs` | PCB model: parts, schematic wires and labels, the netlist, board copper, ratsnest, copper pours and the design rule check |
| `src/pcb_lib.rs` | schematic symbols, footprints and the silkscreen stroke font |
| `src/pcb_route.rs` | the grid autorouter and automatic placement |
| `src/pcb_shove.rs` | push and shove for interactive routing, ported from KiCad's router (GPL-3.0-or-later notices kept) |
| `src/pcb_export.rs` | drawing lists for both views, Gerber/Excellon/BOM/CPL output and the 3D board Part Studio |
| `src/pcb_ui.rs` | PCB tab |
| `src/kicad_libs.rs`, `src/kicad_lib_ui.rs` | KiCad library download, index, search and loading; the symbol and footprint choosers |
| `src/kicad_legacy.rs` | KiCad 5 `.lib` symbol libraries (Digi-Key's KiCad library) read as `.kicad_sym` trees |
| `src/digikey.rs`, `src/digikey_ui.rs` | Digi-Key API client and CSV import, products to parts, the PCB tab's Digi-Key section |
| `src/circuit.rs` | circuit simulation setup, part models by value, the circuit built from the schematic, results and measurements |
| `src/circuit_solve.rs` | the circuit solver: MNA with Newton-Raphson, variable-step BDF2 transient with events and an external pin driver, AC sweep |
| `src/circuit_mcu.rs` | the Raspberry Pi Pico board in a circuit and its firmware running alongside the transient |
| `src/circuit_mech.rs` | motors, steppers and their drivers, servos and sensors linked to assembly mates, and the mechanism running alongside the transient |
| `src/mcu_cm0.rs` / `src/mcu_rp2040.rs` / `src/mcu_rom.rs` | the Cortex-M0+ core, the RP2040 (memory, peripherals, firmware files) and its boot ROM re-implemented |
| `src/circuit_wave.rs` / `src/circuit_wave_ui.rs` | arbitrary source waveforms (expressions of t, CSV to PWL) and the source waveform editor |
| `src/circuit_plot.rs` / `src/circuit_ui.rs` | waveform plots; the PCB tab's Simulate view |
| `src/agent.rs` | headless tool interface: MCP server, `run` scripts, and the tools the Claude panel uses |
| `src/agent_schema.rs` | the tools' argument schemas and the check that holds calls to them |
| `src/agent_query.rs` | mass properties, point classification and ray casting for the agent tools (run in the kernel worker) |
| `src/claude.rs` | Claude Messages API client and the tool loop that runs on a background thread |
| `src/claude_ui.rs` | Claude chat panel |
| `src/script_api.rs` | headless scripting API (shapes, topology, queries, files) |
| `src/script_num.rs` | scripting numerics, ray casting, accessibility and renders |
| `crates/` | vendored `opencascade`/`opencascade-sys` bindings (internals made public) and the crackh3d FE solver |
| `tools/gui/` | headless Xvfb rig for screenshots |
| `ref/` | material extracted from the original HTML app |

</details>

## License

Copyright (C) 2026 Jonas Merrell.

rCAD is licensed under the [GNU Affero General Public License v3.0 only](LICENSE)
(`AGPL-3.0-only`). You may use, modify and redistribute it, but if you distribute it, or
let people use a modified version over a network, you must make the complete corresponding
source available under the same license.

The exceptions are the vendored
`crates/opencascade` and `crates/opencascade-sys` bindings, which keep their original
LGPL-2.1 license. The app also links [Open CASCADE Technology](https://dev.opencascade.org/),
which is LGPL-2.1 with an additional exception; anyone distributing binaries of the app
must meet the LGPL terms for those parts (for example by pointing to their source and
allowing them to be replaced).
