//! Covers the input-to-animation transition used by the launcher's path hold.
use gpui::{
    AnyWindowHandle, Application, Context, MouseButton, MouseDownEvent, PlatformInput, Window,
    WindowOptions, div, point, prelude::*, px,
};
use std::{cell::Cell, rc::Rc};

struct HoldTarget(Rc<Cell<bool>>);

impl Render for HoldTarget {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let pressed = self.0.clone();
        div()
            .size_full()
            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                // Dispatch has no current view, unlike the render pass.
                window.request_animation_frame();
                pressed.set(true);
            })
    }
}

#[test]
#[ignore = "Requires a desktop session for a hidden GPUI window"]
fn mouse_down_can_request_a_frame_outside_render() {
    let pressed = Rc::new(Cell::new(false));
    let flag = pressed.clone();
    Application::new().run(move |cx| {
        let options = WindowOptions {
            show: false,
            focus: false,
            ..Default::default()
        };
        let window = cx
            .open_window(options, |_, cx| cx.new(|_| HoldTarget(flag)))
            .unwrap();
        AnyWindowHandle::from(window)
            .update(cx, |_, w, cx| {
                w.draw(cx).clear();
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position: point(px(40.), px(40.)),
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                w.remove_window();
            })
            .unwrap();
        cx.quit();
    });
    assert!(pressed.get(), "the mouse-down callback must finish");
}
