//! The flow solver on the GPU: wgpu compute shaders (`lbm.wgsl`), headless, on its own device.

use std::sync::{Arc, Mutex, OnceLock, Weak};

use super::{Q, Tables, W, feq};

const STEP: &str = include_str!("lbm.wgsl");

/// The step shader with its `//#for k` … `//#end` blocks written out for each of the 19 directions.
fn unrolled(src: &str) -> String {
    let mut out = String::new();
    let mut block: Option<Vec<&str>> = None;
    for line in src.lines() {
        match (line.trim(), &mut block) {
            ("//#for k", None) => block = Some(Vec::new()),
            ("//#end", Some(b)) => {
                for k in 0..Q {
                    let c = super::C[k];
                    let o = super::opp(k);
                    for l in b.iter() {
                        let l = l
                            .replace("$mxu", &format!("{}u", super::mirror(k, 0)))
                            .replace("$myu", &format!("{}u", super::mirror(k, 1)))
                            .replace("$mzu", &format!("{}u", super::mirror(k, 2)))
                            .replace("$ku", &format!("{k}u"))
                            .replace("$ou", &format!("{o}u"))
                            .replace("$k", &k.to_string())
                            .replace("$o", &o.to_string())
                            .replace("$cx", &format!("i32({})", c[0]))
                            .replace("$cy", &format!("i32({})", c[1]))
                            .replace("$cz", &format!("i32({})", c[2]))
                            .replace("$fx", &format!("{}.0", c[0]))
                            .replace("$fy", &format!("{}.0", c[1]))
                            .replace("$fz", &format!("{}.0", c[2]))
                            .replace("$c", &format!("vec3<f32>({}.0, {}.0, {}.0)", c[0], c[1], c[2]))
                            .replace("$w", &format!("{:?}", W[k]));
                        out.push_str(&l);
                        out.push('\n');
                    }
                }
                block = None;
            }
            (_, Some(b)) => b.push(line),
            (_, None) => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}
const MOMENTS: &str = include_str!("lbm_moments.wgsl");
const GROUP: u32 = 64;

/// The GPU, opened once per process (None: no usable adapter).
struct Ctx {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
    limits: wgpu::Limits,
}

/// The GPU, shared by the solvers that are running. It is closed when the last one is dropped: a
/// Vulkan device still open when the process exits can crash the driver's exit handlers.
fn ctx() -> Result<Arc<Ctx>, String> {
    static OPEN: Mutex<Weak<Ctx>> = Mutex::new(Weak::new());
    // no usable GPU stays so: don't look again every time
    static NONE: OnceLock<String> = OnceLock::new();
    if let Some(e) = NONE.get() {
        return Err(e.clone());
    }
    let mut open = OPEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = open.upgrade() {
        return Ok(c);
    }
    match open_gpu() {
        Ok(c) => {
            let c = Arc::new(c);
            *open = Arc::downgrade(&c);
            Ok(c)
        }
        Err(e) => Err(NONE.get_or_init(|| e).clone()),
    }
}

fn open_gpu() -> Result<Ctx, String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .map_err(|e| format!("no GPU: {e}"))?;
    let info = adapter.get_info();
    if info.device_type == wgpu::DeviceType::Cpu {
        return Err(format!("only a software GPU ({})", info.name));
    }
    let limits = adapter.limits();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("rcad flow solver"),
        required_features: wgpu::Features::empty(),
        required_limits: limits.clone(),
        ..Default::default()
    }))
    .map_err(|e| format!("GPU {}: {e}", info.name))?;
    Ok(Ctx { device, queue, name: format!("{} ({:?})", info.name, info.backend), limits })
}

/// The GPU's name when there is one, for estimates and reports.
pub fn available() -> Option<String> {
    ctx().ok().map(|c| c.name.clone())
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    nx: u32,
    ny: u32,
    nz: u32,
    n: u32,
    nu: f32,
    smag: f32,
    stride: u32,
    bulk: f32,
    force: [f32; 4],
}

