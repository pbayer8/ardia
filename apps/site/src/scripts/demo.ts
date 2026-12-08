export {};

type Outbound =
  | { type: "ardia-demo:ready" }
  | { type: "ardia-demo:engaged" }
  | { type: "ardia-demo:error"; message?: string };

const DESKTOP_LOGICAL_WIDTH = 1360;
const PHONE_LOGICAL_WIDTH = 640;
const PHONE_BOX_WIDTH = 400;
const DESKTOP_BOX_WIDTH = 860;
const FAR_SCREENS = 1;
const DEFER_SCROLL_PX = 40;
const DEFER_PRELOAD_MARGIN = "300px 0px";
const SCROLL_IDLE_MS = 220;
const HERO_WAIT_MS = 1200;
const FALLBACK_TIMEOUT_MS = 25000;

const root = document.querySelector<HTMLElement>("[data-demo]");
const stage = root?.querySelector<HTMLElement>("[data-demo-stage]");
const frame = stage?.querySelector<HTMLIFrameElement>(".demo-frame");
const poster = root?.querySelector<HTMLElement>("[data-demo-poster]");
const playButton = root?.querySelector<HTMLButtonElement>("[data-demo-play]");
const video = root?.querySelector<HTMLVideoElement>("[data-demo-video]");
const controls = document.querySelector<HTMLElement>("[data-demo-controls]");
const videoToggle = controls?.querySelector<HTMLButtonElement>("[data-demo-video-toggle]");

function minLogicalWidth(boxWidth: number) {
  const t = Math.min(1, Math.max(0, (boxWidth - PHONE_BOX_WIDTH) / (DESKTOP_BOX_WIDTH - PHONE_BOX_WIDTH)));
  return PHONE_LOGICAL_WIDTH + t * (DESKTOP_LOGICAL_WIDTH - PHONE_LOGICAL_WIDTH);
}

function fit(frameEl: HTMLIFrameElement, box: HTMLElement) {
  const { width, height } = box.getBoundingClientRect();
  if (!width || !height) return;
  const logicalWidth = Math.max(width, minLogicalWidth(width));
  const scale = width / logicalWidth;
  frameEl.style.width = `${logicalWidth}px`;
  frameEl.style.height = `${height / scale}px`;
  frameEl.style.transform = `scale(${scale})`;
  box.style.setProperty("--demo-scale", String(scale));
}

function restWhileFar(box: HTMLElement) {
  const observer = new IntersectionObserver(
    (entries) => {
      const entry = entries[entries.length - 1];
      if (!entry) return;
      if (entry.isIntersecting) delete box.dataset.far;
      else box.dataset.far = "";
    },
    { rootMargin: `${FAR_SCREENS * 100}% 0px` },
  );
  observer.observe(box);
}

function deferFrame(rootEl: HTMLElement, frameEl: HTMLIFrameElement, deferredSrc: string, onStart: () => void, onLoad: () => void) {
  let started = false;
  let inView = false;
  let visibleObserver: IntersectionObserver | null = null;
  let heroObserver: MutationObserver | null = null;
  let heroTimer = 0;
  let scrollIdleTimer = 0;
  let lastScrollAt = 0;

  const cleanup = () => {
    visibleObserver?.disconnect();
    heroObserver?.disconnect();
    clearTimeout(heroTimer);
    clearTimeout(scrollIdleTimer);
    removeEventListener("scroll", onScroll);
    document.removeEventListener("click", onNavClick, true);
    poster?.removeEventListener("pointerdown", loadNow);
    poster?.removeEventListener("pointerenter", onPointerEnter);
  };

  const loadNow = () => {
    if (started) return;
    started = true;
    cleanup();
    delete frameEl.dataset.src;
    onStart();
    frameEl.addEventListener("load", onLoad, { once: true });
    frameEl.src = deferredSrc;
  };

  const isScrolling = () => lastScrollAt > 0 && performance.now() - lastScrollAt < SCROLL_IDLE_MS;

  const scheduleWhenIdle = () => {
    if (started || !inView) return;
    const elapsed = lastScrollAt > 0 ? performance.now() - lastScrollAt : SCROLL_IDLE_MS;
    clearTimeout(scrollIdleTimer);
    if (elapsed >= SCROLL_IDLE_MS) {
      loadAfterHero();
      return;
    }
    scrollIdleTimer = window.setTimeout(() => {
      scrollIdleTimer = 0;
      if (inView) loadAfterHero();
    }, SCROLL_IDLE_MS - elapsed);
  };

  const loadAfterHero = () => {
    if (started || !inView) return;
    const hero = document.querySelector<HTMLElement>("[data-meadow]");
    if (!hero || hero.dataset.meadow === "ready" || hero.dataset.meadow === "failed" || window.scrollY >= DEFER_SCROLL_PX) {
      loadNow();
      return;
    }
    if (heroObserver) return;
    heroObserver = new MutationObserver(() => {
      if (hero.dataset.meadow === "ready" || hero.dataset.meadow === "failed") scheduleWhenIdle();
    });
    heroObserver.observe(hero, { attributes: true, attributeFilter: ["data-meadow"] });
    heroTimer = window.setTimeout(scheduleWhenIdle, HERO_WAIT_MS);
  };

  const onScroll = () => {
    lastScrollAt = performance.now();
    if (started) return;
    clearTimeout(scrollIdleTimer);
    if (inView) {
      scrollIdleTimer = window.setTimeout(() => {
        scrollIdleTimer = 0;
        if (inView) loadAfterHero();
      }, SCROLL_IDLE_MS);
    }
  };

  const onNavClick = (event: MouseEvent) => {
    const link = (event.target as Element | null)?.closest<HTMLAnchorElement>('a[href$="#demo"], a[data-section="demo"]');
    if (link) loadNow();
  };

  const onPointerEnter = () => {
    if (started) return;
    if (isScrolling()) {
      scheduleWhenIdle();
      return;
    }
    loadNow();
  };

  visibleObserver = new IntersectionObserver(
    (entries) => {
      inView = entries[entries.length - 1]?.isIntersecting ?? false;
      if (inView) scheduleWhenIdle();
      else clearTimeout(scrollIdleTimer);
    },
    { rootMargin: DEFER_PRELOAD_MARGIN },
  );
  visibleObserver.observe(rootEl);

  addEventListener("scroll", onScroll, { passive: true });
  document.addEventListener("click", onNavClick, { capture: true, passive: true });
  poster?.addEventListener("pointerdown", loadNow, { passive: true });
  poster?.addEventListener("pointerenter", onPointerEnter, { passive: true });
  if (location.hash === "#demo") loadNow();
}

