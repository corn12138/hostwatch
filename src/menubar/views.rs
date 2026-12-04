//! Custom NSView classes: a non-drawing flipped container, a drawn shape and the popover root
//! that turns Escape into Back / close.

use objc2::{AllocAnyThread, ClassType};

use super::*;

define_class!(
    // SAFETY: NSView subclass with no extra requirements; `Plain` does not implement Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HostwatchPlainView"]
    pub(super) struct Plain;

    impl Plain {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

impl Plain {
    /// A non-drawing flipped container, so it gets no backing store of its own.
    pub(super) fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        unsafe { msg_send![Self::alloc(mtm), initWithFrame: frame] }
    }
}

#[derive(Clone, Debug)]
pub(super) enum Shape {
    /// Rounded group background; a tone adds a status-colored border.
    Card(Option<Tone>),
    Chart(Box<Chart>, bool),
    Bar(f64, Tone),
    Rule,
    Boxes(u32, u32),
}

pub(super) struct ShapeIvars {
    shape: RefCell<Shape>,
    /// Pointer x over a full chart, in view coordinates; drawn as a crosshair with a reading.
    hover: Cell<Option<f64>>,
}

define_class!(
    // SAFETY: NSView subclass with no extra requirements; `ShapeView` does not implement Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HostwatchShapeView"]
    #[ivars = ShapeIvars]
    pub(super) struct ShapeView;

    impl ShapeView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        // SAFETY: signature matches `-[NSView drawRect:]`.
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            draw(&self.ivars().shape.borrow(), self.bounds(), self.ivars().hover.get());
        }

        // SAFETY: signature matches `-[NSResponder mouseMoved:]`; sent by the tracking area.
        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            self.ivars().hover.set(Some(point.x));
            self.setNeedsDisplay(true);
        }

        // SAFETY: signature matches `-[NSResponder mouseExited:]`.
        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            self.ivars().hover.set(None);
            self.setNeedsDisplay(true);
        }
    }
);

impl ShapeView {
    pub(super) fn new(mtm: MainThreadMarker, shape: Shape, frame: NSRect) -> Retained<Self> {
        let interactive = matches!(shape, Shape::Chart(_, false));
        let this = Self::alloc(mtm).set_ivars(ShapeIvars {
            shape: RefCell::new(shape),
            hover: Cell::new(None),
        });
        let view: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        if interactive {
            // Only full charts follow the pointer; the area lives and dies with the view, and
            // AppKit sends nothing unless the pointer is over it while the popover is open.
            let options = NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::MouseEnteredAndExited
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect;
            // SAFETY: the view owns the area and outlives it.
            let area = unsafe {
                NSTrackingArea::initWithRect_options_owner_userInfo(
                    NSTrackingArea::alloc(),
                    NSRect::ZERO,
                    options,
                    Some(&view),
                    None,
                )
            };
            view.addTrackingArea(&area);
        }
        view
    }
}

pub(super) struct RootIvars {
    pub(super) controller: OnceCell<Weak<Controller>>,
}

define_class!(
    // SAFETY: NSView subclass with no extra requirements; `RootView` does not implement Drop.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HostwatchRootView"]
    #[ivars = RootIvars]
    pub(super) struct RootView;

    impl RootView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstResponder))]
        fn accepts_first_responder(&self) -> bool {
            true
        }

        // SAFETY: Escape is delivered as `cancelOperation:` through the responder chain.
        #[unsafe(method(cancelOperation:))]
        fn cancel_operation(&self, _sender: Option<&AnyObject>) {
            if let Some(controller) = self.ivars().controller.get().and_then(Weak::load) {
                controller.escape();
            }
        }
    }
);

define_class!(
    // SAFETY: NSButton subclass with no extra requirements; it does not implement Drop.
    #[unsafe(super(NSButton, NSControl, NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "HostwatchButton"]
    pub(super) struct FirstClickButton;

    impl FirstClickButton {
        // SAFETY: signature matches `-[NSView acceptsFirstMouse:]`.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&AnyObject>) -> bool {
            // The popover of a menu-bar app is often not the key window when it opens; without
            // this, the first click on a button only activates the window and does nothing.
            true
        }
    }
);

impl FirstClickButton {
    /// A push button sending `perform:` to `target`, pressed by the first click.
    pub(super) fn push(title: &NSString, target: &AnyObject) -> Retained<NSButton> {
        // SAFETY: the class method returns an autoreleased instance of the receiving class.
        unsafe {
            msg_send![
                Self::class(),
                buttonWithTitle: title,
                target: Some(target),
                action: Some(sel!(perform:))
            ]
        }
    }

    pub(super) fn checkbox(title: &NSString, target: &AnyObject) -> Retained<NSButton> {
        // SAFETY: as above.
        unsafe {
            msg_send![
                Self::class(),
                checkboxWithTitle: title,
                target: Some(target),
                action: Some(sel!(perform:))
            ]
        }
    }
}
