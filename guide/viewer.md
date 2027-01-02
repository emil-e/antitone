# Viewer and filmstrip

Use **Lightbox** to compare photographs in a grid. Double-click a thumbnail
to open it in **Single Photo**. Switch views below the image or in the **View** menu.

The photo toolbar is on the right below the image. When a tool is active,
look above the inspector tabs for **Apply**, **Cancel** or **Done**.

## Navigation

- Press **Z** to switch between **Fit** and **100%**. With no tool active,
  you can also click the photograph. Use **View → Actual Size** to check
  sharpness or grain at one image pixel per display pixel.
- Zoom with **+ / −**, a pinch or **Command-scroll / Ctrl-scroll**. To pan,
  scroll or drag the magnified image. Use **Space-drag** or **middle-drag**
  while working with a tool.
- Click **? (Viewer help)** for gestures and shortcuts for the active tool.

## Fullscreen

Press **F** to inspect the photograph fullscreen. You can keep editing.
Move the pointer near the bottom or press **Tab** to reveal the floating
toolbar. Press **F** or **Escape** to return.

## Source inspection

Use **View source** to compare the grade with the RAW source. For film,
this lets you inspect the negative again after [calibration](conversion.md#calibration).

If the source is hard to see, adjust **Source inspection → Exposure**.
For negatives you can also set **Viewing WB** to **Daylight** or **As shot**.
These choices affect only the source preview and its thumbnails, not the
calibration, grade or export.

## Selection and sorting

Click a thumbnail to work on that photograph. To select a group for export,
**Command-click / Ctrl-click** individual frames or **Shift-click** a range.
Press **Shift+Command+A / Ctrl+Shift+A** to select only the active photo.

Drag thumbnails to reorder them or use **Sort photos** to sort by **File name**
or **Capture time**. For film, capture time is when you scanned the frame,
not when you exposed it. Save and Export use the filmstrip order.

## Scopes

Open **Scopes** above the tabs or choose **View → Show Scopes**. The plots
measure the visible part of the photograph. Zoom in to isolate an area or
return to **Fit** to judge the whole frame.

Use the settings button beside the scope icons to choose a mode or a
**Monochrome** trace. Drag the bottom edge to resize the plots.

These examples use the [valley photograph](getting-started.md#5-adjust-a-photograph)
with the Supra Endura print selected.

### Waveform: how bright is the sky?

The horizontal axis follows the photograph from left to right. Higher traces
mean brighter tones in the rendered preview, from black at **0** to the target
peak at **100**. Choose **Luma** for brightness or **RGB** to check the channels
separately.

![Valley with bright sky, sunlit ground and a foreground in shadow](../assets/docs/valley.png)
![Luma waveform with a bright band for the sky and a low band for the foreground](../assets/docs/scope-waveform.png)

The sky forms the upper band. If it flattens against the top of the plot,
lower **Exposure** and watch for cloud detail to return. A flat trace in the
preview alone doesn't tell you whether the RAW captured that detail.

### Vectorscope: where does the colour come from?

Neutral tones gather at the centre. Direction shows hue; the farther a trace
reaches from the centre, the stronger the colour. Use **+ / −** or scroll over
the plot to magnify faint traces without changing the grade.

![Display vectorscope showing the warm ground and cool sky](../assets/docs/scope-display.png)
![Scene vectorscope showing the same photograph along the Warmth and Tint axes](../assets/docs/scope-scene.png)

- **Display** (first plot) shows the rendered preview, including the paper or other look.
- **Scene** (second plot) shows the grade before film texture, LUT, Reproduction
  and display rendering. **+W** and **+T** mark the directions of increasing Warmth and Tint.

Try switching **Reproduction → Process** between **Colour print** and **None**.
Watch how **Display** changes while **Scene** stays the same. If a cast appears
only with the print, try another paper before changing white balance. The two
plots use different scales, so compare each plot with itself before and after
the change.

### Balance: does a cast change with brightness?

**Balance** measures the same stage as **Scene**. Read each plot from shadows
on the left to highlights on the right, in stops relative to middle grey (**0 EV**).
Above the centre line means warmer in **Warmth** and more magenta in **Tint**;
below means cooler and greener respectively.

![Balance plots showing warm midtones and cooler highlights in the valley](../assets/docs/scope-balance.png)

Here the sunlit ground is warm and the brighter sky is cool. That's a reason
to keep the difference, not to make both traces flat. If areas you expect to
be neutral lean the same way, try **White balance**. If neutral shadows and
highlights lean in opposite directions across a roll, check
[Gamma Balance](conversion.md#calibration).
