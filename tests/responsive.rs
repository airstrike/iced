//! When a [`Responsive`] builds its content.
//!
//! Some overlays are laid out again for every event. If the content was built
//! anew each time, a widget could not compare its status with the one it was
//! last drawn with, and would never request a redraw when it is hovered.
//!
//! [`Responsive`]: iced::widget::Responsive
use std::cell::Cell;

use iced::widget::{responsive, space};
use iced::{Element, Renderer, Theme, Widget};
use iced_test::simulator;

#[test]
fn content_is_only_built_again_for_another_size() {
    let count = Cell::new(0);
    let view: Element<'_, (), Theme, Renderer> = responsive(|_size| {
        count.set(count.get() + 1);
        space()
    })
    .boxed();

    let ui = simulator(view).resize((400.0, 300.0));
    let built = count.get();

    let ui = ui.resize((400.0, 300.0));
    assert_eq!(count.get(), built);

    let _ui = ui.resize((500.0, 300.0));
    assert_eq!(count.get(), built + 1);
}
