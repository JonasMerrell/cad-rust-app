//! The flow solver on the CPU: the same update as `lbm.wgsl`, one cell at a time, cells in parallel.

use rayon::prelude::*;

use super::{C, FLUID, NONE, PRESSURE, Q, SLIP, Tables, VELOCITY, W, WALL, feq, mirror, opp};

pub(crate) struct Cpu {
    pub t: Tables,
    /// Post-collision distributions minus their weights, per cell.
    a: Vec<[f32; Q]>,
    b: Vec<[f32; Q]>,
    /// Per boundary cell: force on the wall (x, y, z) and the wall's body (-1: none).
    force: Vec<[f32; 4]>,
}

struct Out(*mut [f32; 4]);
unsafe impl Sync for Out {}
unsafe impl Send for Out {}

impl Cpu {
    pub fn new(t: Tables, u0: [f32; 3]) -> Cpu {
        let mut start = [0f32; Q];
        for (i, s) in start.iter_mut().enumerate() {
            *s = feq(i, 1.0, u0) - W[i];
        }
        let n = t.flags.len();
        let nb = t.bcells.len();
        Cpu { t, a: vec![start; n], b: vec![start; n], force: vec![[0.0, 0.0, 0.0, -1.0]; nb] }
    }

    pub fn run(&mut self, steps: u32) {
        let [nx, ny, nz] = self.t.n.map(|v| v as usize);
        for _ in 0..steps {
            let t = &self.t;
            let a = &self.a;
            let out = Out(self.force.as_mut_ptr());
            let out = &out;
            // a row of cells along x at a time, with the rows its populations come from worked out once
            self.b.par_chunks_mut(nx).enumerate().for_each(|(r, row)| {
                let (y, z) = (r % ny, r / ny);
                let mut base = [0usize; Q];
                for k in 0..Q {
                    let ys = (y as i64 - C[k][1] as i64).rem_euclid(ny as i64) as usize;
                    let zs = (z as i64 - C[k][2] as i64).rem_euclid(nz as i64) as usize;
                    base[k] = nx * (ys + ny * zs);
                }
                let first = r * nx;
                for (x, dst) in row.iter_mut().enumerate() {
                    let i = first + x;
                    if t.flags[i] & 0xff != FLUID {
                        continue;
                    }
                    let mut src = [0usize; Q];
                    for k in 0..Q {
                        let xs = match C[k][0] {
                            1 => {
                                if x == 0 {
                                    nx - 1
                                } else {
                                    x - 1
                                }
                            }
                            -1 => {
                                if x + 1 == nx {
                                    0
                                } else {
                                    x + 1
                                }
                            }
                            _ => x,
                        };
                        src[k] = base[k] + xs;
                    }
                    let (f, force) = update(t, a, i, &src);
                    *dst = f;
                    if let Some(fc) = force {
                        // SAFETY: each boundary cell has its own entry, written by this cell only
                        unsafe { *out.0.add(t.bidx[i] as usize) = fc };
                    }
                }
            });
            std::mem::swap(&mut self.a, &mut self.b);
        }
    }

    pub fn moments(&self) -> Vec<[f32; 4]> {
        let t = &self.t;
        self.a.par_iter().enumerate().map(|(i, g)| if t.flags[i] & 0xff != FLUID { [0.0; 4] } else { moments(g, t.model.force) }).collect()
    }

    pub fn forces(&self) -> Vec<[f32; 4]> {
        self.force.clone()
    }
}

/// Density and velocity (with half the body force, as Guo's scheme has it) from shifted distributions.
fn moments(g: &[f32; Q], force: [f32; 3]) -> [f32; 4] {
    let mut rho = 1.0f32;
    let mut m = [0f32; 3];
    for i in 0..Q {
        rho += g[i];
        for a in 0..3 {
            m[a] += C[i][a] as f32 * g[i];
        }
    }
    [rho, (m[0] + 0.5 * force[0]) / rho, (m[1] + 0.5 * force[1]) / rho, (m[2] + 0.5 * force[2]) / rho]
}

