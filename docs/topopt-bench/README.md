# Topology optimiser benchmarks

`src/topopt.rs` against the classic educational SIMP codes, on the same grids, loads and settings
(penalty 3, E_min = 1e-9, cone density filter, OC with move 0.2, stop at a change under 0.01 or 200
iterations).

| problem | rCAD | reference (`top3d_ref.py`) |
|---|---|---|
| half MBB beam 60×20×1, volume 0.5, r 1.5 | c = 218.525, 127 iterations | c = 218.530, 128 iterations |
| cantilever 60×20×4 (top3d's), volume 0.3, r 1.5 | c = 2416.05, 200 (max) | c = 2416.75, 198 |
| cantilever 96×32×16, volume 0.15, r 2, Heaviside β 1→16 | c = 9324.5, volume 0.1500, 79 iterations | — |

![MBB](mbb-compare.png)
![cantilever](cantilever-compare.png)
![cantilever with projection](cantilever-projection.png)

Run them (writes densities and histories to `$TOPOPT_BENCH_OUT`):

    TOPOPT_BENCH=mbb,cantilever,projection,timing TOPOPT_BENCH_OUT=out \
      cargo test --release topopt::tests::bench -- --ignored --nocapture
    python3 docs/topopt-bench/top3d_ref.py mbb 60 20 1 0.5 1.5 out
    python3 docs/topopt-bench/top3d_ref.py cantilever 60 20 4 0.3 1.5 out
    python3 docs/topopt-bench/plot.py out
