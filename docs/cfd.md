# Flow simulation (CFD)

rCAD's flow solver (`src/cfd/`) simulates incompressible air or water flow (low Mach number) with the
lattice Boltzmann method on a voxel grid. It runs on the GPU through wgpu compute shaders (Vulkan,
Metal or DirectX 12; no CUDA needed). With no usable GPU it falls back to the CPU, and
`RCAD_CFD_CPU=1` forces the CPU.

## Model

- **Lattice:** D3Q19. The distributions are stored in f32, shifted by their rest weights, and kept in
  two copies (pull scheme): 160 bytes per cell. 8 GB holds about 50 million cells.
- **Collision:** regularised BGK (Latt & Chopard 2006), which is stable at low viscosity. The optional
  Smagorinsky large-eddy model (Hou et al. 1996) makes the viscosity local.
- **Body force:** Guo forcing. The regularisation keeps the forcing's first-order non-equilibrium
  moment (−F/2); without it the force was 12 % weak.
- **Walls:** half-way bounce-back, with Bouzidi linear interpolation where the wall's distance along
  a link is known. Curved walls are then placed exactly rather than as a staircase.
- **Velocity boundaries:** inlets and moving lids use moving-wall bounce-back.
- **Pressure boundaries:** outlets use anti-bounce-back.
- **Forces on bodies:** momentum exchange, per body, every step.
- **Grid edges:** the grid wraps around on every side. A duct or wind tunnel is made by marking its
  border cells as walls, inlets or outlets.

Everything in `src/cfd` is in lattice units. The method's error grows with the Mach number of the
lattice speeds: about 2 % on drag at a peak speed of 0.075 cells per step, and 0.6 % at half that. So
studies keep the fastest flow near 0.05 cells per step.

## Flow studies

A flow study is a Simulation tab with `analysis: "flow"`. Its settings are in `Study::flow`
(`src/cfd/study.rs`). Units are mm, m/s, Pa above ambient, l/min and N.

**Domains**

- **External** (the default): a wind tunnel round the parts.
  - The wind blows in through the upwind side and leaves through the downwind side, which is open at
    ambient pressure.
  - The other sides are free-slip walls (symmetry planes), so the tunnel's sides neither drag nor
    squeeze the flow.
  - The tunnel extends 2.5 part sizes to each side, 2 upstream and 5 downstream. With those margins a
    cube's drag is within a few % of its value in open space. `tunnel` sets the box by hand.
- **Internal**: the space inside the parts that the openings reach.
  - Close every opening of a duct with a lid (a thin plate is enough) and pick the lid's inner face.
  - A leak names where the fluid escapes.
  - Walls must be thicker than a cell.

**Openings** are picked faces:

| type | what it sets |
|---|---|
| `velocity` | inflow speed along the face normal |
| `flow_rate` | inflow in l/min |
| `pressure` | an outlet, at a pressure above ambient |
| `fan` | a pressure source following a straight-line fan curve, p = p_stall (1 − Q / Q_free). The flow comes from the duct's resistance, and the pressure is re-set from the measured flow as the run goes. A fan that set its flow directly kept surging: each flow change sends a pressure wave through the weakly compressible fluid. |

**How a study becomes a lattice**

- **Cells:** the cell size defaults to about 4 million cells on a GPU (300,000 on a CPU).
- **Voxelising:** parts are voxelised by counting crossings along x, part by part. Every wall link gets
  the exact distance to the surface (for Bouzidi) and the CAD face it cuts. A face that belongs to an
  opening makes the solid cell behind it that opening's boundary.
- **Time step:** chosen so the fastest expected flow moves 0.05 cells per step. The expected flow is
  the inlets, 1.5 × the wind, or the total inflow through the total outlet area.
- **Bulk viscosity:** the bulk part of the stress relaxes on its own time (τ = 1). The resulting high
  bulk viscosity damps the sound waves a sudden start sends bouncing round the box. Without it, a
  cube's drag swung ten times larger than its mean at 0.5 mm cells. With it, the validation cases
  above are unchanged or slightly closer.
