use gpui::{px, size, App, AppContext as _, Bounds, WindowBounds, WindowOptions};
use std::path::PathBuf;
use tessera_ui::WorkspaceView;

/// Prints warnings and errors from GPUI (renderer, fonts, GPU) to stderr; they were silent before.
struct Stderr;
impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            eprintln!("[{}] {}: {}", r.level(), r.target(), r.args());
        }
    }
    fn flush(&self) {}
}

fn main() {
    let _ = log::set_logger(&Stderr).map(|()| log::set_max_level(log::LevelFilter::Warn));
    let home: PathBuf = std::env::var_os("HOME").map(Into::into).unwrap_or_else(|| "/".into());
    // An explicit folder argument starts fresh there; with no argument the last workspace returns.
    let arg = std::env::args().nth(1).map(PathBuf::from);
    let restore = arg.is_none();
    let start = arg.unwrap_or_else(|| home.clone());
    let state = home.join("Library/Application Support/Tessera/workspace.json");
    // Crashes are written as text files next to the workspace, never sent anywhere.
    let crashes = home.join("Library/Application Support/Tessera/crashes");
    // First launch looks like Cosmil: dark. The user's own choice (Cmd-Option-Shift-T) replaces it.
    if let Some(dir) = state.parent() {
        let theme = dir.join("theme.txt");
        if !theme.exists() {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::write(&theme, "Dark");
        }
    }
    let waiting =tessera_core::crash::pending(&crashes).len();
    if waiting > 0 {
        eprintln!("tessera: {waiting} crash report(s) from earlier runs in {}", crashes.display());
    }
    tessera_core::crash::install(crashes, env!("CARGO_PKG_VERSION"));
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(900.), px(700.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                // A see-through, blurred window like Cosmil's; the view paints a mostly opaque
                // background over it so text stays readable.
                window_background: gpui::WindowBackgroundAppearance::Blurred,
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Tessera".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(gpui::point(px(12.), px(14.))),
                }),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| WorkspaceView::new(start.clone(), Some(state.clone()), restore, cx));
                let handle = view.read(cx).focus_handle().clone();
                window.focus(&handle, cx);
                view
            },
        )
        .unwrap();
        cx.activate(true);
    });
}
