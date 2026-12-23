// Runs in the page before anything else and replaces its clock. `__ergaleia_seek(ms)` moves the
// page to a moment; between two calls time stands still for the page.
(() => {
  const realFrame = requestAnimationFrame.bind(window);
  const realTimeout = setTimeout.bind(window);
  const RealDate = Date;
  const epoch = 1700000000000;
  let now = 0;
  let next = 1;
  const timers = new Map();
  const frames = new Map();

  performance.now = () => now;
  Object.defineProperty(document.timeline, 'currentTime', {get: () => now});
  window.Date = class Date extends RealDate {
    constructor(...args) {
      if (args.length) super(...args); else super(epoch + now);
    }
    static now() { return epoch + now; }
  };
  // Several browsers render parts of the same film, so chance must fall the same way in each.
  let seed = 1;
  Math.random = () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };

  const add = (call, delay, args, every) => {
    // A text instead of a function is allowed, and old.
    const run = typeof call === 'function' ? call : () => (0, eval)(String(call));
    timers.set(next, {run, args, at: now + Math.max(0, +delay || 0), every});
    return next++;
  };
  window.setTimeout = (call, delay, ...args) => add(call, delay, args, 0);
  window.setInterval = (call, delay, ...args) => add(call, delay, args, Math.max(1, +delay || 0));
  window.clearTimeout = window.clearInterval = (id) => { timers.delete(id); };
  window.requestAnimationFrame = (call) => { frames.set(next, call); return next++; };
  window.cancelAnimationFrame = (id) => { frames.delete(id); };

  // CSS animations, transitions and Web Animations follow the browser's own clock, so each is
  // stopped when it appears and then set to the time that has passed since.
  const known = new WeakMap();
  let ends = [];
  const moveAnimations = () => {
    for (const animation of document.getAnimations()) {
      let start = known.get(animation);
      // New, or played again after its end. What its author has paused stays so until played.
      if (start === undefined || (start === null && animation.playState === 'running')) {
        if (animation.playState === 'paused') continue;
        start = now;
        known.set(animation, start);
        animation.pause();
      }
      if (start === null) continue;
      const time = (now - start) * animation.playbackRate;
      const end = animation.effect?.getComputedTiming().endTime ?? Infinity;
      if (animation.playbackRate > 0 && time >= end) {
        // A real end, so that `animationend` and `finished` reach the page.
        known.set(animation, null);
        ends.push(new Promise((done) => {
          animation.addEventListener('finish', done, {once: true});
        }));
        animation.finish();
      } else {
        animation.currentTime = animation.playbackRate < 0 ? end + time : time;
      }
    }
  };

  const guarded = (call) => {
    // As in a browser, an error in one callback does not stop the others.
    try { call(); } catch (error) { reportError(error); }
  };

  const seekVideo = (video, seconds) => new Promise((done) => {
    video.pause();
    const target = video.loop && video.duration ? seconds % video.duration
      : Math.min(seconds, video.duration || 0);
    if (!video.duration || Math.abs(video.currentTime - target) < 1e-4) return done();
    video.addEventListener('seeked', done, {once: true});
    video.addEventListener('error', done, {once: true});
    video.currentTime = target;
  });

  // The browser reports ends with its next real pictures. What the page does then belongs to this
  // moment, and may be the end of something else.
  const reportEnds = async () => {
    for (let round = 0; ends.length && round < 10; round++) {
      const all = Promise.all(ends);
      ends = [];
      await Promise.race([all, new Promise((done) => realTimeout(done, 500))]);
      await new Promise(realFrame); // `animationend` comes together with `finish`
      moveAnimations();
    }
  };

  // While the page still loads, a short animation would already run to its end.
  let filming = false;
  const holdStill = () => {
    if (filming) return;
    moveAnimations();
    realFrame(holdStill);
  };
  realFrame(holdStill);

  window.__ergaleia_seek = async (to, exact) => {
    filming = true;
    for (;;) {
      let due;
      for (const [id, timer] of timers) {
        if (timer.at <= to && (!due || timer.at < due[1].at)) due = [id, timer];
      }
      if (!due) break;
      const [id, timer] = due;
      now = Math.max(now, timer.at);
      moveAnimations();
      if (timer.every) timer.at += timer.every; else timers.delete(id);
      guarded(() => timer.run.apply(window, timer.args));
      await null; // what the timer has promised
      moveAnimations();
    }
    now = to;
    moveAnimations();
    const waiting = [...frames.values()];
    frames.clear();
    for (const call of waiting) guarded(() => call(now));
    await null;
    moveAnimations();
    for (const svg of document.querySelectorAll('svg')) {
      svg.pauseAnimations();
      svg.setCurrentTime(now / 1000);
    }
    await reportEnds();
    if (exact) {
      await Promise.all([...document.querySelectorAll('video')].map((v) => seekVideo(v, now / 1000)));
    }
  };
})();