pub(crate) struct Gpu {
    c: Arc<Ctx>,
    pub name: String,
    n: u32,
    nb: u32,
    groups: (u32, u32),
    step: wgpu::ComputePipeline,
    moments: wgpu::ComputePipeline,
    /// Step bind groups: A → B and B → A.
    bind: [wgpu::BindGroup; 2],
    /// Moments bind groups, reading A or B.
    mbind: [wgpu::BindGroup; 2],
    bc: wgpu::Buffer,
    force: wgpu::Buffer,
    mout: wgpu::Buffer,
    /// Which buffer holds the latest distributions (0: A).
    cur: usize,
}

fn storage(c: &Ctx, label: &str, data: &[u8], extra: wgpu::BufferUsages) -> wgpu::Buffer {
    use wgpu::util::DeviceExt;
    // an empty binding isn't allowed: pad to 16 bytes
    let pad = [0u8; 16];
    let contents = if data.is_empty() { &pad[..] } else { data };
    c.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage: wgpu::BufferUsages::STORAGE | extra })
}

fn entries<'a>(bufs: &[&'a wgpu::Buffer]) -> Vec<wgpu::BindGroupEntry<'a>> {
    bufs.iter().enumerate().map(|(i, b)| wgpu::BindGroupEntry { binding: i as u32, resource: b.as_entire_binding() }).collect()
}

