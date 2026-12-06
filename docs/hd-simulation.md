# High-detail CAM simulation

`simulate_cam` with `detail` shows what a setup, and the setups it follows, leave of the stock to the
micrometre, and compares it with the design part. It is for judging how the part comes out: fillets,
chamfers, engraving, scallops, thin walls, and the second setup's cuts on the first one's sides. The
stock simulation (`simulate_cam` without `detail`, `verify_gcode`, the export gate and the feed
schedule) is unchanged and still makes the crash, gouge and load checks.

```json
{"tool": "simulate_cam", "args": {"cam": 1, "detail": {}, "path": "whole.png"}}
{"tool": "simulate_cam", "args": {"cam": 1, "detail": {"box": {"min": [3, 4, -5], "max": [8, 9, -0.4]}, "range": 0.02}, "path": "corner.png", "view": "iso_back_right"}}
```

- `box`: the region in this setup's work coordinates (default the whole stock). `cell`: the grid spacing in
  mm, by default chosen for about 3 million triangles over the box: about 0.1–0.15 mm for a whole 80–100 mm
  part and about 0.01 mm for a 5 mm box.
- `upto_operation`: the stock as it is when that operation of this setup starts.
- `colour`: the picture coloured by `deviation` (blue: stock left on, white: on size, red: cut in; `range` mm at
  full colour, default 0.05) or by the `operation` that cut each surface. The box's own faces, where it cuts
  through material, are grey.
