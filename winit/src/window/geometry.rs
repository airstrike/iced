use crate::core::{Point, Rectangle, Size, window};
use crate::runtime::window::Geometry;
use winit::monitor::MonitorHandle;
use winit::window::Window;

pub(crate) fn geometry(window: &Window, scale: f32) -> Option<Geometry> {
    let monitor = window.current_monitor()?;
    let dpi = window.scale_factor();
    let position = window.outer_position().ok()?.to_logical::<f32>(dpi);
    let outer = window.outer_size().to_logical::<f32>(dpi);
    let inner = window.inner_size().to_logical::<f32>(f64::from(scale));
    let origin = monitor.position().to_logical::<f32>(dpi);
    Some(Geometry {
        bounds: Rectangle::new(
            Point::new(position.x, position.y),
            Size::new(outer.width, outer.height),
        ),
        work_area: work_area(&monitor, Point::new(origin.x, origin.y))?,
        size: Size::new(inner.width, inner.height),
        scale: scale / dpi as f32,
        mode: if window.is_visible().unwrap_or(true) {
            crate::conversion::mode(window.fullscreen())
        } else {
            window::Mode::Hidden
        },
        maximized: window.is_maximized(),
    })
}

#[cfg(target_os = "macos")]
fn work_area(monitor: &MonitorHandle, origin: Point) -> Option<Rectangle> {
    use objc2::rc::Retained;
    use objc2_app_kit::NSScreen;
    use objc2_foundation::MainThreadMarker;
    use winit::platform::macos::MonitorHandleExtMacOS;

    let screens = NSScreen::screens(MainThreadMarker::new()?);
    let target = monitor.ns_screen()?;
    let screen = screens
        .iter()
        .find(|screen| Retained::as_ptr(screen).cast_mut().cast() == target)?;
    let frame = screen.frame();
    let visible = screen.visibleFrame();
    Some(insets(origin, frame, visible))
}

#[cfg(target_os = "macos")]
fn insets(
    origin: Point,
    frame: objc2_foundation::NSRect,
    visible: objc2_foundation::NSRect,
) -> Rectangle {
    // AppKit measures upwards from the lower left. Apply the insets to
    // winit's desktop origin, including on monitors left of the primary.
    let top = frame.origin.y + frame.size.height - (visible.origin.y + visible.size.height);
    Rectangle {
        x: origin.x + (visible.origin.x - frame.origin.x) as f32,
        y: origin.y + top as f32,
        width: visible.size.width as f32,
        height: visible.size.height as f32,
    }
}

#[cfg(not(target_os = "macos"))]
fn work_area(monitor: &MonitorHandle, origin: Point) -> Option<Rectangle> {
    let size = monitor.size().to_logical::<f32>(monitor.scale_factor());
    Some(Rectangle::new(origin, Size::new(size.width, size.height)))
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn desktop_bounds_exclude_menu_and_dock_on_an_offset_display() {
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    let frame = NSRect::new(NSPoint::new(-1440., 120.), NSSize::new(1440., 900.));
    let visible = NSRect::new(NSPoint::new(-1380., 120.), NSSize::new(1380., 876.));
    let desktop = insets(Point::new(-1440., -120.), frame, visible);
    assert_eq!(
        desktop,
        Rectangle::new(Point::new(-1380., -96.), Size::new(1380., 876.))
    );
}
