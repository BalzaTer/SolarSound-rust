#![forbid(unsafe_code)]
// En release sous Windows : pas de fenêtre de console derrière l'application.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ui;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let icon = ui::window_icon()?;
    let bootstrap = ui::load_app_bootstrap();
    let window_size = bootstrap.window_size();
    let window_position = bootstrap.window_position();
    let window_maximized = bootstrap.window_maximized();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size(window_size)
            .with_min_inner_size([900.0, 680.0])
            .with_position(window_position)
            .with_maximized(window_maximized)
            .with_icon(icon),
        ..Default::default()
    };

    eframe::run_native(
        "SolarSound",
        options,
        Box::new(move |context| Ok(Box::new(ui::SolarSoundApp::new(context, bootstrap)?))),
    )?;
    Ok(())
}
