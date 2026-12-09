# Using rCAD from an AI agent

rCAD has a headless interface with the same modelling kernel as the editor.
The program is `rcad` (`target/release/rcad` when built from source).
`rcad --help` lists the commands and `rcad --version` prints the version.
Agents can drive it in two ways:

- **MCP server** (`rcad mcp`): a Model Context Protocol server on stdio.
- **Script runner** (`rcad run script.json`): runs a JSON list of tool calls
  and prints one JSON result per line. This suits agents without MCP and CI.
  A failed step prints an `error` and makes the exit status 1; with
  `rcad run --stop-on-error script.json` the run stops at the first one.
  For long scripts, `--defer` builds the Part Studio only before a call that
  reads the geometry (list_geometry, render, set_parts, a sketch on a plane
  made from a face or edge, …) and at the end, printed as a step with tool `(build)`, instead
  of after every call; `--no-parts` leaves the parts list out of each result
  (`part_count` instead). Over MCP the `batch` tool does the same for a list
  of calls.

Files saved with `save_document` open in the GUI (`rcad part.json`).

## Updates while an agent is connected

`rcad mcp` watches the file it was started from (`rcad` on PATH, through its
symlinks). When that is replaced by a new build (the nightly installed over it),
the server moves onto it between calls: once the new file has been left alone
for 3 s and `rcad --version` runs, it hands over the open document (with its
unsaved changes, path, remote revision and active Part Studio) and what the
client sent at `initialize`, stops its kernel worker and execs the new build on
the same pipes. The next tool result carries `rcad_updated` (e.g. `rcad updated
0.14.0-nightly.20261207+3cc855e → 0.14.0-nightly.20261208+… between calls;
part.json reopened with its unsaved changes`), and `describe` gives
`rcad_version`. A new file that doesn't run is not tried again until it changes
once more (one warning on stderr). `RCAD_MCP_NO_RESTART=1` turns this off; on
Windows it is off.

## Setup

Claude Code (user-wide):

    claude mcp add --scope user rcad -- rcad mcp

Or use the `.mcp.json` in the repository (and in the release archive, next to
the program), which Claude Code picks up when it runs in that folder; it starts
`rcad mcp`, so put the program on your PATH (or edit the command). Other MCP clients start the same command
(`rcad mcp`, transport stdio).

## Conventions

- Positions (sketch points, refs) are millimetres. Feature values such as
  `depth` are expressions in document units (mm by default) and may use
  variables, e.g. `"w / 2"`.
- Every change rebuilds the model. Results report each part's volume, area,
  bounding box and centroid, plus any feature errors.
- Geometry is referenced by refs: JSON objects such as
  `{"kind": "face", "point": [x, y, z], "normal": [nx, ny, nz]}` or
  `{"kind": "edge", "point": [x, y, z]}`. `list_geometry` returns ready-made
  refs for every face and edge; `sketch_info` returns refs for every region.
- `render` returns a PNG, so agents can check their work visually.
- Everything the tools make is a feature in the Part Studio's feature tree, so a
  saved document opens in the editor with each sketch and feature editable. To
  make sizes editable too, set variables and dimension sketches: give a
  `sketch_add` item `dims` (`true` dimensions it as drawn, or expressions such
  as `{"width": "w", "height": "h"}` that also resize it), or add dimensions
  with `sketch_constrain`. Feature values (`depth`, `radius`, …) are
  expressions, so `"t"` ties a depth to a variable. Prefer native features to
  `define_custom_feature` and `import_file`, which are one entry each.
- Sketch points at the same position are merged automatically, so chains of
  items connect without extra constraints.
- Coplanar faces and collinear edges are merged after each operation, and
  fillet/chamfer errors name the edges that failed.
