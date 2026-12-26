#![windows_subsystem = "windows"]
mod icon;
mod ui;

fn main() -> eframe::Result {
    let opt = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("SiDi CardKit")
            .with_inner_size([1180.0, 780.0])
            .with_min_inner_size([940.0, 600.0])
            .with_icon(ui::icon()),
        ..Default::default()
    };
    eframe::run_native("SiDi CardKit", opt, Box::new(|cc| Ok(Box::new(ui::App::new(cc)))))
}
