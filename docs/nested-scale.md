# Nested output scale and scene geometry

```sh
./target/debug/bd-compositor --nested --scale 1.25 --screencopy on
```

This is a startup option for the independent nested Wayland output. No system
configuration, host scale, physical display mode or native session is changed.
Accepted scale values are decimals from 1 to 3 representable in 1/120 steps
(for example 1, 1.25, 1.333333333, 1.5, 2, 3). Default is 1×. Native DRM rejects
the scale argument before seat/device access. Scaled XWayland is rejected
until X11 buffer/input geometry is explicitly supported; 1× XWayland remains
unchanged. Runtime and mixed-output scales, physical scanout at fractional
scale, adaptive/tearing presentation and hardware validation are not included.

- The output mode and framebuffer remain physical pixels. xdg-output logical
  dimensions and LayerMap work area round to the nearest logical pixel.
  Internally Smithay can round up output coverage for drawing.
- Fractional-scale sends the actual output scale in 120ths; viewporter
  controls logical buffer destination. Host resize retains the configured
  scale, rather than silently switching to 1×.
- Absolute pixel locations and relative movement are converted to logical
  seat coordinates. A small rounded outer edge is clamped to the usable
  logical extent. Drag and cursor surface origins use the same scale.
- Capture requests are clipped in logical xdg-output coordinates, then
  both endpoints are rounded to physical bounds. A region reaching the
  logical output edge captures the final physical pixel. Full capture and
  SHM validation always use the actual mode's physical extent, never a
  rounded logical size.
- Rendering and idle visibility use one stable front-to-back layout of
  windows and layers. Layer origins arise from LayerMap's arranged geometry;
  the surface bbox is not a screen placement. Fullscreen suppresses all
  ordinary layers except Overlay. Overlay hit-testing precedes the
  fullscreen surface; passive OSDs use an empty input region and no keyboard
  interactivity.

## Verification

```sh
./scripts/check
./scripts/check --drm
./scripts/scale-smoke
```

The private virtual KWin smoke at 1.25× receives preferred scale 150/120 and
uses a viewport-rendered fixture. It verifies 80×60 logical produces a
100×75 physical crop, full capture equals physical wl_output mode, exact
colors/orientation and cursor difference, actual layer placement and
fullscreen Overlay/Top visibility, and a real GPUI shell panel reserves
44 logical pixels on a 640-logical-height output. The same screenshot
fixture has also passed at default 1×. All smoke children use separate
mount/network/PID namespaces, private /tmp, test HOME/XDG and a virtual display.
Nothing is installed and no host compositor or device is opened.