- The result: `largest_gouge` (µm, where, the operation and the face), `most_stock_left`, `overall` (the
  share of the design's area cut in, within 10 µm, within 50 µm and with more stock than that), and the faces
  worst first with their least, most, mean and RMS deviation in µm. Cuts by chamfer, deburr, trace, V-carve,
  tap and thread operations are `intended_cut_um`, not gouges. Positions are in work coordinates.

## As a web page

`export_cam_simulation` with `detail` (the same `box`, `cell`, `upto_operation`, `spacing`, `range` and
`colour`) writes the result as one self-contained `.html` page instead of the toolpath playback, and returns
the same summary:

```json
{"tool": "export_cam_simulation", "args": {"cam": 1, "detail": {}, "path": "car-hd.html"}}
{"tool": "export_cam_simulation", "args": {"cam": 0, "detail": {"box": {"min": [3, 4, -5], "max": [8, 9, -0.4]}, "range": 0.02}, "path": "corner.html"}}
```

The page shows the surface at the same detail as the pictures (about 1.5 million triangles, 6–14 MB), lit
with a raking light so scallops and steps show. It has three colourings: *Finish* (plain metal, for reading
the surface), *Deviation* (blue left on, red cut in, with a slider for the µm at full colour) and *Operation*
(with a key). Tapping a spot reads its deviation in µm, the operation that cut it and where it is in work
coordinates. Double-clicking orbits round that spot. The summary panel shows the largest cut-in and the most
stock left, the share of the design within 10 and 50 µm, and the faces worst first; tapping one of them goes
there. *Playback* (the page opens on it) shows the whole job's cuts happening, every setup of the chain one after
the other: the moves are swept again in the browser,
on the GPU (WebGL2), in order, into a height map over the box (1024, 2048 or 4096 pixels along its longer side:
50 µm on a 100 mm part, 8 µm in a 16 mm box at 2048). Each move draws its footprint and every pixel takes the
lowest its cutter's surface reaches there over the whole move, with the same envelope as the simulation, so
the scallops, steps and rounds come out as they are cut. The colour target keeps which move cut each pixel, for
the operation colours and the last moments' cuts, which glow orange. The map starts from the stock the setup
gets: the stock box for the first, and for each one after it the top of what the setups before left, worked out
by the simulation. When a setup ends the next one starts on its own map, turned over as it is clamped, in the
same place on the screen; the time line runs through all of them (a gap between setups) and says which setup is
playing. Only the setup on show keeps its map, so 4096 (and 8192, where the graphics card takes it) stay usable
on long jobs. Playing on runs
only the moves since the last frame; going back starts again from the stock. The tool's cutting end moves with
it, and the time line shows the operations, the time and the move. Playback is as the spindle sees the setup (a
height map), so it doesn't show undercuts, which the result does. The data is gzipped inside the page and unpacked by the browser (`DecompressionStream`), and three.js
comes from cdn.jsdelivr.net.

## In the editor

The Manufacture tab's **High detail** button (next to *Simulate*; also in the command palette) shows the same
result in the view, for the open setup and the setups it follows. It runs in the background once the
toolpaths are made, and again when the setup changes (the last result stays up while the new one runs).
The card at the right has:

- *Finish*, *Deviation* and *Operation* colourings; for deviation a slider for the µm at full colour and the
  colour key, for operations the key of every operation in the chain.
- *Up to*: a slider over this setup's operations, to see the part before or after any of them.
- *Zoom box…*: drag a rectangle over the view and the simulation runs again in that region (through its whole
  depth) at a finer grid, about 2 million triangles over the box, so a 5 mm corner comes out at 10–15 µm.
  *Whole part* goes back.
- Clicking the surface reads it: the deviation in µm, the operation that cut it and the spot in work
  coordinates.
- The largest cut-in, the most stock left, the share of the design within 10 and 50 µm, and the worst faces;
  clicking one goes there and marks it.
- *Play* writes that page to a temporary file and opens it in the browser on its playback: every setup of
  the chain cut one after the other, swept at micrometres on the graphics card.
- *Save as web page…* writes the page described above, with the colouring and range picked.

## The posted program

`verify_gcode` with `detail` runs the same simulation on a program as it was posted (or edited since),
instead of on the toolpaths the setup makes now. Its moves are read back with each arc (G2/G3) cut into
lines within 0.2 µm of it, so the post's arc fitting and its rounding to the micrometre show. A job's program
(several stations) is split at its station switches, and every setup of the chain that the program runs is
read from it. The setups before that aren't in the program are swept from their toolpaths. `from_program` in
the result lists which setups came from the program. `picture` saves the PNG and `page` saves the web page.
The stamp isn't checked here (`stamp_clean` only says what it says); `verify_gcode` without `detail` makes that
check.

```json
{"tool": "verify_gcode", "args": {"cam": 0, "path": "op1.nc", "detail": {}, "picture": "op1-posted.png"}}
{"tool": "verify_gcode", "args": {"cam": 1, "path": "car-job.nc", "detail": {"box": {"min": [-8, -30, 4], "max": [8, -14, 12]}}, "page": "roof-posted.html"}}
```

On the bench jobs the posted programs leave what their toolpaths leave, to within a micrometre or so:

| job | from the toolpaths | from the posted program |
|---|---|---|
| Eclipse car op 1 (rcnc post, arcs) | 19 437 moves, largest cut-in 1.0 µm, 43.3 % within 10 µm, 2.6 s | 71 634 moves, 0.5 µm, 41.8 %, 3.2 s |
| Eclipse car op 1 + op 2, both from the job's program | largest cut-in 2.4 µm, 85.3 % within 10 µm | 145 791 moves, 3.3 µm, 84.3 %, 4.6 s |
| 30 × 20 part, LinuxCNC post | largest cut-in 1.7 µm, 60.1 % within 10 µm | 22 683 moves, 2.0 µm, 60.1 %, 2.3 s |
| its pocket corner, 5 mm box | 2.1 µm | 2.4 µm |

What a machine adds on top isn't simulated: its path blending (LinuxCNC's `G64 P0.01` in the program's
header lets it round corners by up to 10 µm, and the rcnc post's `G64` without P blends as the controller
chooses), servo following error, and the tool's runout and deflection.

## How it works

Each setup cuts along its own spindle axis. Over a grid in that setup's frame (`cam_hd::envelope_cpu`)
every grid point gets the lowest that any move's swept cutter reaches there, and the move that does it. This
is the continuous sweep of the tool along the move (`Cutter::envelope`): the least, over the whole move, of the
tip's height plus the cutter's height at that distance from its axis. That is closed form for flat ends and
balls (a capsule), and a safeguarded Newton solve of a convex function for bull noses, cones and tapered balls.
No tool positions are sampled along a move, so there are no cusps between samples, and arcs are exact to the
toolpath's own points.

