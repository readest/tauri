// Copyright 2019-2024 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use std::{
  cell::RefCell,
  ffi::CString,
  os::raw::{c_long, c_ulong},
  sync::LazyLock,
};
use x11_dl::xlib;

const NET_WM_STATE_REMOVE: c_long = 0;
const NET_WM_STATE_ADD: c_long = 1;
const NET_ACTIVE_WINDOW_SOURCE_PAGER: c_long = 2;
const CURRENT_TIME: c_long = 0;
const CLIENT_MESSAGE: i32 = 33;
const SUBSTRUCTURE_REDIRECT_MASK: c_long = 1 << 20;
const SUBSTRUCTURE_NOTIFY_MASK: c_long = 1 << 19;

static XLIB: LazyLock<Option<xlib::Xlib>> = LazyLock::new(|| xlib::Xlib::open().ok());

struct Display(*mut xlib::Display);

thread_local! {
  static DISPLAY: RefCell<Option<Display>> = const { RefCell::new(None) };
}

pub(super) fn with_cef_display<R>(
  default: R,
  f: impl FnOnce(&xlib::Xlib, *mut xlib::Display) -> R,
) -> R {
  let Some(xlib) = XLIB.as_ref() else {
    return default;
  };
  let display = cef::get_xdisplay() as *mut xlib::Display;
  if display.is_null() {
    return default;
  }

  let result = f(xlib, display);
  unsafe {
    (xlib.XFlush)(display);
  }
  result
}

pub(super) fn with_x11<R>(default: R, f: impl FnOnce(&xlib::Xlib, *mut xlib::Display) -> R) -> R {
  let Some(xlib) = XLIB.as_ref() else {
    return default;
  };

  DISPLAY.with(|cell| {
    let mut guard = cell.borrow_mut();
    if guard.is_none() {
      let display = unsafe { (xlib.XOpenDisplay)(std::ptr::null()) };
      if display.is_null() {
        return default;
      }
      *guard = Some(Display(display));
    }

    let display = guard.as_ref().unwrap().0;
    let result = f(xlib, display);
    unsafe {
      (xlib.XFlush)(display);
    }
    result
  })
}

/// Have the runtime's own connection receive `xid`'s FocusIn and FocusOut, for
/// [`take_focus_changes`]. Selecting them doesn't touch winit's selection on it.
pub(super) fn select_focus_events(xid: c_ulong) {
  with_x11((), |xlib, display| unsafe {
    (xlib.XSelectInput)(display, xid, xlib::FocusChangeMask);
  });
}

/// The focus changes since the last call of the windows passed to
/// [`select_focus_events`], oldest first, as `(xid, focused)`.
///
/// Read as GTK reads them: the X focus moving between a window and its own
/// children (`NotifyInferior`) is no change for the window, nor is focus that
/// only follows the pointer, nor an event sent while a grab is active.
pub(super) fn take_focus_changes() -> Vec<(c_ulong, bool)> {
  with_x11(Vec::new(), |xlib, display| unsafe {
    let mut changes = Vec::new();
    while (xlib.XPending)(display) > 0 {
      let mut event: xlib::XEvent = std::mem::zeroed();
      (xlib.XNextEvent)(display, &mut event);
      let kind = event.get_type();
      if kind != xlib::FocusIn && kind != xlib::FocusOut {
        continue;
      }
      let focus = event.focus_change;
      let counts = matches!(
        focus.detail,
        xlib::NotifyAncestor
          | xlib::NotifyVirtual
          | xlib::NotifyNonlinear
          | xlib::NotifyNonlinearVirtual
      );
      if counts && focus.mode != xlib::NotifyWhileGrabbed {
        changes.push((focus.window, kind == xlib::FocusIn));
      }
    }
    changes
  })
}

pub(super) fn atom(xlib: &xlib::Xlib, display: *mut xlib::Display, name: &str) -> c_ulong {
  let cname = CString::new(name).unwrap();
  unsafe { (xlib.XInternAtom)(display, cname.as_ptr(), 0) }
}