function wireVideo(rootEl: HTMLElement) {
  let showingVideo = false;

  const openVideo = () => {
    if (!video) return;
    if (!video.src && video.dataset.src) video.src = video.dataset.src;
    showingVideo = true;
    rootEl.dataset.video = "";
    video.hidden = false;
    if (videoToggle) videoToggle.textContent = "Back to live demo";
    void video.play();
  };

  const closeVideo = () => {
    if (!video) return;
    showingVideo = false;
    delete rootEl.dataset.video;
    video.pause();
    video.hidden = true;
    if (videoToggle) videoToggle.textContent = "Watch walkthrough";
  };

  playButton?.addEventListener("click", openVideo);
  videoToggle?.addEventListener("click", () => {
    if (showingVideo) closeVideo();
    else openVideo();
  });
}

function start(rootEl: HTMLElement, box: HTMLElement, frameEl: HTMLIFrameElement) {
  fit(frameEl, box);
  new ResizeObserver(() => fit(frameEl, box)).observe(box);
  restWhileFar(box);
  wireVideo(rootEl);

  let fallbackTimer = 0;

  const showFallback = () => {
    if (rootEl.dataset.live === "") return;
    clearTimeout(fallbackTimer);
    rootEl.dataset.fallback = "";
    if (playButton) playButton.hidden = false;
  };

  const armFallback = () => {
    if (fallbackTimer || rootEl.dataset.live === "") return;
    fallbackTimer = window.setTimeout(showFallback, FALLBACK_TIMEOUT_MS);
  };

  const goLive = () => {
    if (rootEl.dataset.live === "") return;
    clearTimeout(fallbackTimer);
    delete rootEl.dataset.fallback;
    rootEl.dataset.live = "";
    if (playButton) playButton.hidden = true;
    poster?.setAttribute("inert", "");
    if (controls) controls.hidden = false;
  };

  addEventListener("message", (event: MessageEvent<Outbound>) => {
    if (event.source !== frameEl.contentWindow || event.origin !== location.origin || !event.data || typeof event.data !== "object") return;
    if (event.data.type === "ardia-demo:ready") goLive();
    if (event.data.type === "ardia-demo:engaged") rootEl.setAttribute("data-engaged", "");
    if (event.data.type === "ardia-demo:error") showFallback();
  });

  const sayHello = () => frameEl.contentWindow?.postMessage({ type: "ardia-demo:hello" }, location.origin);
  const deferredSrc = frameEl.dataset.src;
  if (deferredSrc && !frameEl.getAttribute("src")) {
    deferFrame(rootEl, frameEl, deferredSrc, armFallback, sayHello);
  } else {
    armFallback();
    frameEl.addEventListener("load", sayHello, { once: true });
    sayHello();
  }
}

if (root && stage && frame) start(root, stage, frame);
