//! Validation of the flow solver against known results. Each test prints its comparison numbers
//! (`cargo test --release cfd:: -- --nocapture`); the heavy ones are `#[ignore]`d and meant for a GPU
//! (`cargo test --release cfd:: -- --ignored --nocapture`).

use super::*;

/// The bulk relaxation the studies use (`study::BULK`): the validations run with it.
const BULK: f32 = study::BULK;

/// The long validations take minutes on a CPU: they run when there is a GPU (or RCAD_CFD_SLOW is set).
pub(super) fn fast_enough() -> bool {
    if gpu::available().is_some() || std::env::var_os("RCAD_CFD_SLOW").is_some() {
        return true;
    }
    eprintln!("no GPU: skipped (set RCAD_CFD_SLOW=1 to run it on the CPU)");
    false
}

fn solver(s: &Setup) -> Solver {
    let sv = Solver::new(s, Device::Auto).unwrap();
    eprintln!("  on {} — {} cells", sv.device(), s.cells());
    sv
}

/// Bilinear sample of field `c` (0 ρ, 1-3 u) in the plane z at lattice position (x, y).
fn sample(m: &[[f32; 4]], s: &Setup, x: f64, y: f64, z: usize, c: usize) -> f64 {
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (fx, fy) = (x - x0 as f64, y - y0 as f64);
    let v = |x: usize, y: usize| m[s.idx(x, y, z)][c] as f64;
    v(x0, y0) * (1.0 - fx) * (1.0 - fy) + v(x0 + 1, y0) * fx * (1.0 - fy) + v(x0, y0 + 1) * (1.0 - fx) * fy + v(x0 + 1, y0 + 1) * fx * fy
}

/// Where the segment p → p + d first meets the circle (axis along `axis`) of radius r about c, as a fraction.
fn circle_cut(p: [f64; 3], d: [f64; 3], c: [f64; 3], r: f64, axis: usize, from_inside: bool) -> Option<f64> {
    let (a1, a2) = ((axis + 1) % 3, (axis + 2) % 3);
    let (px, py) = (p[a1] - c[a1], p[a2] - c[a2]);
    let (dx, dy) = (d[a1], d[a2]);
    let a = dx * dx + dy * dy;
    if a == 0.0 {
        return None;
    }
    let b = 2.0 * (px * dx + py * dy);
    let cc = px * px + py * py - r * r;
    let disc = b * b - 4.0 * a * cc;
    if disc < 0.0 {
        return None;
    }
    let sq = disc.sqrt();
    let t = if from_inside { (-b + sq) / (2.0 * a) } else { (-b - sq) / (2.0 * a) };
    (0.0..=1.0).contains(&t).then_some(t)
}

fn sphere_cut(p: [f64; 3], d: [f64; 3], c: [f64; 3], r: f64) -> Option<f64> {
    let q = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
    let a = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    let b = 2.0 * (q[0] * d[0] + q[1] * d[1] + q[2] * d[2]);
    let cc = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] - r * r;
    let disc = b * b - 4.0 * a * cc;
    if disc < 0.0 {
        return None;
    }
    let t = (-b - disc.sqrt()) / (2.0 * a);
    (0.0..=1.0).contains(&t).then_some(t)
}