fn neighbour(n: [u32; 3], i: usize, c: [i32; 3]) -> usize {
    let (nx, ny, nz) = (n[0] as i64, n[1] as i64, n[2] as i64);
    let i = i as i64;
    let (x, y, z) = (i % nx, (i / nx) % ny, i / (nx * ny));
    let x = (x + c[0] as i64).rem_euclid(nx);
    let y = (y + c[1] as i64).rem_euclid(ny);
    let z = (z + c[2] as i64).rem_euclid(nz);
    (x + nx * (y + ny * z)) as usize
}

/// One fluid cell's step: gather (stream) the populations arriving from its neighbours, with the
/// boundary rules where a neighbour isn't fluid, then collide. Returns the new shifted populations and,
/// for a boundary cell, the force on the walls next to it.
fn update(t: &Tables, a: &[[f32; Q]], i: usize, src: &[usize; Q]) -> ([f32; Q], Option<[f32; 4]>) {
    let mut f = [0f32; Q];
    let bi = t.bidx[i];
    let mut force = None;
    if bi == NONE {
        for k in 0..Q {
            f[k] = a[src[k]][k] + W[k];
        }
    } else {
        let mut own = [0f32; Q];
        for k in 0..Q {
            own[k] = a[i][k] + W[k];
        }
        let mo = moments(&a[i], t.model.force);
        let (rho_x, u_x) = (mo[0], [mo[1], mo[2], mo[3]]);
        let uu = u_x[0] * u_x[0] + u_x[1] * u_x[1] + u_x[2] * u_x[2];
        let mut fw = [0f32; 3];
        let mut body = -1.0f32;
        let q = &t.q[bi as usize * Q..bi as usize * Q + Q];
        for k in 0..Q {
            let s = src[k];
            let fl = t.flags[s];
            let kind = fl & 0xff;
            if kind == FLUID {
                f[k] = a[s][k] + W[k];
                continue;
            }
            // `o` points from this cell into the boundary; what comes back travels along `k`
            let o = opp(k);
            let c = [C[k][0] as f32, C[k][1] as f32, C[k][2] as f32];
            if kind == WALL {
                let qo = if q[o] > 0.0 { q[o] } else { 0.5 };
                f[k] = if qo < 0.5 {
                    let other = neighbour(t.n, i, C[k]);
                    if t.flags[other] & 0xff == FLUID { 2.0 * qo * own[o] + (1.0 - 2.0 * qo) * (a[other][o] + W[o]) } else { own[o] }
                } else {
                    own[o] / (2.0 * qo) + (2.0 * qo - 1.0) / (2.0 * qo) * own[k]
                };
                // momentum given to the wall: c_o (f*_o + f_k)
                for d in 0..3 {
                    fw[d] -= c[d] * (own[o] + f[k]);
                }
                body = (fl >> 8) as f32;
            } else if kind == VELOCITY {
                let v = t.bc[(fl >> 8) as usize];
                let cu = c[0] * v[0] + c[1] * v[1] + c[2] * v[2];
                f[k] = own[o] + 6.0 * W[k] * rho_x * cu;
            } else if kind == PRESSURE {
                let v = t.bc[(fl >> 8) as usize];
                let cu = c[0] * u_x[0] + c[1] * u_x[1] + c[2] * u_x[2];
                f[k] = -own[o] + 2.0 * W[k] * v[3] * (1.0 + 4.5 * cu * cu - 1.5 * uu);
            } else if kind == SLIP {
                // the population that left the cell beside this one (along the wall) towards the wall, reflected
                let ax = t.bc[(fl >> 8) as usize][0] as usize;
                let m = mirror(k, ax);
                let mut tc = [-C[k][0], -C[k][1], -C[k][2]];
                tc[ax] = 0;
                let y = neighbour(t.n, i, tc);
                f[k] = if t.flags[y] & 0xff == FLUID { a[y][m] + W[m] } else { own[m] };
            } else {
                f[k] = own[o];
            }
        }
        force = Some([fw[0], fw[1], fw[2], body]);
    }
    (collide(&f, t.model), force)
}

