# Viewer and filmstrip

Use **Single Photo** to inspect and edit one image, and **Lightbox** to browse the
project as a grid. The view switch is below the image; both modes are also in the
**View** menu. Double-click a Lightbox thumbnail to open it in Single Photo.

The photo toolbar sits at the right of the viewer bar. In a narrow window, look
under **Photo orientation** for the turn and flip commands. Active tools put
**Apply**, **Cancel** or **Done** at the top of the drawer, above the inspector tabs.

## Navigation

- **Fit** fits the image to the viewer. Click the zoom percentage or use
  **View → Actual Size** for one image pixel per display pixel. **Z** or a click
  on the image switches between Fit and 100% when no canvas tool claims the gesture.
- Use the **+ / −** zoom buttons, pinch, or **Command-scroll / Ctrl-scroll**. Scroll
  to pan, or drag when zoomed in. **Space-drag** and **middle-drag** also pan.
- Click **? (Viewer help)** in Single Photo for gestures and shortcuts. When a tool
  is active, its help appears above general navigation. The popover also offers
  **Zoom to 100%** when the bar is too narrow for the percentage button.

![Viewer help with no tool active](../assets/docs/viewer-bar.png)

## Fullscreen

Press **F**, use the fullscreen button, or choose **View → Photo Inspection**.
The active tool stays usable, with its actions in the floating viewer bar. Move
the pointer near the bottom or press **Tab** to reveal it when it fades. Press **F** or **Escape** to exit
fullscreen without applying or cancelling an active draft.

## Source inspection

**View source** switches between the graded photograph and its developed RAW source.
For a film negative, the positive is available once
[film base is measured](conversion.md#calibration).

**Source inspection → Exposure** changes the source preview's brightness. For
negatives, **Viewing WB** lets you choose **Daylight** or **As shot**. These settings
also affect source-preview thumbnails; they do not affect calibration, grading or
export.

## Selection and sorting

- Click a thumbnail to make it active. **Command-click / Ctrl-click** toggles its
  membership in the selection; **Shift-click** selects a range. Use
  **Shift+Command+A / Ctrl+Shift+A** to select only the active photo.
- Selection determines the scope of **Selected photos** in Export and
  other commands for selected photos.
- **Sort photos** reorders the roll by **File name** or **Capture time**. The app
  reads missing capture times in the background, then reorders once. Photos
  without a date stay at the end. For film scans, capture time is when they
  were scanned, not when the film was exposed.
- Drag thumbnails to reorder them by hand. **Undo** restores the previous
  order after a sort or drag; **Escape** cancels a drag. Save and Export use
  the current filmstrip order.

## Scopes

Open **Scopes** above the stage tabs or choose **View → Show Scopes**. The scopes
measure the visible portion of the image as rendered for the preview.

- **Waveform** plots levels across the image. In **Waveform settings**, choose
  **RGB** for channel levels or **Luma** for brightness.
- **Vectorscope** plots hue and colour strength. Use **+ / −** or scroll over it
  to zoom into the plot.

See [Shortcuts](shortcuts.md) for platform-specific keys.
