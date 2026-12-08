// Lattice Boltzmann D3Q19 step on the GPU: the same update as cfd/cpu.rs (see cfd/mod.rs for the model).
// Distributions are stored minus their weights, direction-major: f[k * n + cell].

struct Params {
    nx: u32,
    ny: u32,
    nz: u32,
    n: u32,
    nu: f32,
    smag: f32,
    // threads per row of the dispatch grid (workgroups along x times 64)
    stride: u32,
    // relaxation time of the trace (bulk viscosity); 0: the shear one
    bulk: f32,
    force: vec4<f32>,
}

@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read> flags: array<u32>;
@group(0) @binding(2) var<storage, read> bc: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> bidx: array<u32>;
@group(0) @binding(4) var<storage, read> qs: array<f32>;
@group(0) @binding(5) var<storage, read> fa: array<f32>;
@group(0) @binding(6) var<storage, read_write> fb: array<f32>;
@group(0) @binding(7) var<storage, read_write> wforce: array<vec4<f32>>;

const Q: u32 = 19u;
const NONE: u32 = 0xffffffffu;

var<private> CX: array<i32, 19> = array<i32, 19>(0, 1, -1, 0, 0, 0, 0, 1, -1, 1, -1, 0, 0, 1, -1, 1, -1, 0, 0);
var<private> CY: array<i32, 19> = array<i32, 19>(0, 0, 0, 1, -1, 0, 0, 1, -1, 0, 0, 1, -1, -1, 1, 0, 0, 1, -1);
var<private> CZ: array<i32, 19> = array<i32, 19>(0, 0, 0, 0, 0, 1, -1, 0, 0, 1, -1, 1, -1, 0, 0, -1, 1, -1, 1);
var<private> WT: array<f32, 19> = array<f32, 19>(
    1.0 / 3.0,
    1.0 / 18.0, 1.0 / 18.0, 1.0 / 18.0, 1.0 / 18.0, 1.0 / 18.0, 1.0 / 18.0,
    1.0 / 36.0, 1.0 / 36.0, 1.0 / 36.0, 1.0 / 36.0, 1.0 / 36.0, 1.0 / 36.0,
    1.0 / 36.0, 1.0 / 36.0, 1.0 / 36.0, 1.0 / 36.0, 1.0 / 36.0, 1.0 / 36.0);

fn opp(k: u32) -> u32 {
    if k == 0u {
        return 0u;
    }
    if (k & 1u) == 1u {
        return k + 1u;
    }
    return k - 1u;
}

fn cvec(k: u32) -> vec3<f32> {
    return vec3<f32>(f32(CX[k]), f32(CY[k]), f32(CZ[k]));
}

// one step along c (-1, 0 or 1) from a, given a's neighbours below and above (wrapped round the grid)
fn pick(c: i32, a: u32, below: u32, above: u32) -> u32 {
    if c > 0 {
        return above;
    }
    if c < 0 {
        return below;
    }
    return a;
}

fn feq(k: u32, rho: f32, u: vec3<f32>) -> f32 {
    let cu = dot(cvec(k), u);
    return WT[k] * rho * (1.0 + 3.0 * cu + 4.5 * cu * cu - 1.5 * dot(u, u));
}

fn cell_index(gid: vec3<u32>) -> u32 {
    return gid.x + gid.y * P.stride;
}