/// CPU and GPU give the same flow (when there is a GPU): a box with an inlet, an outlet, a slip floor, a
/// sphere, a body force and the LES model on, so every boundary rule and the collision are compared.
#[test]
fn cpu_and_gpu_agree() {
    let mut s = Setup::new([28, 20, 18], Model { nu: 0.02, smagorinsky: 0.15, force: [1e-6, 2e-6, 0.0], bulk: BULK });
    let inlet = s.add_bc([0.04, 0.0, 0.005, 1.0]);
    let outlet = s.add_bc([0.0, 0.0, 0.0, 1.0]);
    for z in 0..18 {
        for y in 0..20 {
            let i = s.idx(0, y, z);
            s.set_velocity(i, inlet);
            let i = s.idx(27, y, z);
            s.set_pressure(i, outlet);
        }
        for x in 1..27 {
            let i = s.idx(x, 0, z);
            s.set_wall(i, 2);
        }
    }
    // a free-slip floor
    let slip = s.add_bc([2.0, 0.0, 0.0, 1.0]);
    for y in 1..20 {
        for x in 1..27 {
            let i = s.idx(x, y, 0);
            s.set_slip(i, slip);
        }
    }
    let c = [10.3, 9.6, 8.8];
    s.solid(1, |p| (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2) < 16.0, |p, d| sphere_cut(p, d, c, 4.0));
    let Ok(mut g) = Solver::new(&s, Device::Gpu) else {
        eprintln!("no GPU: skipped");
        return;
    };
    let mut cpu = Solver::new(&s, Device::Cpu).unwrap();
    g.run(300);
    cpu.run(300);
    let (mg, mc) = (g.moments(), cpu.moments());
    let mut worst = 0f32;
    for (a, b) in mg.iter().zip(&mc) {
        for k in 0..4 {
            worst = worst.max((a[k] - b[k]).abs());
        }
    }
    let (fg, fc) = (g.forces(), cpu.forces());
    eprintln!("cpu vs gpu after 300 steps: largest difference in ρ/u {worst:.2e}; sphere force gpu {:?} cpu {:?}", fg[1], fc[1]);
    assert!(worst < 1e-5, "CPU and GPU differ by {worst}");
    for a in 0..3 {
        assert!((fg[1][a] - fc[1][a]).abs() < 1e-4 * fc[1][0].abs().max(1e-3));
    }
}

/// Plane Poiseuille flow driven by a body force between two walls: parabolic profile.
#[test]
fn poiseuille_channel() {
    let ny = 34;
    let h = (ny - 2) as f64;
    let nu = 0.1;
    let umax = 0.05;
    let g = umax * 8.0 * nu / (h * h);
    let mut s = Setup::new([4, ny, 1], Model { nu: nu as f32, smagorinsky: 0.0, force: [g as f32, 0.0, 0.0], bulk: BULK });
    for x in 0..4 {
        let i = s.idx(x, 0, 0);
        s.set_wall(i, 0);
        let i = s.idx(x, ny - 1, 0);
        s.set_wall(i, 0);
    }
    let mut sv = solver(&s);
    sv.run(40_000);
    let m = sv.moments();
    let (mut e2, mut n2) = (0.0, 0.0);
    for y in 1..ny - 1 {
        let yy = y as f64 - 0.5;
        let exact = g / (2.0 * nu) * yy * (h - yy);
        let u = m[s.idx(1, y, 0)][1] as f64;
        e2 += (u - exact).powi(2);
        n2 += exact * exact;
    }
    let err = (e2 / n2).sqrt();
    eprintln!("Poiseuille channel H = {h}: L2 error of the profile {:.3} %", err * 100.0);
    assert!(err < 0.005);
}

