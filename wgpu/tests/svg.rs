//! Vector images drawn by the headless `wgpu` renderer and read back.
#![cfg(feature = "svg")]
use iced_wgpu::Renderer;
use iced_wgpu::core::renderer::{self, Headless, Renderer as _};
use iced_wgpu::core::svg::{Handle, Renderer as _, Svg};
use iced_wgpu::core::{Color, Rectangle, Size};

use std::pin::pin;
use std::task::{Context, Poll, Waker};

const CIRCLE: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle cx="5" cy="5" r="4.7" fill="#fff"/></svg>"##;

/// A white image on a white background is invisible, unless its edges are
/// multiplied by their alpha twice.
#[test]
fn edges_are_not_darkened() {
    let Some(mut renderer) = headless() else {
        return;
    };

    for color in [None, Some(Color::WHITE)] {
        let size = Size::new(33, 33);
        let bounds = Rectangle::with_size(Size::new(33.0, 33.0));

        let mut svg = Svg::new(Handle::from_memory(CIRCLE));
        svg.color = color;

        renderer.reset(bounds);
        renderer.draw_svg(svg, bounds, bounds);

        let pixels = Headless::screenshot(&mut renderer, size, 1.0, Color::WHITE);
        let darkest = pixels.iter().min();

        assert!(darkest >= Some(&254), "{darkest:?} with {color:?}");
    }
}

fn headless() -> Option<Renderer> {
    let renderer = block_on(<Renderer as Headless>::new(
        renderer::Settings::default(),
        None,
    ));

    if renderer.is_none() {
        eprintln!("skipped: no wgpu adapter is available");
    }

    renderer
}

fn block_on<T>(future: impl Future<Output = T>) -> T {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());

    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut context) {
            return output;
        }

        std::thread::yield_now();
    }
}
