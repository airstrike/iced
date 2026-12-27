//! A reusable view may be measured with a temporary tree before final layout.
#![cfg(debug_assertions)]

use iced_widget::component::{Component, component};
use iced_widget::core::{Size, Widget, layout::Limits, widget::Tree};
use iced_widget::{responsive, space};

use std::cell::Cell;

struct Marker<'a>(&'a Cell<u32>);

impl<'a> Component<'a, (), (), ()> for Marker<'a> {
    type State = Option<u32>;
    type Event = ();

    fn update(&self, _: &mut Self::State, (): (), _: &()) -> Option<()> {
        None
    }

    fn diff(&mut self, state: &mut Self::State) {
        let _ = state.get_or_insert_with(|| {
            let next = self.0.get() + 1;
            self.0.set(next);
            next
        });
    }

    fn view(&self, state: &Self::State) -> impl iced_widget::Widget<(), (), ()> + 'a {
        space()
            .width(state.expect("diff initializes each tree"))
            .height(1)
    }
}

#[test]
fn a_responsive_component_keeps_each_tree_independent_at_the_same_width() {
    let sequence = Cell::new(0);
    let mut view = responsive(|_| component(Marker(&sequence)));
    let mut mounted = Tree::new(&view);
    let mut probe = Tree::new(&view);
    let limits = Limits::new(Size::ZERO, Size::new(120., 24.));

    for (tree, width) in [(&mut mounted, 1.), (&mut probe, 2.)] {
        tree.diff(&mut view);
        view.layout(tree, &(), &limits);
        assert_eq!(tree.children[0].size.width, width);
    }

    view.layout(&mut mounted, &(), &limits);
    assert_eq!(mounted.children[0].size.width, 1.);
    assert_eq!(sequence.get(), 2);
}

#[test]
fn a_probe_between_diff_and_layout_does_not_replace_the_mounted_view() {
    let sequence = Cell::new(0);
    let mut view = component(Marker(&sequence));
    let mut mounted = Tree::new(&view);
    let mut probe = Tree::new(&view);
    let limits = Limits::new(Size::ZERO, Size::new(120., 24.));
    mounted.diff(&mut view);
    probe.diff(&mut view);
    view.layout(&mut probe, &(), &limits);
    assert_eq!(probe.size.width, 2.);
    view.layout(&mut mounted, &(), &limits);
    assert_eq!(mounted.size.width, 1.);
    assert_eq!(sequence.get(), 2);
}