- **Run length:** a run checks ten times per flow-through. With no `time` it stops once the mean flows
  and forces over the last flow-through are within 1 % of the one before. It runs at most 8
  flow-throughs.
- **Results:** the fields (velocity, pressure) are averaged over the end of the run.

**Results**

- flow, mean speed and mean pressure per opening;
- the flow balance, and how evenly several outlets share the flow (`outlet_spread`);
- the force on each part (drag and lift in a wind tunnel);
- the fastest speed and where it is;
- flow and force histories.

Finished studies are cached in `.rcad-cache/cfd/` beside the document, or in the user cache, keyed by
the settings and the parts' triangles. `cfd/cache.rs` follows `cam_sim_cache`'s pattern. These entries
don't travel through the server's cache sync yet: `cache_sync.rs` would need the `cfd` folder added.

Checks on real Part Studios (`rcad run`, Tesla P4):

| case | result |
|---|---|
| 20 × 20 × 60 mm box with 1.5 mm walls; inner faces as inlet (2 m/s) and outlet; 0.5 mm cells | in 34.0 l/min, out 34.1 l/min; 20 s |
| cube, 10 mm, 2 m/s air (`study::tests`) | Cd 0.88 with the tunnel's sides 3 sizes away (1 mm and 0.5 mm cells agree); 1.01 in the default tunnel |
| cylinder D 20 × 40 mm in 5 m/s air, default cells (1.5 mm, 4.7 M cells) | drag 9.4 mN (Cd 0.78); settles in 2 min 44 s; 1.5 s from the cache the next time |
| the box above with a fan (60 l/min free, 6 Pa stall) instead of the inlet | 40.3 l/min at 1.97 Pa on its curve, settles in 13 s; a 1.5 s run gives 40.28 l/min |

## Speed

Measured on netdash, on a 128³ box with a sphere and the LES model on:

| device | MLUPS (million cell updates per second) |
|---|---|
| Tesla P4 (Vulkan) | 830 |
| Xeon E5-2650L v3, 12 threads (CPU fallback) | 14–19 |

The step shader is written once with `//#for k` blocks, which `gpu.rs` unrolls for the 19
directions. Unrolling keeps the populations in registers and doubled the speed (400 → 830 MLUPS).

## Validation

Run with `cargo test --release cfd:: -- --nocapture`. The heavy cases are marked `#[ignore]`: add
`-- --ignored`. The tests skip the long cases when there is no GPU; `RCAD_CFD_SLOW=1` runs them on the
CPU anyway.

| case | rCAD | reference |
|---|---|---|
| CPU against GPU, 300 steps (all boundary kinds, force, LES) | largest ρ/u difference 9e-7 | — |
| Plane Poiseuille, H = 32 | profile L2 error 0.055 % | parabola |
| Pipe Poiseuille, R = 9.3 (Bouzidi) | profile 0.71 %, flow rate +0.78 % | Hagen-Poiseuille |
| Pipe Poiseuille, R = 9.3 (staircase) | profile 4.5 %, flow rate −4.0 % | Hagen-Poiseuille |
| Lid-driven cavity, Re 100, 128² | largest difference u 0.0055, v 0.0085 | Ghia et al. 1982 |
| Lid-driven cavity, Re 1000, 256² | largest difference u 0.0077, v 0.017 | Ghia et al. 1982 |
| Schäfer-Turek 2D-1 (Re 20), D = 20 | Cd 5.612, Δp 0.1179, Cl 0.012 | Cd 5.5795, Δp 0.1175, Cl 0.0106 |
| Schäfer-Turek 2D-2 (Re 100, LES on), D = 20 | Cd max 3.270, Cl max 0.909, St 0.2997 | Cd max 3.22–3.24, Cl max 0.99–1.01, St 0.295–0.305 |
| Schäfer-Turek 2D-2 (Re 100, LES on), D = 40 | Cd max 3.247, Cl max 0.971, St 0.3016 | same |
| Sphere, Re 100, D = 16, 20D × 10D × 10D box | Cd 1.130 | 1.092 (standard drag curve) |

The sphere's 3.5 % is mostly the box: the far-field velocity is held on the sides, 5 diameters
away. The 2D cases are one cell deep and periodic in z.