A point of the part's space is cut away by a setup when it is above that sweep's surface. The grid only says
which moves to ask: `Field::material` asks the moves recorded at the four grid points round the point for
their exact surface there. Walls, floors and the crests between passes therefore come out where the moves
put them, not on grid lines. At the edge of the cuts, where those points may have recorded other segments
of a pass at the same depth, every move that reaches the point is asked. What is left of the stock is the
first setup's stock box minus every setup's cut, worked out in 3D. A flipped or tilted setup is no different
from the first one, and op 2's cuts show on op 1's sides. Cutters that reach under an overhang (slot,
dovetail and thread mills) are swept as solids and tested directly, after CAMotics' ConicSweep (GPL-2.0-or-later).

`cam_hd_mesh::surface` draws that material in a box with surface nets. It looks only at blocks of the grid
the surface can pass through, bisects each grid crossing on the exact material test (so every vertex is on
the surface to a thousandth of the spacing), and takes normals from the exact cuts. Memory goes with the
surface, not the box's volume: the envelope grids are 2D, and a block nothing passes through is never filled in.

`cam_hd_dev` compares with the design. The kernel's mesh is only within its meshing tolerance of the real
surface (diagonal × 0.0008 and 8.6° per facet), so points on planes, cylinders, spheres, cones and tori are
measured to the face's own surface. The cones' and tori's sizes are fitted to the mesh vertices, which lie on
the real surface. Free-form faces are measured to their triangles. The face samples are measured along the
face's normal, by bisection on the material test. A reading whose way along the normal runs along another
face (at a face's edge) is left out.

## Timings

netdash, 12 threads of a Xeon E5-2650L v3 (shared with other jobs), CPU only:

| job | moves | cell | triangles | envelope | surface | compare | total |
|---|---|---|---|---|---|---|---|
| Eclipse car op 1 (DMC2 bench) | 19 437 | 0.10 mm | 1.62 M | 0.34 s | 1.47 s | 0.56 s | 2.4 s |
| Eclipse car op 1 + op 2 | 71 470 | 0.10 mm | 1.13 M | 1.08 s | 2.29 s | 0.51 s | 4.0 s |
| Eclipse car roof, 16 × 16 × 8 mm box | 71 470 | 0.036 mm | 1.42 M | 0.69 s | 2.09 s | 0.36 s | 3.2 s |
| mould block (examples/cam-3d) | 40 125 | 0.15 mm | 1.48 M | 0.52 s | 1.43 s | 0.39 s | 2.4 s |
| mould pocket corner, 8 mm box | 40 125 | 0.023 mm | 1.39 M | 0.23 s | 1.27 s | 0.14 s | 1.6 s |
| 30 × 20 part, fillets and engraving | 14 735 | 0.056 mm | 1.55 M | 0.23 s | 1.53 s | 0.30 s | 2.1 s |
| its pocket corner, 5 mm box | 14 735 | 0.014 mm | 1.49 M | 0.14 s | 1.34 s | 0.14 s | 1.6 s |
| its engraving, 7 × 5 mm box | 14 735 | 0.012 mm | 1.41 M | 0.39 s | 1.13 s | 0.06 s | 1.6 s |

The envelope, the part that grows with the number of moves, is under a tenth to a third of the time. The
surface, which grows with the number of triangles, is most of it.

A GPU envelope in rCAD itself (the browser page already sweeps on the GPU for playback) wasn't built: the
envelope is a tenth to a third of the time, so even a free one would save well under a second on these jobs.
The time is in drawing the surface and measuring it against the design.

Every setup is a 3-axis or 3+2 setup: a tool axis fixed for the whole setup. 4- and 5-axis moves (a rotary
axis turning during a cut) aren't swept; the grids are per spindle direction, so a rotary job would need the
envelope along a moving axis.

## What it found

- The mould's waterline cuts its rounded corners (tori) 13 µm and its vertical rounds 7 µm inside the true
  surface, at 8.5 µm and at 4 µm cells alike. The toolpaths are computed on the part's mesh, whose facets sit
  r·(1 − cos 4.3°) inside a convex round: about 14 µm on a 5 mm radius. The stock simulation can't show that.