@compute @workgroup_size(64)
fn step(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = cell_index(gid);
    if i >= P.n {
        return;
    }
    if (flags[i] & 0xffu) != 0u {
        return;
    }
    let n = P.n;
    let x = i % P.nx;
    let y = (i / P.nx) % P.ny;
    let z = i / (P.nx * P.ny);
    let fo = P.force.xyz;
    let xm = select(x - 1u, P.nx - 1u, x == 0u);
    let xp = select(x + 1u, 0u, x + 1u == P.nx);
    let ym = select(y - 1u, P.ny - 1u, y == 0u);
    let yp = select(y + 1u, 0u, y + 1u == P.ny);
    let zm = select(z - 1u, P.nz - 1u, z == 0u);
    let zp = select(z + 1u, 0u, z + 1u == P.nz);
    // The loops over the 19 directions are written once between //#for and //#end and unrolled by
    // gpu.rs ($k the direction, $o its opposite, $cx/$cy/$cz (i32), $fx/$fy/$fz (f32) and $c its velocity, $w its weight), so every
    // index is a constant and the populations stay in registers.
    var f: array<f32, 19>;
    let bi = bidx[i];
    if bi == NONE {
        //#for k
        f[$k] = fa[$ku * n + pick(-$cx, x, xm, xp) + P.nx * (pick(-$cy, y, ym, yp) + P.ny * pick(-$cz, z, zm, zp))] + $w;
        //#end
    } else {
        var own: array<f32, 19>;
        var rx = 1.0;
        var jx = vec3<f32>(0.0);
        //#for k
        own[$k] = fa[$ku * n + i] + $w;
        rx += own[$k] - $w;
        jx += $c * (own[$k] - $w);
        //#end
        let ux = (jx + 0.5 * fo) / rx;
        var fw = vec3<f32>(0.0);
        var body = -1.0;
        //#for k
        {
            let s = pick(-$cx, x, xm, xp) + P.nx * (pick(-$cy, y, ym, yp) + P.ny * pick(-$cz, z, zm, zp));
            let fl = flags[s];
            let kind = fl & 0xffu;
            if kind == 0u {
                f[$k] = fa[$ku * n + s] + $w;
            } else if kind == 1u {
                var qo = qs[bi * Q + $ou];
                if qo <= 0.0 {
                    qo = 0.5;
                }
                if qo < 0.5 {
                    let other = pick($cx, x, xm, xp) + P.nx * (pick($cy, y, ym, yp) + P.ny * pick($cz, z, zm, zp));
                    if (flags[other] & 0xffu) == 0u {
                        f[$k] = 2.0 * qo * own[$o] + (1.0 - 2.0 * qo) * (fa[$ou * n + other] + WT[$o]);
                    } else {
                        f[$k] = own[$o];
                    }
                } else {
                    f[$k] = own[$o] / (2.0 * qo) + (2.0 * qo - 1.0) / (2.0 * qo) * own[$k];
                }
                fw -= $c * (own[$o] + f[$k]);
                body = f32(fl >> 8u);
            } else if kind == 2u {
                let v = bc[fl >> 8u];
                f[$k] = own[$o] + 6.0 * $w * rx * dot($c, v.xyz);
            } else if kind == 3u {
                let v = bc[fl >> 8u];
                let cu = dot($c, ux);
                f[$k] = -own[$o] + 2.0 * $w * v.w * (1.0 + 4.5 * cu * cu - 1.5 * dot(ux, ux));
            } else if kind == 4u {
                // free slip: the population that left the cell beside this one (along the wall) towards
                // the wall, reflected ($mx/$my/$mz: this direction mirrored in x, y or z)
                let ax = u32(bc[fl >> 8u].x);
                let m = select(select($mzu, $myu, ax == 1u), $mxu, ax == 0u);
                let ty = pick(select(-$cx, 0, ax == 0u), x, xm, xp) + P.nx * (pick(select(-$cy, 0, ax == 1u), y, ym, yp) + P.ny * pick(select(-$cz, 0, ax == 2u), z, zm, zp));
                if (flags[ty] & 0xffu) == 0u {
                    f[$k] = fa[m * n + ty] + WT[m];
                } else {
                    f[$k] = fa[m * n + i] + WT[m];
                }
            } else {
                f[$k] = own[$o];
            }
        }
        //#end
        wforce[bi] = vec4<f32>(fw, body);
    }

    // collide: regularised BGK, Smagorinsky, Guo forcing
    var rho = 0.0;
    var j = vec3<f32>(0.0);
    //#for k
    rho += f[$k];
    j += $c * f[$k];
    //#end
    let u = (j + 0.5 * fo) / rho;
    let uu = dot(u, u);
    var pd = vec3<f32>(0.0); // xx yy zz
    var po = vec3<f32>(0.0); // xy xz yz
    var eq: array<f32, 19>;
    //#for k
    {
        let cu = dot($c, u);
        eq[$k] = $w * rho * (1.0 + 3.0 * cu + 4.5 * cu * cu - 1.5 * uu);
        let ne = f[$k] - eq[$k];
        pd += $c * $c * ne;
        po += vec3<f32>($fx * $fy, $fx * $fz, $fy * $fz) * ne;
    }
    //#end
    let tau0 = 3.0 * P.nu + 0.5;
    var tau = tau0;
    if P.smag > 0.0 {
        // the strain rate's share, without the part the forcing puts there
        let sd = pd + fo * u;
        let so = po + 0.5 * vec3<f32>(fo.x * u.y + fo.y * u.x, fo.x * u.z + fo.z * u.x, fo.y * u.z + fo.z * u.y);
        let qn = sqrt(dot(sd, sd) + 2.0 * dot(so, so));
        tau = 0.5 * (tau0 + sqrt(tau0 * tau0 + 18.0 * 1.41421356 * P.smag * P.smag * qn / rho));
    }
    let keep = 1.0 - 1.0 / tau;
    // the trace (bulk) part relaxes on its own time: a high bulk viscosity damps sound waves
    let keep_b = select(keep, 1.0 - 1.0 / P.bulk, P.bulk > 0.0);
    let tr = (pd.x + pd.y + pd.z) / 3.0;
    let guo = 1.0 - 0.5 / tau;
    //#for k
    {
        let c = $c;
        let qp = dot(c * c, pd) + 2.0 * dot(vec3<f32>(c.x * c.y, c.x * c.z, c.y * c.z), po) - tr;
        let s = guo * $w * dot(3.0 * (c - u) + 9.0 * dot(c, u) * c, fo);
        // the non-equilibrium part keeps its first moment, -F/2 (Guo's scheme), and its second (Π)
        fb[$ku * n + i] = eq[$k] + $w * (4.5 * (keep * qp + (keep_b - keep) * tr * (dot(c, c) - 1.0)) - 1.5 * keep * dot(c, fo)) + s - $w;
    }
    //#end
}
