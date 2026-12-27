# Fleetworks UI concepts

Five concept screens and 8-second looping animations, drawn in code as isometric SVG. All names, scores and findings shown are made-up sample data.

## Geneva Indexer

Workstation: suspicious financial relationships. [Animation (MP4)](output/01-geneva-indexer.mp4)

![Geneva Indexer](output/01-geneva-indexer-4k.png)

## Magnetic Fusion Chamber

Vigil: unusual outbound connections. [Animation (MP4)](output/02-magnetic-fusion-chamber.mp4)

![Magnetic Fusion Chamber](output/02-magnetic-fusion-chamber-4k.png)

## Mechanical Differential

Workstation: repeated sensor readings and equipment faults. [Animation (MP4)](output/03-mechanical-differential.mp4)

![Mechanical Differential](output/03-mechanical-differential-4k.png)

## Helical Compute Engine

Vigil: rapid file changes tied to an app. [Animation (MP4)](output/04-helical-compute-engine.mp4)

![Helical Compute Engine](output/04-helical-compute-engine-4k.png)

## Harmonic Resonator

Workstation: hidden entity clusters. [Animation (MP4)](output/05-harmonic-resonator.mp4)

![Harmonic Resonator](output/05-harmonic-resonator-4k.png)

## Run or re-render

```sh
npm install
npx playwright install chromium
node render.js stills     # 3840x2160 PNGs
node render.js video 0    # 1920x1080 MP4, scene 0-4
```

For live playback, open `src/index.html` after `npm install`. Keys 1-5 switch concepts; space pauses.