/// Hagen-Poiseuille flow in a round pipe (radius 9.3 cells, so the wall cuts links anywhere): the
/// curved wall is placed exactly by Bouzidi interpolation, the staircase alone is far worse.
#[test]
fn poiseuille_pipe() {
    let r = 9.3;
    let n = 24;
    let c = [0.0, (n as f64 - 1.0) / 2.0 + 0.17, (n as f64 - 1.0) / 2.0 - 0.21];
    let nu = 0.1;
    let umax = 0.04;
    let g = umax * 4.0 * nu / (r * r);
    let run = |bouzidi: bool| {
        let mut s = Setup::new([4, n, n], Model { nu: nu as f32, smagorinsky: 0.0, force: [g as f32, 0.0, 0.0], bulk: BULK });
        s.solid(0, |p| (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2) >= r * r, |p, d| if bouzidi { circle_cut(p, d, c, r, 0, true) } else { None });
        let mut sv = solver(&s);
        sv.run(20_000);
        let m = sv.moments();
        let (mut e2, mut n2) = (0.0, 0.0);
        for z in 0..n {
            for y in 0..n {
                let i = s.idx(1, y, z);
                if s.kind(i) != FLUID {
                    continue;
                }
                let rr = (y as f64 - c[1]).powi(2) + (z as f64 - c[2]).powi(2);
                let exact = g / (4.0 * nu) * (r * r - rr);
                e2 += (m[i][1] as f64 - exact).powi(2);
                n2 += exact * exact;
            }
        }
        // flow rate against Q = π G R⁴ / (8 ν)
        let flow: f64 = (0..n * n).map(|k| m[s.idx(1, k % n, k / n)][1] as f64).sum();
        let exact_q = std::f64::consts::PI * g * r.powi(4) / (8.0 * nu);
        ((e2 / n2).sqrt(), flow / exact_q - 1.0)
    };
    let (eb, qb) = run(true);
    let (es, qs) = run(false);
    eprintln!("Poiseuille pipe R = {r}: Bouzidi L2 error {:.2} %, flow rate {:+.2} %; staircase {:.2} %, flow rate {:+.2} %", eb * 100.0, qb * 100.0, es * 100.0, qs * 100.0);
    assert!(eb < 0.02 && qb.abs() < 0.02);
    assert!(eb < es);
}

// Ghia, Ghia & Shin (1982), lid-driven cavity: u on the vertical centre line, v on the horizontal one.
const GHIA_Y: [f64; 17] = [1.0, 0.9766, 0.9688, 0.9609, 0.9531, 0.8516, 0.7344, 0.6172, 0.5, 0.4531, 0.2813, 0.1719, 0.1016, 0.0703, 0.0625, 0.0547, 0.0];
const GHIA_U100: [f64; 17] =
    [1.0, 0.84123, 0.78871, 0.73722, 0.68717, 0.23151, 0.00332, -0.13641, -0.20581, -0.21090, -0.15662, -0.10150, -0.06434, -0.04775, -0.04192, -0.03717, 0.0];
const GHIA_U1000: [f64; 17] =
    [1.0, 0.65928, 0.57492, 0.51117, 0.46604, 0.33304, 0.18719, 0.05702, -0.06080, -0.10648, -0.27805, -0.38289, -0.29730, -0.22220, -0.20196, -0.18109, 0.0];
const GHIA_X: [f64; 17] = [1.0, 0.9688, 0.9609, 0.9531, 0.9453, 0.9063, 0.8594, 0.8047, 0.5, 0.2344, 0.2266, 0.1563, 0.0938, 0.0781, 0.0703, 0.0625, 0.0];
const GHIA_V100: [f64; 17] =
    [0.0, -0.05906, -0.07391, -0.08864, -0.10313, -0.16914, -0.22445, -0.24533, 0.05454, 0.17527, 0.17507, 0.16077, 0.12317, 0.10890, 0.10091, 0.09233, 0.0];
const GHIA_V1000: [f64; 17] =
    [0.0, -0.21388, -0.27669, -0.33714, -0.39188, -0.51550, -0.42665, -0.31966, 0.02526, 0.32235, 0.33075, 0.37095, 0.32627, 0.30353, 0.29012, 0.27485, 0.0];

