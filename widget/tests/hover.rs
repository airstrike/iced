//! Hover controls keep keyboard access without a pointer over the base.
use iced_test::Simulator;
use iced_widget::core::keyboard::key::Named;
use iced_widget::core::widget::operation::focusable;
use iced_widget::{Id, Theme, Widget};

fn fields() -> impl Widget<&'static str> {
    let field = |id: &'static str| {
        iced_widget::text_input("", "")
            .id(id)
            .on_input(|_| "edited")
            .on_submit(id)
    };
    iced_widget::hover(field("base").width(160), field("top"))
}

#[test]
fn focused_top_receives_enter_after_rebuild_before_redraw() {
    let mut ui = Simulator::new(fields());
    ui.operate(&mut focusable::focus(Id::new("top")));
    ui.draw(&Theme::Light);
    ui = ui.rebuild(fields());
    let _ = ui.tap_key(Named::Enter);
    assert!(ui.drain().eq(["top"]));
}

#[test]
fn enter_follows_focus_before_redraw() {
    let mut ui = Simulator::new(fields());
    for id in ["base", "top", "base"] {
        ui.operate(&mut focusable::focus(Id::new(id)));
        let _ = ui.tap_key(Named::Enter);
        assert!(ui.drain().eq([id]), "Enter should reach {id}");
    }
    ui.operate(&mut focusable::unfocus());
    let _ = ui.tap_key(Named::Enter);
    assert_eq!(ui.drain().next(), None);
}