impl Gpu {
    pub fn new(t: &Tables, u0: [f32; 3]) -> Result<Gpu, String> {
        let c = ctx()?;
        let n = t.flags.len() as u64;
        let fbytes = n * Q as u64 * 4;
        let most = (c.limits.max_storage_buffer_binding_size as u64).min(c.limits.max_buffer_size);
        if fbytes > most {
            return Err(format!("{} cells need {} MB per copy of the flow field, more than the GPU allows in one buffer ({} MB)", n, fbytes >> 20, most >> 20));
        }
        let device = &c.device;
        let groups_total = (n as u32).div_ceil(GROUP);
        let gx = groups_total.min(c.limits.max_compute_workgroups_per_dimension).max(1);
        let gy = groups_total.div_ceil(gx).max(1);
        let m = t.model;
        let params = Params {
            nx: t.n[0],
            ny: t.n[1],
            nz: t.n[2],
            n: n as u32,
            nu: m.nu,
            smag: m.smagorinsky,
            stride: gx * GROUP,
            bulk: m.bulk,
            force: [m.force[0], m.force[1], m.force[2], 0.0],
        };
        use wgpu::util::DeviceExt;
        let pbuf =
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("cfd params"), contents: bytemuck::bytes_of(&params), usage: wgpu::BufferUsages::UNIFORM });
        let flags = storage(&c, "cfd flags", bytemuck::cast_slice(&t.flags), wgpu::BufferUsages::empty());
        let bc = storage(&c, "cfd bc", bytemuck::cast_slice(&t.bc), wgpu::BufferUsages::COPY_DST);
        let bidx = storage(&c, "cfd bidx", bytemuck::cast_slice(&t.bidx), wgpu::BufferUsages::empty());
        let qs = storage(&c, "cfd q", bytemuck::cast_slice(&t.q), wgpu::BufferUsages::empty());
        let nb = t.bcells.len() as u32;
        let init_force: Vec<[f32; 4]> = vec![[0.0, 0.0, 0.0, -1.0]; nb.max(1) as usize];
        let force = storage(&c, "cfd force", bytemuck::cast_slice(&init_force), wgpu::BufferUsages::COPY_SRC);
        let make_f = |label: &str| {
            let b = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: fbytes,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            for k in 0..Q {
                let v = vec![feq(k, 1.0, u0) - W[k]; n as usize];
                c.queue.write_buffer(&b, k as u64 * n * 4, bytemuck::cast_slice(&v));
            }
            b
        };
        let fa = make_f("cfd f A");
        let fb = make_f("cfd f B");
        let mout = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cfd moments"),
            size: n * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("lbm"), source: wgpu::ShaderSource::Wgsl(unrolled(STEP).into()) });
        let mmodule = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("lbm moments"), source: wgpu::ShaderSource::Wgsl(MOMENTS.into()) });
        let step = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("lbm step"),
            layout: None,
            module: &module,
            entry_point: Some("step"),
            compilation_options: Default::default(),
            cache: None,
        });
        let moments = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("lbm moments"),
            layout: None,
            module: &mmodule,
            entry_point: Some("moments"),
            compilation_options: Default::default(),
            cache: None,
        });
        let sl = step.get_bind_group_layout(0);
        let ml = moments.get_bind_group_layout(0);
        let bind = [
            device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &sl, entries: &entries(&[&pbuf, &flags, &bc, &bidx, &qs, &fa, &fb, &force]) }),
            device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &sl, entries: &entries(&[&pbuf, &flags, &bc, &bidx, &qs, &fb, &fa, &force]) }),
        ];
        let mbind = [
            device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &ml, entries: &entries(&[&pbuf, &flags, &fa, &mout]) }),
            device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &ml, entries: &entries(&[&pbuf, &flags, &fb, &mout]) }),
        ];
        Ok(Gpu { name: c.name.clone(), c, n: n as u32, nb, groups: (gx, gy), step, moments, bind, mbind, bc, force, mout, cur: 0 })
    }

    pub fn run(&mut self, steps: u32) {
        // a few hundred steps per submission keeps the GPU busy without one huge command buffer
        let mut left = steps;
        while left > 0 {
            let batch = left.min(200);
            let mut enc = self.c.device.create_command_encoder(&Default::default());
            for _ in 0..batch {
                let mut pass = enc.begin_compute_pass(&Default::default());
                pass.set_pipeline(&self.step);
                pass.set_bind_group(0, &self.bind[self.cur], &[]);
                pass.dispatch_workgroups(self.groups.0, self.groups.1, 1);
                drop(pass);
                self.cur ^= 1;
            }
            self.c.queue.submit([enc.finish()]);
            left -= batch;
        }
        let _ = self.c.device.poll(wgpu::PollType::wait_indefinitely());
    }

    fn read(&self, src: &wgpu::Buffer, bytes: u64, before: impl FnOnce(&mut wgpu::CommandEncoder)) -> Vec<u8> {
        let d = &self.c.device;
        let staging = d.create_buffer(&wgpu::BufferDescriptor {
            label: Some("cfd readback"),
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = d.create_command_encoder(&Default::default());
        before(&mut enc);
        enc.copy_buffer_to_buffer(src, 0, &staging, 0, bytes);
        self.c.queue.submit([enc.finish()]);
        staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        let _ = d.poll(wgpu::PollType::wait_indefinitely());
        let out = staging.slice(..).get_mapped_range().map(|v| v.to_vec()).unwrap_or_default();
        staging.unmap();
        out
    }

    pub fn moments(&mut self) -> Vec<[f32; 4]> {
        let (pipe, bind, groups) = (&self.moments, &self.mbind[self.cur], self.groups);
        let bytes = self.read(&self.mout, self.n as u64 * 16, |enc| {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        });
        bytemuck::pod_collect_to_vec(&bytes)
    }

    pub fn forces(&mut self) -> Vec<[f32; 4]> {
        if self.nb == 0 {
            return Vec::new();
        }
        let bytes = self.read(&self.force, self.nb as u64 * 16, |_| {});
        bytemuck::pod_collect_to_vec(&bytes)
    }

    pub fn set_bc(&mut self, entry: u32, v: [f32; 4]) {
        self.c.queue.write_buffer(&self.bc, entry as u64 * 16, bytemuck::cast_slice(&[v]));
    }
}