/// Ask the window manager to make `xid` the active window.
///
/// The source indication is `2` ("pager"): EWMH tells window managers to treat
/// those requests as if they came from the user, which is what gets past the
/// focus-stealing prevention that would otherwise turn the request into a
/// taskbar highlight. `1` ("application") would need a valid user input
/// timestamp we do not have when a window is created.
pub(super) fn activate_window(xid: c_ulong) {
  with_x11((), |xlib, display| {
    let net_active_window = atom(xlib, display, "_NET_ACTIVE_WINDOW");

    unsafe {
      (xlib.XRaiseWindow)(display, xid);

      let root = (xlib.XDefaultRootWindow)(display);
      let mut event: xlib::XEvent = std::mem::zeroed();
      event.client_message = xlib::XClientMessageEvent {
        type_: CLIENT_MESSAGE,
        serial: 0,
        send_event: 1,
        display,
        window: xid,
        message_type: net_active_window,
        format: 32,
        data: xlib::ClientMessageData::from([
          NET_ACTIVE_WINDOW_SOURCE_PAGER,
          CURRENT_TIME,
          // No requestor window: the request is about our own window.
          0,
          0,
          0,
        ]),
      };
      (xlib.XSendEvent)(
        display,
        root,
        0,
        SUBSTRUCTURE_REDIRECT_MASK | SUBSTRUCTURE_NOTIFY_MASK,
        &mut event,
      );
    }
  });
}

pub(super) fn set_wm_state(xid: c_ulong, add: bool, atom1: &str, atom2: Option<&str>) {
  with_x11((), |xlib, display| {
    let wm_state = atom(xlib, display, "_NET_WM_STATE");
    let a1 = atom(xlib, display, atom1);
    let a2 = atom2.map(|name| atom(xlib, display, name)).unwrap_or(0);
    let action = if add {
      NET_WM_STATE_ADD
    } else {
      NET_WM_STATE_REMOVE
    };

    unsafe {
      let root = (xlib.XDefaultRootWindow)(display);
      let mut event: xlib::XEvent = std::mem::zeroed();
      event.client_message = xlib::XClientMessageEvent {
        type_: CLIENT_MESSAGE,
        serial: 0,
        send_event: 1,
        display,
        window: xid,
        message_type: wm_state,
        format: 32,
        data: xlib::ClientMessageData::from([action, a1 as c_long, a2 as c_long, 1, 0]),
      };
      (xlib.XSendEvent)(
        display,
        root,
        0,
        SUBSTRUCTURE_REDIRECT_MASK | SUBSTRUCTURE_NOTIFY_MASK,
        &mut event,
      );
    }
  });
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  #[ignore = "needs an X server without a window manager, such as `Xvfb :99` with `DISPLAY=:99`"]
  fn focus_moving_between_a_window_and_its_child_is_no_change() {
    let (parent, child, other) = with_x11(None, |xlib, display| unsafe {
      let root = (xlib.XDefaultRootWindow)(display);
      let parent = (xlib.XCreateSimpleWindow)(display, root, 0, 0, 10, 10, 0, 0, 0);
      let child = (xlib.XCreateSimpleWindow)(display, parent, 0, 0, 10, 10, 0, 0, 0);
      let other = (xlib.XCreateSimpleWindow)(display, root, 20, 0, 10, 10, 0, 0, 0);
      for window in [parent, child, other] {
        (xlib.XMapWindow)(display, window);
      }
      (xlib.XSync)(display, 0);
      Some((parent, child, other))
    })
    .expect("X display");
    select_focus_events(parent);
    let focus = |window| {
      with_x11((), |xlib, display| unsafe {
        (xlib.XSetInputFocus)(display, window, xlib::RevertToParent, xlib::CurrentTime);
        (xlib.XSync)(display, 0);
      })
    };

    focus(parent); // the window is activated
    focus(child); // it hands the focus to the browser's window
    focus(parent); // a click-to-focus window manager refocuses it
    focus(child);
    focus(other); // the user leaves it from the browser's window

    assert_eq!(
      take_focus_changes(),
      vec![(parent, true), (parent, false)],
      "only entering and leaving the window count"
    );
  }
}
