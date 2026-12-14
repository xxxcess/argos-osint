# Logo, Quiet Orbit and canvas continuity

[Design index](README.md) · [Theme](theme.md) · [Asset inventory](../../../assets/brand/README.md)

## Source and appearance

Use the approved [material source](../../../assets/brand/source/fleetworks-liquid-metal-glass.png), SHA-256 `1ae553782431da7649a1d88accdacc9076c3a039f1c2b5c0018f5998d7d70112`. Its smoky glass sphere contains a molten ivory/amber core; the crescent contains coarse fractured obsidian. The runtime and exported mark consist of the warm core and crescent. Retain the sparse faint stars within the crescent. Warm metallic highlights belong to this symbol, never to ordinary controls or reading surfaces.

Brand display areas contain the symbol alone. Preserve the product name in accessibility labels, window titles, package metadata and documentation. The folder picker shows its heading below the mark. Embedded setup shows checklists and their actions below the mark.

All materials are visible in the first frame. The [static SVG](../../../assets/brand/fleetworks-mark.svg) defines the settled crescent and core. The [prior GIF](../../../assets/brand/reference/fleetworks-quiet-orbit.gif), [MP4](../../../assets/brand/reference/fleetworks-quiet-orbit.mp4), [poster](../../../assets/brand/reference/fleetworks-quiet-orbit.png) and [playback manifest](../../../assets/brand/reference/quiet-orbit/playback.json) document the earlier satellite study and underlying material treatment.

## Timing and placement

| Item | Contract |
| --- | --- |
| Native folder picker | Show the complete static mark and folder tiles on the first frame. |
| Setup | Selecting a folder starts Embedded and opens setup with the static mark in its header. Progress dots mark connection, registration, and Embedded health checks. Completed connection and registration slides advance within one second. Back returns focus to the selected tile. |
| Enter workstation | Offer Enter Workstation as soon as the final checklist opens. Activating it opens Today with the static brand mark. |
| Ambient motion | One distant comet layer spans the native window from folder selection through every destination. Slow comets with faint trails burn out in flight. Faster comets pass beyond the window edge. The nebula and logo stay static. |
| Reduced motion | The background holds a still starfield and setup stages swap directly. The one-second connection and registration limit still applies. |

Measure the complete scene envelope before sizing. Use a centered contain transform with uniform scale: `s = min(availableWidth / envelopeWidth, availableHeight / envelopeHeight)`. Calculate available dimensions after page insets, keep the envelope inside the measured native window, and convert logical points to physical pixels only at rasterization. Do not size by the sphere alone or stretch an 800×450 rectangle. Recheck at minimum 640×480, compact 800×1100, baseline 1180×780 and wide 1440×900, with 1×/2× scale and enlarged text. Logo scaling must not push the setup form outside the available viewport.

Use the same opaque `#060709` root clear color for the native window, folder picker, setup, content shell and web page. The artwork sits above the heading and centered folder grid. Setup stages appear beneath the fixed header. The native backdrop mounts below the shell and its overlays. Rune moves the comets on the paint clock, and the layer is inert and hidden from accessibility.

## Earlier satellite study

The [clearance report](../../../assets/brand/reference/quiet-orbit/orbit-clearance.json), [motion validation](../../../assets/brand/reference/quiet-orbit/motion-validation.json) and [orbital trace](../../../assets/brand/reference/quiet-orbit/orbital-trace.json) preserve design evidence for the earlier five-satellite composition.

## Native materials

The native scene in `orbit.rs` draws the faceted crescent, the photographic core, and the polished rim. The core texture comes from the material source image.

| Part | Reference | Native render |
| --- | --- | --- |
| Core | Ivory and amber swirls through smoky glass with dark smoke at the rim | A 384 px crop of `fleetworks-liquid-metal-glass.png` under `assets/brand/orbit/`, drawn in a circle with the artwork held at the 1.5 s reference pose. Rune retains the mark's geometry between renders at the same size. |
| Crescent | Coarse fractured obsidian with faint flecks and a polished edge | About eighty angular facets cut from a jittered grid with the shared `rock::noise` hash, tone 0 to 1 per facet, a lit edge on a third of them, warm and cool flecks, a polished outline |
## Reproduce the earlier satellite study

The preserved renderer and exporter are authoring tools under `assets/brand/reference/quiet-orbit/source/`; they are not app dependencies. From the repository root, with Node.js, Python 3 and FFmpeg available:

```sh
npm install --prefix assets/brand/reference/quiet-orbit/source
node assets/brand/reference/quiet-orbit/source/animate.cjs --source assets/brand/source/fleetworks-liquid-metal-glass.png --width 800 --frames 160 --out .agent-scratch/quiet-orbit/frames
python3 assets/brand/reference/quiet-orbit/source/export_previews.py export .agent-scratch/quiet-orbit/frames --name fleetworks-quiet-orbit --output .agent-scratch/quiet-orbit/rendered --input-fps 20 --fps 20
python3 -m pip install -r assets/brand/reference/quiet-orbit/source/clearance/requirements.txt
python3 assets/brand/reference/quiet-orbit/source/clearance/verify_clearance.py --reference-frame assets/brand/reference/fleetworks-quiet-orbit.png --output .agent-scratch/quiet-orbit/clearance.json
```

The [verifier notes](../../../assets/brand/reference/quiet-orbit/source/clearance/README.md) explain threshold, alpha-fringe and prism-depth assumptions. Keep generated frames, dependency directories and new reports in ignored scratch. Preserve source reference bytes and record deliberate derivatives separately. Production packaging must use formats supported by the native resource pipeline, bounded decoded memory and an asset-failure fallback; a GIF in documentation does not establish native GIF support. Web assets retain exact URL allowlisting and configured base-path handling.

## In-app transitions

Destination navigation lands the new page on the input frame. The center pane starts at 88% opacity and fades in place with an 80 ms spring when motion is enabled. The outgoing page is removed from pointer and keyboard interaction immediately. Data details open from the selected result with a four-point shift. Jobs slides the selected job’s logs in from the right and brings the list back from the left. Inbox opens as a normal destination. The contextual Inspector enters only on request and uses a focused route in compact layouts. On tab changes, only the new content shifts by twelve points and settles on an 80 ms spring. The tab strip and search stay in place. Assistant and Commands enter with short four- to six-point slides and fades. Chat threads slide in from the left. Returning to a conversation fades it in place. Refreshes keep the same view identity, scroll and selection. With reduced motion the views swap directly and keep focus and status cues.

## Acceptance

Capture the first-frame chooser, both setup paths and the connected shell at 640×480 and a normal desktop size. Inspect the static crescent and core in the chooser, setup header and final rail at both sizes. Check for clipping, unreadable labels and canvas flashes. Operate both tiles by keyboard and verify Back restores focus. Exercise a destination change, a Brain disclosure and an overlay with both motion settings. Confirm that particle motion leaves the view's commit count steady at rest. Record installed-app results separately from production-view fixtures.