/// Lid-driven square cavity (one cell deep, periodic: 2D) against Ghia's centre-line velocities.
fn cavity(n: usize, re: f64, steps: u32, smag: f32) -> (f64, f64) {
    let lid = 0.1;
    let nu = lid * n as f64 / re;
    let mut s = Setup::new([n + 2, n + 2, 1], Model { nu: nu as f32, smagorinsky: smag, force: [0.0; 3], bulk: BULK });
    for k in 0..n + 2 {
        for i in [s.idx(0, k, 0), s.idx(n + 1, k, 0), s.idx(k, 0, 0)] {
            s.set_wall(i, 0);
        }
    }
    let b = s.add_bc([lid as f32, 0.0, 0.0, 1.0]);
    for x in 0..n + 2 {
        let i = s.idx(x, n + 1, 0);
        if x == 0 || x == n + 1 {
            s.set_wall(i, 0);
        } else {
            s.set_velocity(i, b);
        }
    }
    let mut sv = solver(&s);
    sv.run(steps);
    let m = sv.moments();
    let at = |t: f64| 0.5 + t * n as f64;
    let mid = at(0.5);
    let (mut eu, mut ev) = (0f64, 0f64);
    let (gu, gv) = if re < 500.0 { (GHIA_U100, GHIA_V100) } else { (GHIA_U1000, GHIA_V1000) };
    for k in 1..16 {
        let u = sample(&m, &s, mid, at(GHIA_Y[k]), 0, 1) / lid;
        eu = eu.max((u - gu[k]).abs());
        let v = sample(&m, &s, at(GHIA_X[k]), mid, 0, 2) / lid;
        ev = ev.max((v - gv[k]).abs());
    }
    eprintln!("cavity Re {re}, {n}²: largest difference from Ghia, u {eu:.4}, v {ev:.4} (of the lid speed)");
    (eu, ev)
}

#[test]
fn lid_driven_cavity_re100() {
    if !fast_enough() {
        return;
    }
    let (eu, ev) = cavity(128, 100.0, 60_000, 0.0);
    assert!(eu < 0.01 && ev < 0.01);
}

#[test]
#[ignore = "heavy: run on a GPU"]
fn lid_driven_cavity_re1000() {
    let (eu, ev) = cavity(256, 1000.0, 400_000, 0.0);
    assert!(eu < 0.02 && ev < 0.02);
}

/// Schäfer & Turek (1996) 2D cylinder benchmark: a cylinder (D = 0.1) off-centre in a channel
/// (H = 0.41, L = 2.2) with a parabolic inflow; `d` cells across the cylinder.
struct Turek {
    s: Setup,
    inlet: Vec<(u32, f32)>,
    ubar: f64,
    d: f64,
}

fn turek(d: usize, re: f64, ubar: f64, smag: f32) -> Turek {
    let dx = 0.1 / d as f64;
    let (h, l) = ((0.41 / dx).round() as usize, (2.2 / dx).round() as usize);
    let nu = ubar * d as f64 / re;
    let mut s = Setup::new([l + 2, h + 2, 1], Model { nu: nu as f32, smagorinsky: smag, force: [0.0; 3], bulk: BULK });
    let out = s.add_bc([0.0, 0.0, 0.0, 1.0]);
    let mut inlet = Vec::new();
    for y in 0..h + 2 {
        if y == 0 || y == h + 1 {
            for x in 0..l + 2 {
                let i = s.idx(x, y, 0);
                s.set_wall(i, 1);
            }
            continue;
        }
        let yy = (y as f64 - 0.5) / h as f64;
        let u = (1.5 * ubar * 4.0 * yy * (1.0 - yy)) as f32;
        let b = s.add_bc([u, 0.0, 0.0, 1.0]);
        inlet.push((b, u));
        let i = s.idx(0, y, 0);
        s.set_velocity(i, b);
        let i = s.idx(l + 1, y, 0);
        s.set_pressure(i, out);
    }
    let c = [0.5 + 0.2 / dx, 0.5 + 0.2 / dx, 0.0];
    let r = d as f64 / 2.0;
    s.solid(0, |p| (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) < r * r, |p, dd| circle_cut(p, dd, c, r, 2, false));
    Turek { s, inlet, ubar, d: d as f64 }
}

#[test]
fn cylinder_re20_schafer_turek() {
    if !fast_enough() {
        return;
    }
    let (cd, cl, dp) = cylinder_re20(20, 0.025);
    assert!((cd / 5.5795 - 1.0).abs() < 0.02);
    assert!((dp / 0.1175 - 1.0).abs() < 0.03);
    assert!(cl.abs() < 0.03);
}

/// For trying sizes and speeds: RCAD_CFD_D (cells across), RCAD_CFD_U (mean inflow, lattice units).
#[test]
#[ignore = "exploration"]
fn cylinder_re20_try() {
    let d = std::env::var("RCAD_CFD_D").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    let u = std::env::var("RCAD_CFD_U").ok().and_then(|v| v.parse().ok()).unwrap_or(0.025);
    cylinder_re20(d, u);
}

