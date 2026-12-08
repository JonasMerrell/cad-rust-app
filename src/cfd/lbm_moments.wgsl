// Density and velocity of every cell from the distributions (see lbm.wgsl).

struct Params {
    nx: u32,
    ny: u32,
    nz: u32,
    n: u32,
    nu: f32,
    smag: f32,
    stride: u32,
    bulk: f32,
    force: vec4<f32>,
}

@group(0) @binding(0) var<uniform> PM: Params;
@group(0) @binding(1) var<storage, read> mflags: array<u32>;
@group(0) @binding(2) var<storage, read> mf: array<f32>;
@group(0) @binding(3) var<storage, read_write> mout: array<vec4<f32>>;

var<private> CX: array<i32, 19> = array<i32, 19>(0, 1, -1, 0, 0, 0, 0, 1, -1, 1, -1, 0, 0, 1, -1, 1, -1, 0, 0);
var<private> CY: array<i32, 19> = array<i32, 19>(0, 0, 0, 1, -1, 0, 0, 1, -1, 0, 0, 1, -1, -1, 1, 0, 0, 1, -1);
var<private> CZ: array<i32, 19> = array<i32, 19>(0, 0, 0, 0, 0, 1, -1, 0, 0, 1, -1, 1, -1, 0, 0, -1, 1, -1, 1);

@compute @workgroup_size(64)
fn moments(@builtin(global_invocation_id) gid: vec3<u32>) {
    let i = gid.x + gid.y * PM.stride;
    if i >= PM.n {
        return;
    }
    if (mflags[i] & 0xffu) != 0u {
        mout[i] = vec4<f32>(0.0);
        return;
    }
    var rho = 1.0;
    var j = vec3<f32>(0.0);
    for (var k = 0u; k < 19u; k++) {
        let g = mf[k * PM.n + i];
        rho += g;
        j += vec3<f32>(f32(CX[k]), f32(CY[k]), f32(CZ[k])) * g;
    }
    mout[i] = vec4<f32>(rho, (j + 0.5 * PM.force.xyz) / rho);
}