- Fillet and chamfer `edges` take face refs as well as edge refs: a face stands
  for all of its edges (not a cylinder's seam), found again at each rebuild, so
  `{"kind": "face", "point": [30, 20, 10], "normal": [0, 0, 1]}` chamfers the
  whole top outline and still does after the sketch changes.
- Arguments are checked against each tool's schema (`tools/list`): an unknown
  argument, feature param, sketch item key or constraint key, a value outside
  a fixed set (views, formats, kinds), a sketch id that doesn't exist or a
  negative radius is an error that says what was meant, e.g.
  `extrude has no param 'dept'; did you mean 'depth'?`. `feature_defaults`
  gives any feature kind's params and their defaults.
- A feature the kernel doesn't finish within 300 s (`RCAD_FEATURE_TIMEOUT`,
  in seconds; 0 for no limit) is stopped: it fails with an error saying so and
  stays skipped until it or what it depends on changes, and the script carries
  on. The kernel worker process ends with the program that started it.
- A call that leaves a feature failing (a fillet too big for its edge, say)
  keeps it, as the editor does, but its result has `"ok": false` and
  `new_errors`, MCP marks it `isError`, and `run` counts the step as failed.
  Pass `"rollback": true` to undo the whole call instead. A call that fails
  outright changes nothing.
- Output paths are relative to the working directory, and missing folders are
  created. Input files (`import_file`, `open_document`, images) given as
  relative paths are looked for in the working directory and then, for `run`,
  next to the script. Errors about files name the path.
- Results are compact JSON; `describe` shows an imported file's size and hash
  instead of its contents.

## Documents on another computer

