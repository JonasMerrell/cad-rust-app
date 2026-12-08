"""Pictures for the topology optimiser benchmarks: python3 plot.py <dir>
Reads the .f32 density files and .csv histories written by `topopt::tests::bench` (TOPOPT_BENCH_OUT)
and top3d_ref.py, and writes PNGs beside them."""
import sys, glob, os, re
import numpy as np
import matplotlib
matplotlib.use('Agg')
import matplotlib.pyplot as plt

d = sys.argv[1]


def load(path):
    nx, ny, nz = map(int, re.search(r'(\d+)x(\d+)x(\d+)\.f32$', path).groups())
    return np.fromfile(path, '<f4').reshape(nz, ny, nx)


def slab(name):
    mine, ref = load(glob.glob(f'{d}/{name}-[0-9]*.f32')[0]), load(glob.glob(f'{d}/{name}-ref-*.f32')[0])
    fig, ax = plt.subplots(2, 1, figsize=(8, 6))
    for a, x, t in [(ax[0], mine, 'rCAD (src/topopt.rs)'), (ax[1], ref, 'reference (top3d port)')]:
        img = x.mean(axis=0)
        full = np.hstack([img[:, ::-1], img]) if name == 'mbb' else img  # mirror the half beam
        a.imshow(1 - full, cmap='gray', origin='lower', vmin=0, vmax=1)
        a.set_title(t); a.axis('off')
    fig.tight_layout(); fig.savefig(f'{d}/{name}-compare.png', dpi=110); plt.close(fig)


def voxels(name, thr=0.5):
    for path in glob.glob(f'{d}/{name}*.f32'):
        x = load(path)
        fig = plt.figure(figsize=(9, 5)); a = fig.add_subplot(projection='3d')
        filled = (x > thr).transpose(2, 1, 0)  # x, y, z
        a.voxels(filled, facecolors='#7aa6d9', edgecolor='#2d4f7a', linewidth=0.1)
        a.set_box_aspect(filled.shape, zoom=1.6); a.view_init(elev=20, azim=-55); a.axis('off')
        fig.subplots_adjust(0, 0, 1, 1); fig.savefig(path[:-4] + '.png', dpi=110, bbox_inches='tight'); plt.close(fig)


def history():
    fig, ax = plt.subplots(1, 2, figsize=(10, 3.5))
    for csv in sorted(glob.glob(f'{d}/*.csv')):
        h = np.genfromtxt(csv, delimiter=',', names=True)
        lab = os.path.basename(csv)[:-4]
        ax[0].semilogy(h['iter'], h['compliance'], label=lab)
        ax[1].plot(h['iter'], h['volume'], label=lab)
    ax[0].set_title('compliance'); ax[1].set_title('volume fraction'); ax[0].legend(fontsize=7)
    fig.tight_layout(); fig.savefig(f'{d}/history.png', dpi=110); plt.close(fig)


if glob.glob(f'{d}/mbb-ref-*.f32'): slab('mbb')
if glob.glob(f'{d}/cantilever-ref-*.f32'): slab('cantilever')
for n in ['cantilever', 'cantilever-projection', 'bracket']:
    if glob.glob(f'{d}/{n}*.f32'): voxels(n)
history()
