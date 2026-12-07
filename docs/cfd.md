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
