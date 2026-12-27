//! Continuity of keyboard focus and button presses across keyed column rebuilds.
use iced_test::Simulator;
use iced_test::simulator;
use iced_widget::core::Point;
use iced_widget::core::keyboard::key::Named;
use iced_widget::core::widget::operation::focusable;
use iced_widget::{Id, Widget, keyed};

fn fields(keys: &'static [&'static str]) -> impl Widget<&'static str> {
    iced_widget::keyed_column(keys.iter().map(|&key| {
        let field = iced_widget::text_input("", "")
            .id(key)
            .on_input(|_| "edited")
            .on_submit(key);
        (key.to_owned(), field)
    }))
}

#[test]
fn focus_follows_an_owned_key_through_swaps_insertions_and_removals() {
    let mut ui = Simulator::new(fields(&["a", "b", "c"]));
    ui.operate(&mut focusable::focus(Id::new("b")));

    let orders: &[&[&str]] = &[
        &["b", "a", "c"],
        &["x", "y", "b", "a", "c"],
        &["y", "b", "a", "c", "z"],
        &["x", "c", "d", "a", "b", "y", "z"],
        &["c", "b", "y"],
        &["c", "b"],
        &["c", "b", "d"],
        &["c", "b", "d"],
    ];
    for &order in orders {
        ui = ui.rebuild(fields(order));
        let _ = ui.tap_key(Named::Enter);
        assert!(ui.drain().eq(["b"]), "focus should follow b in {order:?}");
    }
}

#[test]
fn replacing_or_removing_a_key_drops_its_focus() {
    let original = &["a", "b", "c"];
    let mut ui = Simulator::new(fields(original));
    let orders: &[&[&str]] = &[&["a", "x", "c"], &["a", "c"], &[]];
    for &order in orders {
        ui.operate(&mut focusable::focus(Id::new("b")));
        ui = ui.rebuild(fields(order));
        let _ = ui.tap_key(Named::Enter);
        assert_eq!(ui.drain().next(), None);
        ui = ui.rebuild(fields(original));
        let _ = ui.tap_key(Named::Enter);
        assert_eq!(ui.drain().next(), None);
    }
}

fn button(index: usize) -> impl Widget<usize> {
    iced_widget::button(iced_widget::space())
        .width(80)
        .height(32)
        .on_press(index)
}

fn buttons(keys: [f32; 2]) -> impl Widget<usize> {
    // Floating point keys exercise the original Copy + PartialEq contract.
    iced_widget::keyed_column(
        keys.into_iter()
            .enumerate()
            .map(|(i, key)| (key, button(i))),
    )
}

#[test]
fn a_held_press_follows_a_copy_key_and_uses_the_current_handler() {
    let mut ui = Simulator::new(buttons([1.0, 2.0]));
    ui.point_at(Point::new(20.0, 16.0));
    let _ = ui.simulate(simulator::click().take(1));
    ui = ui.rebuild(buttons([2.0, 1.0]));
    let _ = ui.simulate(simulator::click().skip(1));
    assert_eq!(ui.drain().next(), None);

    let _ = ui.simulate(simulator::click().take(1));
    ui = ui.rebuild(buttons([1.0, 2.0]));
    ui.point_at(Point::new(20.0, 48.0));
    let _ = ui.simulate(simulator::click().skip(1));
    assert!(ui.drain().eq([1]));
}

#[test]
fn a_repeated_key_cannot_inherit_the_same_press_twice() {
    let mut ui = Simulator::new(buttons([1.0, 2.0]));
    ui.point_at(Point::new(20.0, 16.0));
    let _ = ui.simulate(simulator::click().take(1));
    ui = ui.rebuild(buttons([1.0, 1.0]));
    ui.point_at(Point::new(20.0, 48.0));
    let _ = ui.simulate(simulator::click().skip(1));
    assert_eq!(ui.drain().next(), None);
    let _ = ui.simulate(simulator::click());
    assert!(ui.drain().eq([1]));
}

#[test]
fn from_vecs_never_transfers_an_unpaired_press_to_a_new_key() {
    let view = |keys| keyed::Column::from_vecs(keys, vec![button(0), button(1)]);
    let mut ui = Simulator::new(view(vec![1]));
    ui.point_at(Point::new(20.0, 48.0));
    let _ = ui.simulate(simulator::click().take(1));
    ui = ui.rebuild(view(vec![1, 2, 3]));
    let _ = ui.simulate(simulator::click().skip(1));
    assert_eq!(ui.drain().next(), None);
    let _ = ui.simulate(simulator::click());
    assert!(ui.drain().eq([1]));
}
