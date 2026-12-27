# User Guide

This guide describes the native Windows interface in v0.1.0. A few interactive workflows have not yet been verified on a clean Windows installation; see [Compatibility](COMPATIBILITY.md).

## First use

Run `snipping-tool.exe`. The app normally stays resident invisibly: no idle editor window and no tray icon. Its global shortcuts remain registered while the resident is running. Launch the same executable again to ask the resident to open Settings. If Windows does not allow foreground activation, Settings may be behind another window; select its flashing taskbar button.

Settings is a native dialog. It includes Screenshot folder, Global capture hotkeys, Saving, Clipboard, Appearance editor, Startup background and About sections.

## Capture a screenshot

1. Press one of the configured global shortcuts, or use the New snip action if it is available in the current application window.
2. For a rectangle, drag from one corner to the opposite corner. Releasing the mouse completes selection and opens the editor; no Enter confirmation is needed. Press **Esc** to cancel.
3. Freeform mode records a path around the desired content. Window mode lets you point to a window and select it. Fullscreen mode captures the selected display. The overlay includes controls for the supported modes.
4. The editor opens centered in the capture's monitor area where that position can be determined.

Default shortcuts:

| Capture | Shortcut |
|---|---|
| Rectangle | `Ctrl+Shift+F9` |
| Freeform | `Ctrl+Shift+F8` |
| Window | `Ctrl+Shift+F10` |
| Fullscreen | `Ctrl+Shift+F11` |

The Windows hotkey service may refuse a key that Windows or another application owns. Settings reports registration errors; select another shortcut rather than expecting the app to override the owner.

## Editor

The screenshot is shown on a dark canvas with a custom title bar and toolbar. The window can be resized, minimized and maximized. The image is fitted initially; Fit, zoom and pan controls help inspect a large capture.

Toolbar tools and controls:

- **Pen** draws a stroke using the selected color and thickness.
- **Highlight** draws a wider translucent stroke.
- **Eraser** removes annotation strokes. It does not erase pixels from the captured screenshot.
- **Crop** selects a rectangular crop region.
- **Rotate** rotates the document by a quarter turn.
- **Undo** and **Redo** move through document edits.
- Color swatches and thinner/thicker controls adjust annotation appearance.
- **Fit**, zoom in and zoom out adjust the view.

The original captured bitmap is retained while the editor is open; edits are represented as document state and are composed during export. Crop and rotation affect the exported image; pen/highlighter strokes are kept separately from the source.

Keyboard actions in the editor include **Ctrl+S** for Save, **Ctrl+Shift+S** for Save As, **Ctrl+C** for Copy, and **Ctrl+Z/Ctrl+Y** for undo/redo. Closing the editor runs the selected saving policy and returns the process to its hidden resident state. Closing the editor does not terminate the resident. End the process from Task Manager → Details to stop it.

## Saving

Settings offers three close-time policies:

### Automatically save

After capture, the app queues the original PNG immediately. On editor close, a separately edited PNG is saved if the document has edits. If the user undoes all edits back to the original state, no redundant edited copy is queued. Existing filenames are not silently overwritten.

### Ask where to save

The app does not automatically write an original before asking. On editor close it opens Save As for the current image. Choosing a path queues the save; cancelling leaves the editor open. Use this when you want to decide whether and where to retain a capture.

### Never automatically save

Closing the editor does not create an automatic screenshot file. Manual Save and Save As remain available while the editor is open. Automatic clipboard copying is controlled separately and can remain enabled.

The default destination is the user's Pictures folder plus `Snips`. Choose an existing folder in Settings. A failed destination is reported; the app does not silently redirect the save. Manual **Save** uses the configured destination and a generated unique name. **Save As** uses the native Windows save dialog.

## Clipboard

**Copy each new capture automatically** is enabled by default and queues actual image data for the Windows clipboard after capture. It does not depend on the save policy. In the editor, **Ctrl+C** copies the current image, including committed edits, so it can be pasted into an image-capable app. Clipboard behavior varies by the receiving application and its supported formats.

## Settings options

### Screenshot folder

Shows the current destination. Browse chooses another existing folder; Use default restores Pictures\Snips.

### Global capture hotkeys

Each action has a button to record a key combination. Defaults restores the four standard capture shortcuts. Registration conflicts and invalid or duplicate combinations are reported. Not every key is available to every app.

### Saving

Choose Automatically save, Ask where to save, or Never automatically save. The exact output behavior is described above.

### Clipboard

Toggle automatic clipboard copying after capture. Manual editor **Ctrl+C** remains available when automatic copying is disabled.

### Appearance editor

Shows the current native dark editor description. There are no additional appearance controls in v0.1.0.

### Startup background

Start with Windows adds or removes the per-user startup registration so the resident can start at sign-in. It does not need administrator privileges. If Windows rejects the registration, Settings reports the failure.

### About

Shows the application version, architecture and target Windows baseline.

## Background and repeated launches

One resident instance is protected by a named Windows mutex. A later launch contacts its hidden Win32 window using a window message and asks it to open Settings. This keeps IPC separate from a visible idle window. A capture/editor operation is temporary; after the editor closes, the resident returns to its hidden state and the shortcuts remain registered. Repeated captures are handled sequentially; an active capture is guarded against overlapping capture sessions.

## Troubleshooting

- **Shortcut has no effect:** open Settings by launching the executable again. Check registration status and assign an unused combination.
- **Settings is not in front:** Windows foreground rules can deny activation. Select the flashing taskbar entry if shown; do not repeatedly relaunch.
- **Capture or editor fails to open:** record the Windows build, capture mode and visible error. A graphics initialization error can indicate that both hardware and WARP initialization failed.
- **Window capture is blank or incomplete:** some protected, minimized or application-rendered surfaces do not expose pixels to standard capture APIs. Try a region capture or full-display capture when appropriate.
- **Save failed:** verify that the configured folder exists and that the user can write there. The app should report the failure without choosing another folder.
- **Application blocked by SmartScreen or policy:** verify the official release source and checksum, then follow your Windows or organization security policy. Do not disable protection.

When reporting a bug, include app version, Windows build, GPU/driver where relevant, exact steps and sanitized diagnostic details. See [CONTRIBUTING](../CONTRIBUTING.md) and [SECURITY](../SECURITY.md).
