// No console window behind the editor on Windows; the CLI modes attach to the parent console.
#![cfg_attr(windows, windows_subsystem = "windows")]
#![recursion_limit = "256"]

mod agent;
mod app;
mod layout;
mod asm_anim;
mod asm_anim_ui;
mod asm_ui;
mod build_cache;
mod cache_sync;
mod cam_build_cache;
mod assembly;
mod cam;
mod cam_3d;
mod cam_compare;
mod cam_contour;
mod cam_engrave;
mod cam_feed_schedule;
mod cam_jaws;
mod cam_job;
mod cam_machine;
mod cam_machine_ui;
mod cam_sheet;
mod cam_template;
mod cam_tool_import;
mod cam_part_job;
mod cam_paths;
mod cam_post;
mod cam_probe;
mod cam_cutting;
mod cam_hd;
mod cam_hd_mesh;
mod cam_hd_dev;
mod cam_hd_ui;
mod cam_sim;
mod cam_sim_cache;
mod cam_sim_saves;
mod cam_verify;
mod cam_vise;
mod cam_web;
mod cam_stock;
mod cam_ui;
mod palette;
mod parasolid;
mod camera;
mod claude;
mod claude_attach;
mod section_gizmo;
mod claude_chats;
mod claude_cli;
mod github_cli;
mod claude_ui;
mod dialog;
mod doc;
mod drawing;
mod drawing_export;
mod drawing_ui;
mod expr;
mod fea;
mod fea_adv;
mod fea_mesh;
mod fea_print;
mod fea_solve;
mod fea_ui;
mod fea_web;
mod topopt;
mod feature_handles;
mod circuit;
mod circuit_mcu;
mod circuit_mech;
mod circuit_plot;
mod circuit_solve;
mod circuit_wave;
mod circuit_wave_ui;
mod circuit_ui;
mod mcmaster;
mod mcmaster_ui;
mod mcu_cm0;
mod mcu_rom;
mod mcu_rp2040;
mod measure;
mod notes;
mod remote;
mod remote_ui;
mod pcb;
mod photo_mesh;
mod photo_ui;
mod photogrammetry;
mod pcb_erc;
mod pcb_export;
mod pcb_fab;
mod pcb_ipc;
mod pcb_kicad;
mod kicad_legacy;
mod kicad_libs;
mod kicad_lib_ui;
mod pcb_annotate;
mod pcb_tools_ui;
mod pcb_lib;
mod pcb_route;
mod pcb_sheet;
mod pcb_shove;
mod pcb_tune;
mod pcb_trace;
mod pcb_trace_ui;
mod pcb_ui;
mod digikey;
mod digikey_ui;
mod grabcad;
mod home;
mod icon_paths;
mod icons;
mod import;
mod kernel;
mod occ;
mod orca;
mod regions;
mod printing;
mod project;
mod rcnc;
mod render;
mod script;
mod script_api;
mod script_doc;
mod script_num;
mod script_ui;
mod sketch;
mod sketch_import;
mod sketch_infer;
mod serve;
mod session;
mod sketcher;
mod stdparts;
mod stock_parts;
mod stock_size;
// the flow solver (Simulation tabs with analysis flow); parts of it are for the tab's view, next
#[allow(dead_code)]
mod cfd;
mod gsim;
mod stdparts_ui;
mod text;
mod theme;
mod tree_ui;
mod units_switch;
mod value_step;
mod github_ui;
mod vcs;
mod vcs_ui;
mod viewport;
mod web_asm;
mod web_export;
mod web_pages;
mod worker;
mod workspace;

/// Command line help; `prog` is the name the program was started as (normally rcad).
fn usage(prog: &str) -> String {
    format!(
        "{prog} {}\n\nusage:\n  {prog} [part.json]                         open the editor\n  {prog} part.json --studio S [--part P]     open it on that Part Studio and part (OrcaSlicer's Edit in rCAD)\n  {prog} mcp                                 Model Context Protocol server on stdio (for AI agents)\n  {prog} run [--stop-on-error] [--defer] [--no-parts] script.json\n                                             run a JSON list of tool calls (see AGENTS.md)\n  {prog} script file.rhai [args…]            run a Rhai script with no window (see SCRIPTING.md)\n  {prog} chat --doc part.json --prompt TEXT  one request to Claude about a document, no window (JSON lines out)\n  {prog} github status|repos|clone|sync …     the GitHub account and projects, no window (JSON out)\n  {prog} serve [--port N] [--projects DIR]   serve this computer's projects to rCAD on the network (rcad serve --help)\n  {prog} web [NAME | URL]                    open a web page (the printer's Mainsail, ...) in rCAD's viewer; no NAME lists them\n  {prog} --version | --help",
        env!("CARGO_PKG_VERSION")
    )
}

