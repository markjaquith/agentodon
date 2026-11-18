# Retina card experiment

This macOS-only example renders one card with Core Text and sends it to Rex as a
Kitty graphics placement. It does not install or replace Agentodon's sidebar.

```sh
out="$(mktemp -d)"
swiftc -warnings-as-errors examples/retina-sidebar.swift -o "$out/retina-sidebar"
rex window new -s "$REX_SESSION" 'Retina card' --focus=false --shell=none -- "$out/retina-sidebar"
```

For live data, append the running Agentodon service's Unix socket path to the
example command. It reads the existing snapshot subscription and shows the
selected agent in this Rex session, or the first agent if none is selected.
Without a socket, it shows sample data. This experiment is read-only; Ctrl-C
removes the image, restores the terminal, and exits.

The example enables DEC mode 2048. Rex sends `CSI 48;rows;columns;height;width t`
on enable and when geometry changes, including pixel-only changes. The PNG
matches the placement rectangle in pixels; the drawing scales uniformly and
any unused height is padding. If graphics or usable geometry aren't available,
the example shows text instead. It does not poll Rex.

### Verify in Rex

Open the demo tab, change the font zoom, then try it in a resized split. The
draw counter should advance on geometry changes, the Kitty acknowledgement
should return to `OK`, and the round status dot should stay round.

For a repeatable pixel-only test, use a dedicated demo block with no app client
owning it. Substitute the demo's block ID; do not resize your work pane:

```sh
rex block call -s "$REX_SESSION" -b "$demo" resize \
  '{"columns":80,"rows":24,"cell_width_px":18,"cell_height_px":55}'
rex block call -s "$REX_SESSION" -b "$demo" resize \
  '{"columns":80,"rows":24,"cell_width_px":16,"cell_height_px":42}'
rex capture -s "$REX_SESSION" -b "$demo" --trim --unwrap
```

Rex capture shows diagnostics and text fallback, not the bitmap. Visual
inspection in the app is still needed, particularly when clients with
different backing scales share a pane.
