---
'tauri-runtime-cef': 'patch:bug'
---

On Linux, a click in an active window no longer emits a focus and blur, a window losing the focus to another application now emits a blur, and `is_focused` reports the window's focus.
