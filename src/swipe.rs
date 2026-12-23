// SPDX-License-Identifier: GPL-3.0-only

//! Shows one picture out of several. It follows a finger to the sides and reports where to go when it is lifted.

use cosmic::{
    Element, Renderer, Theme,
    iced::{
        Event, Length, Rectangle, Size, Vector,
        core::{
            Clipboard, Layout, Renderer as _, Shell, Widget, layout, mouse, renderer, touch,
            widget::{Tree, tree},
        },
    },
};

/// Movement below this is a tap
const SLOP: f32 = 8.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Swipe {
    Tap,
    Previous,
    Next,
    /// Up or down: put the picture away
    Away,
}

/// What a finger wanted that moved by `x` and `y`
fn direction(x: f32, y: f32, width: f32) -> Option<Swipe> {
    let far = (width * 0.12).clamp(40.0, 140.0);
    if x.abs() < SLOP && y.abs() < SLOP {
        Some(Swipe::Tap)
    } else if x.abs() >= y.abs() {
        (x.abs() >= far).then_some(if x > 0.0 {
            Swipe::Previous
        } else {
            Swipe::Next
        })
    } else {
        (y.abs() >= far).then_some(Swipe::Away)
    }
}

#[derive(Default)]
struct State {
    finger: Option<(touch::Finger, cosmic::iced::Point)>,
    offset: Vector,
}

pub struct SwipeArea<'a, Message> {
    content: Element<'a, Message>,
    on_swipe: Box<dyn Fn(Swipe) -> Message + 'a>,
}

pub fn swipe_area<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    on_swipe: impl Fn(Swipe) -> Message + 'a,
) -> SwipeArea<'a, Message> {
    SwipeArea {
        content: content.into(),
        on_swipe: Box::new(on_swipe),
    }
}

impl<Message> Widget<Message, Theme, Renderer> for SwipeArea<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let node = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits);
        layout::Node::with_children(limits.max(), vec![node])
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let Event::Touch(event) = event else { return };
        match *event {
            touch::Event::FingerPressed { id, position } => {
                if state.finger.is_none() && layout.bounds().contains(position) {
                    state.finger = Some((id, position));
                    shell.capture_event();
                }
            }
            touch::Event::FingerMoved { id, position } => {
                if let Some((finger, start)) = state.finger
                    && finger == id
                {
                    let moved = position - start;
                    // One axis at a time
                    state.offset = if moved.x.abs() >= moved.y.abs() {
                        Vector::new(moved.x, 0.0)
                    } else {
                        Vector::new(0.0, moved.y)
                    };
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            touch::Event::FingerLifted { id, position } => {
                if let Some((finger, start)) = state.finger
                    && finger == id
                {
                    let moved = position - start;
                    *state = State::default();
                    if let Some(swipe) = direction(moved.x, moved.y, layout.bounds().width) {
                        shell.publish((self.on_swipe)(swipe));
                    }
                    shell.capture_event();
                    shell.request_redraw();
                }
            }
            touch::Event::FingerLost { id, .. } => {
                if state.finger.is_some_and(|x| x.0 == id) {
                    *state = State::default();
                    shell.request_redraw();
                }
            }
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let offset = tree.state.downcast_ref::<State>().offset;
        let Some(child) = layout.children().next() else {
            return;
        };
        renderer.with_layer(layout.bounds(), |renderer| {
            renderer.with_translation(offset, |renderer| {
                self.content.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    child,
                    cursor,
                    &(*viewport - offset),
                );
            });
        });
    }
}

impl<'a, Message: 'a> From<SwipeArea<'a, Message>> for Element<'a, Message> {
    fn from(area: SwipeArea<'a, Message>) -> Self {
        Element::new(area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions() {
        assert_eq!(direction(3.0, -2.0, 1280.0), Some(Swipe::Tap));
        assert_eq!(direction(-200.0, 40.0, 1280.0), Some(Swipe::Next));
        assert_eq!(direction(200.0, 40.0, 1280.0), Some(Swipe::Previous));
        assert_eq!(direction(20.0, 180.0, 1280.0), Some(Swipe::Away));
        // Too short for a decision
        assert_eq!(direction(60.0, 0.0, 1280.0), None);
    }
}