fn cylinder_re20(d: usize, ubar: f64) -> (f64, f64, f64) {
    let t = turek(d, 20.0, ubar, 0.0);
    let mut sv = solver(&t.s);
    // seven times the time the flow takes through the channel
    sv.run((7.0 * 22.0 * t.d / ubar) as u32);
    let f = sv.forces()[0];
    let q = 0.5 * t.ubar * t.ubar * t.d;
    let (cd, cl) = (f[0] / q, f[1] / q);
    let m = sv.moments();
    let dx = 0.1 / t.d;
    // the benchmark's points are on the cylinder (front and back): extrapolate from the two fluid cells before each
    let y = 0.5 + 0.2 / dx;
    let rho = |x: f64, dir: f64| {
        let at = 0.5 + x / dx;
        let near = (at - 0.5 * dir).round();
        let a = sample(&m, &t.s, near, y, 0, 0);
        let b = sample(&m, &t.s, near - dir, y, 0, 0);
        a + (a - b) * (at - near).abs()
    };
    // pressure difference across the cylinder, in the benchmark's units (ρ = 1, Ū = 0.2)
    let dp = (rho(0.15, 1.0) - rho(0.25, -1.0)) / 3.0 * (0.2 / t.ubar).powi(2);
    eprintln!("Schäfer-Turek 2D-1 (Re 20), D = {} cells, Ū = {ubar}: Cd {cd:.4} (5.5795), Cl {cl:.4} (0.0106), Δp {dp:.4} (0.1175)", t.d);
    (cd, cl, dp)
}

/// Schäfer-Turek 2D-2 (Re 100): periodic vortex shedding, with the large-eddy model on.
fn cylinder_re100(d: usize, ubar: f64) -> (f64, f64, f64) {
    let t = turek(d, 100.0, ubar, 0.1);
    let mut sv = solver(&t.s);
    // knock the wake off-centre so the shedding starts soon
    for &(b, u) in &t.inlet {
        sv.set_bc(b, [u, 0.05 * u, 0.0, 1.0]);
    }
    let period = t.d / (0.3 * ubar);
    sv.run((10.0 * period) as u32);
    for &(b, u) in &t.inlet {
        sv.set_bc(b, [u, 0.0, 0.0, 1.0]);
    }
    sv.run((50.0 * period) as u32);
    let q = 0.5 * ubar * ubar * t.d;
    let every = 5u32;
    let mut cd = Vec::new();
    let mut cl = Vec::new();
    for _ in 0..(20.0 * period) as u32 / every {
        sv.run(every);
        let f = sv.forces()[0];
        cd.push(f[0] / q);
        cl.push(f[1] / q);
    }
    // shedding period from the lift's upward zero crossings
    let mut ups = Vec::new();
    for k in 1..cl.len() {
        if cl[k - 1] < 0.0 && cl[k] >= 0.0 {
            ups.push((k - 1) as f64 + cl[k - 1] / (cl[k - 1] - cl[k]));
        }
    }
    let periods = (ups.len() - 1) as f64;
    let steps_per = (ups[ups.len() - 1] - ups[0]) / periods * every as f64;
    let st = t.d / (steps_per * ubar);
    let cdmax = cd.iter().cloned().fold(f64::MIN, f64::max);
    let clmax = cl.iter().cloned().fold(f64::MIN, f64::max);
    eprintln!("Schäfer-Turek 2D-2 (Re 100, LES on), D = {d} cells, Ū = {ubar}: Cd max {cdmax:.4} (3.22-3.24), Cl max {clmax:.4} (0.99-1.01), St {st:.4} (0.295-0.305)");
    (cdmax, clmax, st)
}

#[test]
fn cylinder_re100_vortex_shedding() {
    if !fast_enough() {
        return;
    }
    let (cd, cl, st) = cylinder_re100(20, 0.03);
    assert!((cd / 3.23 - 1.0).abs() < 0.04);
    assert!((cl - 1.0).abs() < 0.15);
    assert!((st / 0.30 - 1.0).abs() < 0.04);
}