fn main() -> eframe::Result {
    #[cfg(target_os = "macos")]
    extend_path_macos();
    let args: Vec<String> = std::env::args().collect();
    let prog = args.first().and_then(|a| std::path::Path::new(a).file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "rcad".into());
    #[cfg(windows)]
    if matches!(args.get(1).map(|s| s.as_str()), Some("run") | Some("script") | Some("chat") | Some("github") | Some("serve") | Some("web") | Some("--help") | Some("-h") | Some("--version") | Some("-V")) || args.get(1).map(|a| a.starts_with('-') && a != "--kernel-worker").unwrap_or(false) {
        // print to the terminal that started us (the MCP server talks over pipes and needs no console)
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
    }
    match args.get(1).map(|s| s.as_str()) {
        Some("mcp") => {
            agent::mcp_main();
            // simulation states still being written (`cam_sim_saves`)
            cam_sim_saves::flush(std::time::Duration::from_secs(120));
            return Ok(());
        }
        Some("run") => {
            const FLAGS: [&str; 3] = ["--stop-on-error", "--defer", "--no-parts"];
            let has = |f: &str| args[2..].iter().any(|a| a == f);
            let rest: Vec<&String> = args[2..].iter().filter(|a| !FLAGS.contains(&a.as_str())).collect();
            let (Some(path), 1) = (rest.first(), rest.len()) else {
                eprintln!("usage: {prog} run [--stop-on-error] [--defer] [--no-parts] script.json");
                std::process::exit(2);
            };
            if path.starts_with('-') {
                eprintln!("unknown option {path}\nusage: {prog} run [--stop-on-error] [--defer] [--no-parts] script.json");
                std::process::exit(2);
            }
            let code = agent::run_script(path, has("--stop-on-error"), has("--defer"), has("--no-parts"));
            // simulation states still being written (`cam_sim_saves`)
            cam_sim_saves::flush(std::time::Duration::from_secs(120));
            std::process::exit(code);
        }
        Some("chat") => {
            opencascade_sys::extra::ex_messages_to_stderr();
            std::process::exit(claude_cli::main(&args[2..]));
        }
        Some("github") => std::process::exit(github_cli::main(&args[2..])),
        Some("serve") => std::process::exit(serve::main(&args[2..])),
        Some("web") => std::process::exit(web_pages::cli(&args[2..])),
        Some("script") => {
            let Some(path) = args.get(2) else {
                eprintln!("usage: {prog} script file.rhai [args…]");
                std::process::exit(2);
            };
            // stdout carries the script's prints and result: keep OpenCascade's chatter off it
            opencascade_sys::extra::ex_messages_to_stderr();
            match script_api::run_file(path, &args[3..]) {
                Ok(v) => {
                    if !v.is_null() {
                        println!("{}", serde_json::to_string(&v).unwrap_or_default());
                    }
                    std::process::exit(0);
                }
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        Some("--help") | Some("-h") | Some("help") => {
            println!("{}", usage(&prog));
            return Ok(());
        }
        Some("--version") | Some("-V") | Some("version") => {
            println!("{prog} {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--kernel-worker") => {}
        // (the machine importer reads STEP assemblies in a child process, see cam_machine::import_step)
        Some("--step-parts") if args.len() == 4 => std::process::exit(cam_machine::step_parts_main(&args[2], &args[3])),
        // (-psn_… is what older macOS Finder passes)
        Some(a) if a.starts_with('-') && !a.starts_with("-psn") => {
            eprintln!("unknown option {a}\n\n{}", usage(&prog));
            std::process::exit(2);
        }
        // how the slicer's "Edit in rCAD" starts rCAD: the document and the part to show
        Some(_) if args.len() <= 6 && orca::request_from_args(&args).is_some() => {}
        Some(a) if args.len() > 2 => {
            eprintln!("unexpected arguments after {a}\n\n{}", usage(&prog));
            std::process::exit(2);
        }
        _ => {}
    }
    if std::env::args().any(|a| a == "--kernel-worker") {
        worker::worker_main();
        return Ok(());
    }
    env_logger::init();
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        multisampling: render::MSAA as u16,
        // depth plus stencil: the stencil finds where a section view cuts through solid parts
        depth_buffer: 24,
        stencil_buffer: 8,
        // the window opens at the size it had last time
        viewport: egui::ViewportBuilder::default().with_inner_size(session::load_prefs().window.unwrap_or([1600.0, 1000.0])).with_min_inner_size([320.0, 400.0]).with_title("rCAD").with_app_id("rcad").with_icon(app_icon()),
        ..Default::default()
    };
    eframe::run_native("rCAD", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}

/// rCAD.app started from the Finder or the Dock gets only /usr/bin:/bin:/usr/sbin:/sbin, where git, gh,
/// claude and slicers installed by Homebrew or their own installers aren't. Add the places a login shell
/// would have, after the ones already there. Called first thing, before any other thread exists.
#[cfg(target_os = "macos")]
fn extend_path_macos() {
    use std::path::PathBuf;
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    // what path_helper reads for login shells
    let mut more: Vec<PathBuf> = vec![];
    let mut lists = vec![PathBuf::from("/etc/paths")];
    let mut extra: Vec<PathBuf> = std::fs::read_dir("/etc/paths.d").into_iter().flatten().flatten().map(|e| e.path()).collect();
    extra.sort();
    lists.extend(extra);
    for f in lists {
        if let Ok(text) = std::fs::read_to_string(&f) {
            more.extend(text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(PathBuf::from));
        }
    }
    more.extend(["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"].map(PathBuf::from));
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        more.extend([home.join(".local/bin"), home.join(".cargo/bin")]);
    }
    let before = dirs.len();
    for d in more {
        if !dirs.contains(&d) && d.is_dir() {
            dirs.push(d);
        }
    }
    if dirs.len() > before {
        if let Ok(p) = std::env::join_paths(dirs) {
            // SAFETY: no other thread is running yet
            unsafe { std::env::set_var("PATH", p) };
        }
    }
}

/// The window/taskbar icon: the sketched "r" alone, since title bars and taskbars show it at 16-32 px where
/// the full "rCAD" word can't be read. Menus and docks get every size from rcad.desktop (Linux) and the
/// rcad.ico embedded in the exe (Windows, see build.rs).
fn app_icon() -> std::sync::Arc<egui::IconData> {
    std::sync::Arc::new(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon/rcad-small-256.png")).unwrap_or_default())
}
