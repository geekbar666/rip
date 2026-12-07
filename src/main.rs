// rip: a Minecraft launcher that looks like a terminal UI. Linux and Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]   // no console window on Windows
use rip::{app, img, mc, store};

use eframe::egui;

fn main() -> eframe::Result {
    // `rip dry VERSION LOADER`: download everything and write the java command to launcher.log, without starting it
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("dry") {
        let inst = store::Instance { id: "dry-run".into(), name: "dry run".into(), version: args.get(2).cloned().unwrap_or("1.21.4".into()),
            loader: args.get(3).cloned().unwrap_or("Vanilla".into()), loader_version: args.get(4).cloned().unwrap_or_default(), capes_mod: true };
        let auth = mc::Auth { name: "Tester".into(), uuid: "00000000-0000-0000-0000-000000000000".into(), token: "0".into(), xuid: String::new(), offline: true };
        let last = std::sync::Mutex::new(String::new());
        let r = mc::launch(&inst, &store::Settings::default(), &auth, &|s, d, t| {
            let l = format!("{s} {}", d * 4 / t.max(1));
            let mut g = last.lock().unwrap();
            if *g != l { println!("{s} {d}/{t}"); *g = l; }
        }, true);
        println!("{}", r.err().unwrap_or_default());
        print!("{}", std::fs::read_to_string(mc::instance_dir("dry-run").join("launcher.log")).unwrap_or_default());
        return Ok(());
    }

    let icon = img::decode(include_bytes!("../assets/icon.png")).ok().map(|i| egui::IconData { rgba: i.px, width: i.w as u32, height: i.h as u32 });
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("rip")
        .with_app_id("rip")
        .with_inner_size([900.0, 600.0])
        .with_min_inner_size([700.0, 460.0])
        .with_decorations(false);
    if let Some(i) = icon { viewport = viewport.with_icon(std::sync::Arc::new(i)); }
    let opts = eframe::NativeOptions {
        viewport,
        depth_buffer: 24,     // the 3D player preview
        multisampling: 4,
        ..Default::default()
    };
    eframe::run_native("rip", opts, Box::new(|cc| Ok(Box::new(app::App::new(cc)))))
}
