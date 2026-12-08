"""Reference for src/topopt.rs: the 2014 educational 3D SIMP code (top3d, Liu & Tovar) ported to
NumPy/SciPy with an assembled stiffness matrix and a direct solve, on the same grid numbering and
the same cantilever / half-MBB problems as topopt::cantilever and topopt::mbb.

    python3 top3d_ref.py cantilever 60 20 4 0.3 1.5 out/
    python3 top3d_ref.py mbb 60 20 1 0.5 1.5 out/

Writes <problem>-ref.csv (iteration history) and <problem>-ref-NXxNYxNZ.f32 (densities, x fastest).
"""
import sys, os, time
import numpy as np
import scipy.sparse as sp
from scipy.sparse.linalg import spsolve


def brick(nu):
    # 2x2x2 Gauss, unit cube, E = 1; local node a = i + 2j + 4k
    lam = nu / ((1 + nu) * (1 - 2 * nu)); mu = 1 / (2 * (1 + nu))
    D = np.zeros((6, 6)); D[:3, :3] = lam; D[np.arange(3), np.arange(3)] += 2 * mu; D[3:, 3:] = np.eye(3) * mu
    s = np.array([[(a >> c) & 1 for c in range(3)] for a in range(8)]) * 2 - 1
    K = np.zeros((24, 24)); g = 1 / np.sqrt(3)
    for gp in range(8):
        xi = np.array([g if (gp >> c) & 1 else -g for c in range(3)])
        f = 1 + s * xi
        dN = np.stack([s[:, c] / 8 * np.prod(np.delete(f, c, axis=1), axis=1) for c in range(3)], axis=1) * 2
        B = np.zeros((6, 24))
        for a in range(8):
            dx, dy, dz = dN[a]
            B[0, 3*a] = dx; B[1, 3*a+1] = dy; B[2, 3*a+2] = dz
            B[3, 3*a] = dy; B[3, 3*a+1] = dx; B[4, 3*a+1] = dz; B[4, 3*a+2] = dy; B[5, 3*a] = dz; B[5, 3*a+2] = dx
        K += B.T @ D @ B * 0.125
    return K


def problem(kind, nx, ny, nz):
    px, py, pz = nx + 1, ny + 1, nz + 1
    node = lambda i, j, k: i + px * (j + py * k)
    ndof = 3 * px * py * pz
    fixed = np.zeros(ndof, bool); F = np.zeros(ndof)
    for k in range(pz):
        if kind == 'cantilever':
            for j in range(py):
                v = node(0, j, k); fixed[3*v:3*v+3] = True
            F[3 * node(nx, 0, k) + 1] = -1
        else:
            for j in range(py):
                fixed[3 * node(0, j, k)] = True
            fixed[3 * node(nx, 0, k) + 1] = True
            F[3 * node(0, ny, k) + 1] = -1 / pz
    if kind == 'mbb':
        for j in range(py):
            fixed[3 * node(0, j, 0) + 2] = True
    return fixed, F


def main():
    kind, nx, ny, nz, vf, rmin, out = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]), float(sys.argv[5]), float(sys.argv[6]), sys.argv[7]
    penal, Emin, E0, nu, move, maxloop, tolx = 3.0, 1e-9, 1.0, 0.3, 0.2, 200, 0.01
    px, py = nx + 1, ny + 1
    nele = nx * ny * nz
    KE = brick(nu)
    e = np.arange(nele); i, j, k = e % nx, (e // nx) % ny, e // (nx * ny)
    base = i + px * (j + py * k)
    off = np.array([(a & 1) + px * ((a >> 1) & 1) + px * py * (a >> 2) for a in range(8)])
    nodes = base[:, None] + off[None, :]
    edof = (3 * nodes[:, :, None] + np.arange(3)[None, None, :]).reshape(nele, 24)
    iK = np.repeat(edof, 24, axis=1).ravel(); jK = np.tile(edof, (1, 24)).ravel()
    fixed, F = problem(kind, nx, ny, nz)
    free = np.where(~fixed)[0]
    # filter (top3d: neighbours within ceil(rmin) - 1, weight rmin - distance)
    m = int(np.ceil(rmin)) - 1
    rows, cols, vals = [], [], []
    for dk in range(-m, m + 1):
        for dj in range(-m, m + 1):
            for di in range(-m, m + 1):
                w = rmin - np.sqrt(di*di + dj*dj + dk*dk)
                if w <= 0: continue
                a, b, c = i + di, j + dj, k + dk
                ok = (a >= 0) & (b >= 0) & (c >= 0) & (a < nx) & (b < ny) & (c < nz)
                rows.append(e[ok]); cols.append((a + nx * (b + ny * c))[ok]); vals.append(np.full(ok.sum(), w))
    H = sp.csr_matrix((np.concatenate(vals), (np.concatenate(rows), np.concatenate(cols))), shape=(nele, nele))
    Hs = np.asarray(H.sum(axis=1)).ravel()
    x = np.full(nele, vf); xPhys = x.copy()
    U = np.zeros(F.shape)
    hist = []
    change, loop = 1.0, 0
    while change > tolx and loop < maxloop:
        loop += 1; t0 = time.time()
        sK = (KE.ravel()[None, :] * (Emin + xPhys[:, None] ** penal * (E0 - Emin))).ravel()
        K = sp.csc_matrix((sK, (iK, jK)), shape=(F.size, F.size))
        K = K[free][:, free]
        U[:] = 0; U[free] = spsolve(K, F[free])
        ue = U[edof]
        ce = np.einsum('ij,jk,ik->i', ue, KE, ue)
        c = float(((Emin + xPhys ** penal * (E0 - Emin)) * ce).sum())
        dc = -penal * (E0 - Emin) * xPhys ** (penal - 1) * ce
        dv = np.ones(nele)
        dc = H @ (dc / Hs); dv = H @ (dv / Hs)
        l1, l2 = 0.0, 1e9
        while (l2 - l1) / (l1 + l2) > 1e-3:
            lmid = 0.5 * (l2 + l1)
            xnew = np.maximum(0, np.maximum(x - move, np.minimum(1, np.minimum(x + move, x * np.sqrt(-dc / dv / lmid)))))
            xPhys = (H @ xnew) / Hs
            if xPhys.sum() > vf * nele: l1 = lmid
            else: l2 = lmid
        change = np.abs(xnew - x).max(); x = xnew
        hist.append((loop, c, xPhys.mean(), change, time.time() - t0))
        print(f' It.:{loop:4d} Obj.:{c:11.4f} Vol.:{xPhys.mean():7.3f} ch.:{change:7.3f}')
    os.makedirs(out, exist_ok=True)
    with open(f'{out}/{kind}-ref.csv', 'w') as f:
        f.write('iter,compliance,volume,change,seconds\n')
        for h in hist: f.write(','.join(map(str, h)) + '\n')
    xPhys.astype('<f4').tofile(f'{out}/{kind}-ref-{nx}x{ny}x{nz}.f32')


main()
