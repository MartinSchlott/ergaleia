# Writing pages for `render`

For whoever writes the HTML, human or AI. `ergaleia render` films an ordinary page: it sets the page's
clock to each frame in turn and takes a picture. A complete example is
[examples/title.html](../examples/title.html).

```bash
ergaleia render title.html -o title.mov --seconds 6 --transparent
ergaleia run -o out.mp4 ffmpeg -i talk.mp4 -i title.mov \
  -filter_complex "[0:v][1:v]overlay=eof_action=pass,format=yuv420p[v]" \
  -map "[v]" -map 0:a -c:v libx264 -crf 20 -c:a copy out.mp4
```

To show the title later than at the beginning, delay it: `-itsoffset 12 -i title.mov`.

## What moves correctly

- CSS animations and transitions, with delays; Web Animations; SVG `<animate>`.
- Everything driven by `requestAnimationFrame`, `setTimeout`, `setInterval`, `Date` or `performance.now`,
  canvas drawings included. Animation libraries work if their file lies in the working directory.
- Chains: `animationend`, `transitionend` and `animation.finished` arrive at the right moment.
- `<video>` elements follow the film's time. Their sound is not recorded.
- `Math.random` gives the same numbers in every run.

Time zero is when the page has loaded, web fonts included. An animation that is not `forwards` jumps back at
its end, as in any browser.

## What does not

- Animated GIF and WebP, and animations inside an `<iframe>` or a worker: they follow the real clock.
- WebGL is untested.
- Sound. Add it with ffmpeg.

## Files and network

The page can use every file in the working directory by relative name: scripts, modules, fonts, pictures, `fetch`.
It has **no network**. Download libraries and fonts first. Blocked requests and script errors appear as
warnings, so read them when something is missing.

## Transparency

Set `background: transparent` on `body` and use `--transparent`. Choose `.mov` for further editing. `.webm` is
much smaller and right for web pages, but ffmpeg **silently ignores its transparency** unless the decoder is
named before the input: `-c:v libvpx-vp9 -i title.webm`. An `.mp4` cannot be transparent.

## Checking the result

`ergaleia preview title.mov -o sheet.jpg --at 0,0.5,1,5.5` shows chosen moments on one sheet.