#[test]
#[ignore = "heavy: run on a GPU"]
fn cylinder_re100_fine() {
    let (cd, cl, st) = cylinder_re100(40, 0.03);
    assert!((cd / 3.23 - 1.0).abs() < 0.02);
    assert!((cl - 1.0).abs() < 0.06);
    assert!((st / 0.30 - 1.0).abs() < 0.02);
}

/// Drag on a sphere in uniform flow: Cd from the standard drag curve (Clift, Grace & Weber;
/// Schiller-Naumann 24/Re (1 + 0.15 Re^0.687)).
fn sphere(re: f64, d: f64) -> f64 {
    let u = 0.04;
    let nu = u * d / re;
    let (nx, ny) = ((20.0 * d) as usize, (10.0 * d) as usize);
    let mut s = Setup::new([nx, ny, ny], Model { nu: nu as f32, smagorinsky: 0.0, force: [0.0; 3], bulk: BULK });
    s.start = [u as f32, 0.0, 0.0];
    let far = s.add_bc([u as f32, 0.0, 0.0, 1.0]);
    let out = s.add_bc([0.0, 0.0, 0.0, 1.0]);
    for z in 0..ny {
        for y in 0..ny {
            for x in 0..nx {
                let edge = x == 0 || y == 0 || z == 0 || y == ny - 1 || z == ny - 1;
                let i = s.idx(x, y, z);
                if x == nx - 1 && !edge {
                    s.set_pressure(i, out);
                } else if edge {
                    s.set_velocity(i, far);
                }
            }
        }
    }
    let c = [5.0 * d, ny as f64 / 2.0 - 0.37, ny as f64 / 2.0 + 0.23];
    let r = d / 2.0;
    s.solid(0, |p| (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2) < r * r, |p, dd| sphere_cut(p, dd, c, r));
    let mut sv = solver(&s);
    // four times the time the flow takes through the box
    sv.run((4.0 * nx as f64 / u) as u32);
    let mut fx = 0.0;
    for _ in 0..100 {
        sv.run(10);
        fx += sv.forces()[0][0] / 100.0;
    }
    let cd = fx / (0.5 * u * u * std::f64::consts::PI * r * r);
    let reference = 24.0 / re * (1.0 + 0.15 * re.powf(0.687));
    eprintln!("sphere Re {re}, D = {d} cells: Cd {cd:.4} (standard drag curve {reference:.4})");
    cd / reference - 1.0
}

#[test]
#[ignore = "heavy: run on a GPU"]
fn sphere_drag() {
    for (re, d) in [(100.0, 16.0)] {
        let e = sphere(re, d);
        assert!(e.abs() < 0.06, "Cd off by {:.1} %", e * 100.0);
    }
}

/// Speed in million cell updates per second (MLUPS), GPU and CPU, on a 128³ box with a sphere in it.
#[test]
#[ignore = "benchmark"]
fn throughput() {
    let n = 128;
    let mut s = Setup::new([n, n, n], Model { nu: 0.01, smagorinsky: 0.12, force: [0.0; 3], bulk: BULK });
    s.start = [0.05, 0.0, 0.0];
    let c = [40.0, 64.0, 64.0];
    s.solid(0, |p| (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2) < 100.0, |p, d| sphere_cut(p, d, c, 10.0));
    for device in [Device::Gpu, Device::Cpu] {
        let Ok(mut sv) = Solver::new(&s, device) else { continue };
        sv.run(10);
        let steps = if sv.on_gpu() { 500 } else { 20 };
        let t = std::time::Instant::now();
        sv.run(steps);
        let mlups = s.cells() as f64 * steps as f64 / t.elapsed().as_secs_f64() / 1e6;
        eprintln!("{}: {mlups:.0} MLUPS ({} cells, {} MB)", sv.device(), s.cells(), Setup::memory(s.cells()) >> 20);
    }
}
