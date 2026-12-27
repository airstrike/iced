//! A reusable view may be measured with a temporary tree before final layout.
#![cfg(debug_assertions)]

use iced_widget::component::{Component, component};
use iced_widget::core::layout::{self, Limits};
use iced_widget::core::widget::Tree;
use iced_widget::core::{Event, Layout, Rectangle, Shell, Size, Widget, mouse, shell, window};
use iced_widget::{Action, responsive, space};

use std::cell::Cell;

struct Marker<'a>(&'a Cell<u32>);

impl<'a> Component<'a, (), (), ()> for Marker<'a> {
    type State = Option<u32>;
    type Event = ();

    fn update(&self, _: &mut Self::State, (): (), _: &()) -> Option<()> {
        None
    }

    fn listen(&self, _: &Self::State, _: &Event, _: Rectangle, _: mouse::Cursor) -> Action<()> {
        Action::publish(())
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
    layout::remeasure(|| {
        view.layout(&mut probe, &(), &limits);
        assert_eq!(probe.children[0].size.width, 2.);
        view.layout(&mut mounted, &(), &limits);
        assert_eq!(mounted.children[0].size.width, 1.);
    });
    assert_eq!(sequence.get(), 2);
}

#[test]
fn a_local_rebuild_of_scoped_geometry_requests_enclosing_layout_at_the_same_size() {
    let sequence = Cell::new(0);
    let mut view = component(Marker(&sequence));
    let mut tree = Tree::new(&view);
    tree.diff(&mut view);
    let limits = Limits::new(Size::ZERO, Size::new(120., 24.));
    layout::remeasure(|| view.layout(&mut tree, &(), &limits));

    let mut update = || {
        let mut bus = shell::Bus::new();
        let mut shell = Shell::new(&window::Headless, shell::Waker::noop(), &mut bus);
        let layout = Layout::new(tree.size);
        view.update(
            &mut tree,
            &Event::Mouse(mouse::Event::CursorEntered),
            layout,
            mouse::Cursor::Unavailable,
            &(),
            &mut shell,
            &layout.bounds(),
        );
        assert_eq!(tree.size, Size::new(1., 1.));
        shell.invalidation()
    };

    assert_eq!(update(), shell::Invalidation::Layout(shell::Diff::Skip));
    assert_eq!(update(), shell::Invalidation::Overlay);
    assert_eq!(sequence.get(), 1);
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
