//! Initial native geometry only. Subsequent resizing belongs to the user and OS.
use rune::{App, Display, WindowSpec};

/// Run an ordinary main window, preserving its handles and secondary windows.
/// Fixture captures and explicit Rune tooling sizes use their original runners.
pub fn run_fitted<S: 'static>(app: App<S>, preferred: (f32, f32)) -> Result<(), String> {
    rune::try_run_windows_with_args(Default::default(), [], move |displays| {
        let mut main = WindowSpec::from_app("main", app);
        main.options.physical_size = initial_size(preferred, displays);
        [main]
    })
}

fn initial_size(preferred: (f32, f32), displays: &[Display]) -> Option<(u32, u32)> {
    // Wayland may report no primary display. Use a single output, never the
    // bounding box of a multi-monitor desktop.
    let display = displays
        .iter()
        .find(|display| display.primary)
        .or_else(|| displays.first())?;
    let scale = display.scale;
    let (width, height) = display.size;
    if width == 0 || height == 0 || !scale.is_finite() || scale <= 0.0 {
        return None;
    }

    // Rune reports physical display bounds, not the usable work area. Allow
    // room for borders, the title bar and desktop panels in logical points.
    // Use the full axis if needed to preserve the apps' 640 × 480 minimum.
    let available = (
        (f64::from(width) / scale - 32.0).max(640.0),
        (f64::from(height) / scale - 80.0).max(480.0),
    );
    let (w, h) = (f64::from(preferred.0), f64::from(preferred.1));
    // Leave Rune's normal logical sizing in place when there is ample space.
    if w <= available.0 && h <= available.1 {
        return None;
    }
    Some((
        (w.min(available.0) * scale).round() as u32,
        (h.min(available.1) * scale).round() as u32,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(size: (u32, u32), scale: f64) -> Display {
        Display {
            id: None,
            name: None,
            position: (0, 0),
            size,
            scale,
            primary: false,
        }
    }

    #[test]
    fn preferred_size_survives_on_a_large_or_unknown_desktop() {
        let size = (1440.0, 860.0);
        assert_eq!(initial_size(size, &[]), None);
        assert_eq!(initial_size(size, &[display((1920, 1080), 1.0)]), None);
        assert_eq!(initial_size(size, &[display((1280, 800), 0.0)]), None);
    }

    #[test]
    fn caps_normal_launches_to_one_screen_and_keeps_the_resize_minimum() {
        let laptop = display((1280, 800), 1.0);
        for size in [(1440.0, 860.0), (1280.0, 800.0)] {
            assert_eq!(
                initial_size(size, std::slice::from_ref(&laptop)),
                Some((1248, 720))
            );
            assert_eq!(
                initial_size(size, &[display((640, 480), 1.0)]),
                Some((640, 480))
            );
        }
        assert_eq!(initial_size((1024.0, 640.0), &[laptop]), None);
    }

    #[test]
    fn primary_display_and_its_scale_control_the_physical_size() {
        let external = display((3840, 2160), 1.0);
        let mut primary = display((1600, 1000), 1.25);
        primary.primary = true;
        assert_eq!(
            initial_size((1440.0, 860.0), &[external, primary]),
            Some((1560, 900))
        );
    }
}
