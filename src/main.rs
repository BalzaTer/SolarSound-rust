#![forbid(unsafe_code)]

mod ui;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let icon = ui::window_icon()?;
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 760.0])
            .with_min_inner_size([900.0, 680.0])
            .with_icon(icon),
        ..Default::default()
    };

    eframe::run_native(
        "SolarSound",
        options,
        Box::new(|context| Ok(Box::new(ui::SolarSoundApp::new(context)?))),
    )?;
    Ok(())
}