/// Regularised BGK with Smagorinsky viscosity and Guo forcing; takes plain populations, returns shifted ones.
fn collide(f: &[f32; Q], m: super::Model) -> [f32; Q] {
    let mut rho = 0f32;
    let mut j = [0f32; 3];
    for k in 0..Q {
        rho += f[k];
        for a in 0..3 {
            j[a] += C[k][a] as f32 * f[k];
        }
    }
    let fo = m.force;
    let u = [(j[0] + 0.5 * fo[0]) / rho, (j[1] + 0.5 * fo[1]) / rho, (j[2] + 0.5 * fo[2]) / rho];
    // non-equilibrium momentum flux, without the part the forcing puts there
    let mut p = [0f32; 6]; // xx yy zz xy xz yz
    let mut eq = [0f32; Q];
    for k in 0..Q {
        eq[k] = feq(k, rho, u);
        let ne = f[k] - eq[k];
        let c = [C[k][0] as f32, C[k][1] as f32, C[k][2] as f32];
        p[0] += c[0] * c[0] * ne;
        p[1] += c[1] * c[1] * ne;
        p[2] += c[2] * c[2] * ne;
        p[3] += c[0] * c[1] * ne;
        p[4] += c[0] * c[2] * ne;
        p[5] += c[1] * c[2] * ne;
    }
    let tau0 = 3.0 * m.nu + 0.5;
    let tau = if m.smagorinsky > 0.0 {
        // the strain rate's share, without the part the forcing puts there
        let s = [
            p[0] + fo[0] * u[0],
            p[1] + fo[1] * u[1],
            p[2] + fo[2] * u[2],
            p[3] + 0.5 * (fo[0] * u[1] + fo[1] * u[0]),
            p[4] + 0.5 * (fo[0] * u[2] + fo[2] * u[0]),
            p[5] + 0.5 * (fo[1] * u[2] + fo[2] * u[1]),
        ];
        let qn = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2] + 2.0 * (s[3] * s[3] + s[4] * s[4] + s[5] * s[5])).sqrt();
        let cs2 = m.smagorinsky * m.smagorinsky;
        0.5 * (tau0 + (tau0 * tau0 + 18.0 * std::f32::consts::SQRT_2 * cs2 * qn / rho).sqrt())
    } else {
        tau0
    };
    let keep = 1.0 - 1.0 / tau;
    // the trace (bulk) part relaxes on its own time: a high bulk viscosity damps sound waves
    let keep_b = if m.bulk > 0.0 { 1.0 - 1.0 / m.bulk } else { keep };
    let tr = (p[0] + p[1] + p[2]) / 3.0;
    let guo = 1.0 - 0.5 / tau;
    let mut out = [0f32; Q];
    for k in 0..Q {
        let c = [C[k][0] as f32, C[k][1] as f32, C[k][2] as f32];
        let qp = c[0] * c[0] * p[0] + c[1] * c[1] * p[1] + c[2] * c[2] * p[2] + 2.0 * (c[0] * c[1] * p[3] + c[0] * c[2] * p[4] + c[1] * c[2] * p[5]) - tr;
        let cu = c[0] * u[0] + c[1] * u[1] + c[2] * u[2];
        let s = guo * W[k] * ((3.0 * (c[0] - u[0]) + 9.0 * cu * c[0]) * fo[0] + (3.0 * (c[1] - u[1]) + 9.0 * cu * c[1]) * fo[1] + (3.0 * (c[2] - u[2]) + 9.0 * cu * c[2]) * fo[2]);
        // the non-equilibrium part keeps its first moment, -F/2 (Guo's scheme), and its second (Π)
        let cf = c[0] * fo[0] + c[1] * fo[1] + c[2] * fo[2];
        let cc = c[0] * c[0] + c[1] * c[1] + c[2] * c[2];
        out[k] = eq[k] + W[k] * (4.5 * (keep * qp + (keep_b - keep) * tr * (cc - 1.0)) - 1.5 * keep * cf) + s - W[k];
    }
    out
}