The editor can pair with the rCAD receiver on another computer on the network
(netdash's `rcad-capture-receiver`, the service the phone app uses): the start
screen's tab for that computer (also *File → Open from another computer…*) takes
its pairing link, or its address and token, and keeps them in
`~/.config/cad-rust-app/remote.json`; it then shows that computer's files as a tree
of folders, projects, documents and their other files (drawings, exports), which
can be saved here. A document opened
from there is downloaded with its chats into a working copy in the user cache
(`<cache>/cad-rust-app/remote/<host>/…`), and every save sends it back. A save
made against a copy that changed over there since (a phone chat, another
computer) is refused, and the editor offers to reload theirs, keep mine, or
save mine as a copy beside it.

Agents use the same pairing (made in the editor):

```json
{"tool": "open_document", "args": {"remote": "bracket-example/bracket.json"}}
{"tool": "save_document", "args": {}}
```

`remote` is the document's path on that computer as listed, with the folders
its project is kept in (`Tool rack/Lock rings/softjaw.json`; the project and
file alone, `Lock rings/softjaw.json`, finds it too), or its id; an unknown one
is an error listing what is there.
`save_document` without a path writes the working copy and sends it back; if
the remote copy changed since it was opened the call fails and says so (open it
again to take theirs, or pass `"overwrite_remote": true` to replace theirs).

## Showing a design to the user

When you design a model, part or assembly for someone, show it to them with
rCAD's own interactive web viewer (`export_web`), not a viewer page you write
yourself (three.js, model-viewer, a VTK or matplotlib render passed off as the
3D view, …). The page is the same viewer the editor's *File → Export web
viewer (HTML)* writes: orbit, zoom, section planes, part list and details,
ghosting by material, and for an assembly its mates moving within their
limits, explode steps and `assembly_animation` motions. PNGs from `render`
or `render_assembly` are fine next to it as quick pictures, but the
interactive page is what you hand over.

Headless, it is one tool call at the end of the script (or MCP session):

```json
{"tool": "export_web", "args": {"path": "out/bracket.html"}}
```

- No `assembly`: the parts of a Part Studio (`studio`, default the active one).
- `"assembly": 0` (an index): that assembly, with its mates and animations.
- `inline` (default `true`) gives one self-contained `.html`; `false` writes a
  `.json` and `.bin` beside it, which must then be served over http.

The page loads three.js from cdn.jsdelivr.net, so it needs a network
connection to open; the model itself is inside the file.

A model made outside rCAD (CadQuery, OpenSCAD, a STEP from elsewhere) is
shown the same way: import it, then export the page.

```json
[
  {"tool": "new_document", "args": {}},
  {"tool": "import_file", "args": {"path": "tray.step"}},
  {"tool": "export_web", "args": {"path": "tray.html"}}
]
```

    rcad run show.json

For a Simulation tab the matching page is `export_simulation_web`. For machining work the matching pages are `export_cam_simulation` (toolpath
playback, or with `detail` the high-detail result: the surface coloured by deviation from the design or by
operation, tap to read µm) and `export_setup_sheet`.

## Tools

| tool | what it does |
|---|---|
| `new_document` / `open_document` / `save_document` | manage the document (`.json`); `open_document` `remote` opens one kept on another computer (see below) |
| `describe` | features with full params, variables, parts, errors |
| `set_variable` | create or change a variable |
| `set_rollback` | move the rollback bar: build only the first `at` features (null: all); describe gives `rollback` |
| `create_sketch` | sketch on `top`, `front`, `right` or a planar face ref |
| `sketch_add` | points, lines, polylines, rectangles, circles, arcs, ellipses, splines, polygons, text |
| `sketch_constrain` | geometric constraints and dimensions (values can be expressions) |
| `sketch_info` | points, curves, degrees of freedom, regions |
| `add_feature` / `edit_feature` / `delete_feature` | extrude, revolve, sweep, loft, fillet, chamfer, shell, hole, draft, thicken, rib, moveFace, deleteFace, helix, plane, linear/circular/curve/sketch-point patterns, mirror, boolean, split, transform, deleteBody, sheetMetal, heal |
| `import_file` | bring in STEP, Parasolid .x_t, IGES (exact solids), STL or OBJ (meshes become solids with merged flat faces); stored in the document. DXF and SVG drawings go into a sketch (new, or `sketch_id`) |
| `scan_photos` | photogrammetry: a folder of photos (or a capture-app session) becomes a mesh reference body, via COLMAP and OpenMVS (installed separately); table cut away, stood on XY, scaled from a reference block, two ruler clicks or a number; takes minutes |
| `printability` / `send_to_slicer` | overhang and thin-wall check; slice the parts with `orca-slice` (OrcaSlicer fork + SimpleCore presets) and get the G-code path, time and grams; it never uploads or prints |
| `set_part` / `set_parts` / `add_decal` | part name, colour, material, finish, hidden (one part, or a list with one rebuild); the names show in `describe` and every result; images on faces |
| `feature_defaults` | a feature kind's params with their defaults (no kind: the list of kinds) |
| `stock_size` | the raw stock each part is machined from: smallest standard plate, flat/square bar or round bar with allowances (set_part `stock` changes how) |
| `mass_properties` | exact volume, mass, centre of gravity and inertia tensor of each part (from its material, or a material/density for all) and of all of them together |
| `ray_cast` / `classify_points` | surface crossings along rays; whether points are in, on or out of the parts |
| `list_geometry` | faces and edges with refs, normals, lengths, circle centres; filter by type, box, normal or planar |
| `render` | shaded PNG from any standard or iso view (`iso_front_left`, `iso_back_right`, …) or a `direction`; sketches used by features are hidden unless `sketches: "all"` |
| `export` | STEP, IGES, STL (binary unless `ascii: true`), OBJ; with `assembly`, that assembly as STEP, and `single_body: true` fuses its parts into one solid (falls back to one compound, with a `note`) |
| `define_custom_feature` | scripted feature types (Rhai): parameters + selection in, solids out; use with `add_feature` kind `custom` |
| `new_part_studio` / `switch_part_studio` | more Part Studios in one document (e.g. one per part) |
| `create_assembly` / `assembly_insert` | assemblies of parts, or of other assemblies as rigid sub-assemblies |
| `list_standard_parts` / `insert_standard_part` | ISO/DIN screws, nuts, washers, pins, shafts, bearings, NEMA steppers and T-slot extrusions, built parametrically in a "Standard parts" Part Studio and inserted into an assembly |
| `assembly_mate` / `assembly_relation` / `assembly_move` | mates (fastened, revolute, slider, cylindrical, planar, ball) picked by a point on a face or edge; gear/rack/screw relations |
| `assembly_group` | group instances so they move as one rigid body (mates on any member move the group, a fixed member holds it); ungroup or remove members |
| `assembly_info` / `render_assembly` / `assembly_explode` | poses, BOM, interference check; shaded and exploded renders |
| `assembly_animation` | motion sliders linked to mates (one slider moving several joints at ratios or in sequence, or driving other motions) and timelines of them; pose at a slider position or time, render frames; they play in `export_web` pages too |
| `simulate_gcode` | run a 3D printer's G-code on its own assembly through its Klipper config and macros (homing, probe, Z tilt, bed mesh, Trad Rack toolchanges, arcs, offsets): every move swept exactly for parts colliding, the toolhead or gantry hitting the part being printed (non-planar), mates driven past their limits, Klipper's own errors; print time; PNGs of each problem. See docs/gcode-simulation.md |
| `note` | pin a note to a face of a Part Studio (add with a point and text), or edit / delete one; the user's notes come with every request and describe lists them |
| `export_web` | an interactive 3D page (.html, opens in a browser) of an assembly, its slider/cylindrical/revolute mates moving within their limits and gear/rack relations following, or of a Part Studio's parts; `max_triangles` thins the meshes for phones and very big assemblies |
| `create_drawing` / `drawing_add` / `drawing_info` / `render_drawing` | Drawing tabs: views, auto or explicit dimensions (linear, radius, diameter, angle), notes, GD&T frames and datums, BOM tables, more sheets |
| `export_drawing` | PDF (all sheets)/SVG/DXF/PNG of a Drawing tab, or a quick four-view sheet of the active Part Studio |
| `create_cam` / `edit_cam` | Manufacture tabs (setups): Part Studio, bodies, up direction (`orient`, plus a 3+2 `tilt`, or an `axis` to point at the spindle), `min_rpm` for high-speed spindles, stock margins or size, material, work zero, clearance, post, machine preset or limits, `arcs`, `fixtures` (clamp boxes the toolpaths lift over), `probe` (touch plate or tool setter after each tool change), `post_text` (your own start, tool-change and end G-code), `rcnc` (for the rcnc post: `require_guard`, `record_audio`, `speed_dwell` (3 s in air after each speed change by default), a `stock_note` line, and `vise` left/right for Find stock from rcnc's saved vise location, `VISE=` with `JAWAT=` from the fixed-jaw fixture), `vise` (`station` of the machine model's vise, optional `width`, `shim` and `shims`: the jaws and shims become fixtures, `on_table`, fixture clearance and rcnc `VISE=` follow, and the simulation closes the model's moving jaw on the work), `coolant` (auto: flood on metal), `save_machine` (keep the machine settings for new setups, which otherwise start from the document's last setup); `follows` starts a setup from the stock an earlier one leaves (the part re-clamped another side up); `feed_schedule` (and per op in `cam_op`) sets roughing feeds move by move from the simulated cut to a power target (docs/cutting-model.md, Feed scheduling) |
| `cam_tool_library` / `cam_tool` | search the preset tool library; add a preset or a tool by kind with overrides (including a holder preset or outline), edit or delete tools |
| `import_tool_library` | import a Fusion 360 tool library (.json or .tools) or a tools.json into My tools, optionally adding every tool to a setup |
| `cam_soft_jaws` | hold a setup's part in soft jaws shaped to it (grip depth, gap, clearance, blank size, cutter); they act as fixtures, `machine_jaws` makes the tab that cuts the pocket in the blanks, or with `printed` the jaws (or with `one_piece` one block that sits on the vise bed, split by a slit with rounded ends) go to a Part Studio (`print_jaws`) and `export_step` writes them for the slicer; `mount` adds screw holes and the vise around them (`gen3_insert_bar`, `top_jaw`, or your own hole pattern) |
| `export_setup_sheet` | save an HTML setup sheet for the operator: stock, work zero, fixtures, setup pictures (iso with the vise, top and front with stock sizes), tool drawings, a toolpath picture per operation and the simulation result |
| `export_cam_simulation` | save the simulation as a self-contained HTML page that plays the toolpaths back in a browser: stock being cut, tool and holder, toolpath, fixtures, part and the machine moving with the axes; play, speed, time line with operations and problems, step move by move. With `detail` (as `simulate_cam` `detail`) the page is the high-detail result instead: the surface shaded to read the finish, coloured by deviation in µm or by operation, tap a spot to read it, the worst faces to go to |
| `plan_part_job` | the standard two-station part job (op 1 from the raw blank in one vise station, op 2 flipped in the other, one job with first/cycle/last programs): from the part, the measured blank, its material and the carrier's locating bores it makes both setups and the standard operations (Find stock from the saved vise location, facing, power-budget adaptive roughing in laps, the whole side profile in one finishing pass, carrier bores, edge breaks; op 2: a stop to blow the bores out, Find bores, facing, the band rough, the seam chamfer), checks where the op 1 / op 2 seam falls, takes the part's own operations as `extra`, overrides (`ops`) and `skip`, adds everything with `build: false` and returns the exact steps; see docs/part-job.md |
| `cam_template` | list, save, apply or delete operation templates (operations and their tools, without part-specific heights and picks) |
| `cam_op` / `cam_info` | add, edit, reorder or delete operations (2.5D, plus 3D adaptive, parallel, waterline, scallop, pencil and deburr, and trace / vcarve on the Part Studio's `sketches`; a 3D finish's `boundary` sketches keep its tool centre inside them; `rest` to cut only what is left); toolpath stats, cycle time and warnings |
| `cam_machine` | the mill's own geometry: `import` a STEP assembly of the machine (parts named "X axis", "Base", … are put on those axes; the spindle, table and travel are guessed), fix what carries each part (`carriers`), `rides`, `travel`, `spindle`, `table`, `holders`, `vise` (its stations: fixed jaw face and side, ledge height, grip, the moving jaw's parts and the grid they move on), `move` (parts out of place in the CAD); `cam` makes it that setup's machine with `on_table` placing the work on the table |
| `simulate_cam` / `render_cam` | material removal simulation with crash detection and the cycle time split into cutting, air cutting, rapids and between operations (`air_time`; rapids into stock, shank/holder hits, gouges; with a machine model also the head, column and table against each other, the stock, the part and the fixtures, the tool against the table, and moves beyond the travel; a chamfer pass wider than the machine's `max_chamfer_cut`, 0.75 mm by default), optional PNG; toolpath render. `simulate_cam` `detail` is the high-detail simulation instead: what the setup and those it follows leave, every move swept exactly, in a `box` at micrometres, compared with the design (largest cut-in and stock left, where and by which operation, per-face deviation in µm; PNG coloured by deviation or operation); `verify_gcode` `detail` does the same on a posted program; see docs/hd-simulation.md |
| `export_gcode` | G-code for GRBL, LinuxCNC, Fanuc or Mach3 |
| `compare_gcode` | two G-code files side by side, operation by operation (paired by work offset and name): identical, same path with other moves or feeds, or how far the cutting paths stray from each other and where; plus the tool changes, speeds, dwells, stops, messages and `(RCNC …)` probing lines that differ, and the header (tools, stick-outs, stations). For checking a re-post against the program that was cut |
| `create_simulation` / `edit_simulation` | Simulation tabs: linear elastic static, modal or transient analysis with a material (or each part's own, bonded where parts touch), `loss_factors`, element size, Fixed/Roller supports and Force/Pressure/Gravity loads on face refs (`at` and `radius` for a small impact patch); with no supports, modal and transient are free-free. `analysis: "flow"` with `flow` is a CFD study of air or water (GPU lattice Boltzmann, docs/cfd.md): `external` (a wind tunnel round the parts at `wind`) or `internal` (inside them: close each opening with a lid and pick its inner face), openings on face refs (velocity, flow rate, pressure outlet, fan curve); solve gives the flow through each opening, forces (drag), the fastest speed; `render_simulation` draws speed or pressure slices; results are kept on disk |
| `solve_simulation` / `render_simulation` | mesh and solve: max stress, deflection, factor of safety, reactions; natural frequencies, each mode's loss factor and 60 dB decay time; peak response over time; colour-map PNG on the deformed shape. Progress goes to stderr. Support and load faces are checked when the simulation is created or edited |
| `export_simulation_web` | save a Simulation tab's result as a self-contained HTML page: the part coloured by stress, displacement or factor of safety with a deformation slider, mode shapes swinging, a transient response playing over time, tap to read a value |
| `create_pcb` / `pcb_edit` | PCB tabs: a schematic and a two-layer board (size or outline, thickness, mask colour, design rules); `pcb_edit` also places parts (`at`, `rot`, `side`), adds schematic wires and labels, mounting holes and copper pours, clears routing and lays parts out (`auto_place`) |
| `pcb_add_parts` / `pcb_connect` | parts from the symbol library with their footprints; nets by pin (`{"GND": ["U1.1", "C1.2"]}`, pins by number or by name), drawn as wire stubs with labels and power/ground ports |
| `pcb_route` / `check_pcb` | the autorouter (two layers, vias) or tracks and vias by hand; the design rule check |
| `pcb_traces` | the trace solver: per net, track resistance and voltage drop, IPC-2221 heating and the width its current needs, impedance and the width its target needs; or a calculator for one track (current capacity, rise, resistance, microstrip/stripline Z0 and differential impedance, widths for a target). `pcb_edit` `copper_oz`, `er` and `rules.temp_rise` set the stackup and heating rule |
| `pcb_info` / `render_pcb` | parts with their pads, positions and nets, the netlist and airwires; PNG of the board or the schematic |
| `digikey_search` / `pcb_digikey` | Digi-Key parts: search by part number or keywords (the user's Digi-Key API client ID and secret, set in the PCB tab), or a CSV downloaded from digikey.com (`csv`); fill a part (or add a new one) with its value, footprint, MPN, manufacturer, description, datasheet, Digi-Key number and BOM fields. `pcb_edit` parts also take `manufacturer`, `description`, `datasheet`, `digikey`, `fields`, `sim` (model parameter overrides, listed per part by `pcb_info`) and `no_sim` |
| `kicad_search` | KiCad's official libraries (about 23,000 symbols, 15,000 footprints, STEP models; CC-BY-SA 4.0 with a design exception, downloaded into `~/.cache/cad-rust-app/kicad` on first use, or an installed KiCad's, or `RCAD_KICAD_DIR`): search symbols (`power` for power symbols) or footprints (`kind: "footprint"`, `for_symbol` keeps those its filters and pin count accept). `pcb_add_parts` takes a KiCad key as `symbol` ("Regulator_Linear:AMS1117-3.3") and loads it with its footprint; `footprint` can be a KiCad "Lib:Name" there and in `pcb_edit`. `pcb_3d` uses the footprints' STEP models |
| `export_pcb` / `pcb_3d` | Gerber and drill ZIP with BOM and pick-and-place CSVs; a Part Studio of the board and part bodies for assemblies and STEP |
| `pcb_sim_setup` / `simulate_pcb` | circuit simulation of the schematic: sources (default a DC supply per power port, by name), ground, pressed switches, probes; DC operating point (net voltages, part currents and power), transient (min/max/average/RMS, period, frequency, duty per probe) or AC sweep (gain, −3 dB points), with a plot PNG and CSV. Part models come from their values (see `pcb_sim_setup`). A Raspberry Pi Pico (symbol `PICO`, pins by name like `U1.GP15`) runs the firmware given in `pcb_sim_setup` `mcus` during transients; `simulate_pcb` returns its serial output with times, notes and pin states, and `V(U1.GP0)` … `V(U1.GP29)` probe its GPIOs. `pcb_sim_setup` `links` ties a DC motor (`M`), servo (`SERVO`), potentiometer (`RV`), limit switch (`SW`) or encoder (`ENC`) to an assembly mate: transients then turn the mate (probe `POS(M1)`, `RPM(M1)`), report `mechanism` and `mates_moved`, and `pose_assembly_at` leaves the assembly posed at a time for `render_assembly` |

The tool descriptions returned by `tools/list` give the full argument formats,
with a description, type and (where there is a fixed set) the allowed values of
every argument.

## Assemblies and drawings

`save_document` writes every tab, so an agent can build Part Studios, an
assembly and a drawing and hand the file to the GUI. Mate sides are given as
`{"instance": id, "face": [x, y, z]}` (or `"edge"`) with a point on the part in
its own coordinates, the same numbers `list_geometry` reports. A cylindrical
face or circular edge mates on its axis. `drawing_info` lists each view's
corner points, straight lines and circles in view coordinates, ready to pass to
`dimension` items. Dimensions and mate connectors remember the model edge or
face they were placed on and follow it when the Part Studio is rebuilt; a
dimension whose edge is gone is shown as dangling, a mate as failed.
`examples/assembly-drawing.json` walks through all of it, and
`examples/cam-plate.json` machines a plate (face, pocket, drill, thread mill,
chamfer, contour with tabs), simulates it and writes G-code.
`examples/cam-3d.json` does the same for a filleted mould block with 3D ops
(adaptive roughing, parallel and waterline finishing, deburr).
`examples/cam-setups.json` machines a part from both sides: rest roughing with a
smaller tool, pencil clean-up of the pocket's fillets, then a second setup that
flips the part and starts from the stock the first one left.
`examples/cam-engrave.json` V-carves text from a sketch into a plate and traces
a border and a line drawing from another sketch.
`examples/pico-dimmer.json` runs firmware on a Raspberry Pi Pico in a circuit: it
reads a divider on the ADC, dims an LED with PWM and prints the reading, and the
transient shows the LED current and the filtered PWM.
`examples/pico-arm.json` links a motor, limit switch, potentiometer and servo to an
assembly's mates: the Pico runs the arm to its limit switch, then sweeps the servo, and
the assembly is rendered where the arm was a quarter of a second in.

## Example

`examples/bracket.json` builds a plate whose width is the variable `w`, with a
hole and a fillet, renders it, and exports STEP, a PDF drawing and the document into the
working directory:

    rcad run examples/bracket.json

```json
[
  {"tool": "new_document", "args": {"units": "mm"}},
  {"tool": "set_variable", "args": {"name": "w", "expr": "60"}},
  {"tool": "create_sketch", "args": {"plane": "top"}},
  {"tool": "sketch_add", "args": {"sketch_id": 1, "items": [
    {"type": "rect", "corner1": [0, 0], "corner2": [60, 40]},
    {"type": "circle", "center": [30, 20], "radius": 6}
  ]}},
  {"tool": "sketch_constrain", "args": {"sketch_id": 1, "constraints": [
    {"type": "length", "l": 5, "value": "w"},
    {"type": "diameter", "c": 10, "value": 12}
  ]}},
  {"tool": "add_feature", "args": {"kind": "extrude", "params": {"profiles": [{"sketch": 1}], "depth": 8}}},
  {"tool": "list_geometry", "args": {}},
  {"tool": "add_feature", "args": {"kind": "fillet", "params": {"edges": [{"kind": "edge", "point": [60, 20, 8]}], "radius": 3}}},
  {"tool": "render", "args": {"view": "iso", "path": "bracket.png"}},
  {"tool": "export", "args": {"format": "step", "path": "bracket.step"}},
  {"tool": "export_drawing", "args": {"path": "bracket.pdf", "title": "Bracket"}},
  {"tool": "save_document", "args": {"path": "bracket-part.json"}}
]
```

`{"sketch": 1}` as a profile means every region of sketch 1 except holes, so the
circle becomes a hole. The rectangle's lines are ids 5 to 8 and the circle is 10
(the `created` ids of `sketch_add`), which the constraints use.
