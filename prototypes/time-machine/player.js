(() => {
  "use strict";

  const treatments = [
    { id: "extrusion", name: "Temporal extrusion", duration: 360, note: "The live page pulls back through a stack of earlier pages." },
    { id: "rewind", name: "Micro-rewind", duration: 300, note: "The page rolls backward with two faint impressions of earlier visits." },
    { id: "shared", name: "Present becomes past", duration: 420, note: "Follow the live page into its thumbnail as the surrounding timeline appears." },
    { id: "wave", name: "Temporal wave", duration: 350, note: "A narrow wave bends the page by a few pixels as it reveals the timeline." },
    { id: "unspool", name: "Timeline unspooling", duration: 370, note: "The present shifts right as older pages unfold from the left." },
    { id: "imprint", name: "Memory imprint", duration: 250, note: "Color leaves the live document as it settles into a still image." },
    { id: "lift", name: "Lifting the present", duration: 300, note: "The live page lifts like a translucent sheet, exposing history underneath." },
    { id: "relay", name: "Relay", duration: 270, note: "Tab rows pass the change down the bar. Bands of page content follow." },
    { id: "parallax", name: "Parallax", duration: 310, note: "Two broad planes travel at different speeds, separating the bar from the page." },
    { id: "lens", name: "Lens", duration: 340, note: "A moving glass lens magnifies a small patch as the scene changes behind it." },
    { id: "afterimage", name: "Afterimage", duration: 290, note: "Offset impressions of the present trail sideways and quickly clear." },
    { id: "dither", name: "Dither", duration: 300, note: "A fine grid of dots trades the live image for the snapshot." }
  ];
  const get = id => document.getElementById(id);
  const picker = document.querySelector(".proto-picker");
  const items = [...picker.querySelectorAll(".proto-picker-item:not(.proto-picker-replay)")];
  const highlight = picker.querySelector(".proto-picker-highlight");
  const layers = [...document.querySelectorAll(".layers input")];
  const bar = get("bar");
  const content = get("content");
  const stage = get("stage");
  const scrub = get("progress");
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const params = new URLSearchParams(location.search);
  const effect = id => treatments.find(item => item.id === id);
  const imageCache = new Map();
  let current = Math.min(treatments.length, Math.max(1, Number(params.get("v")) || 1)) - 1;
  if (!Number.isInteger(current)) current = 0;
  let layout = params.get("layout") === "top" ? "top" : "sidebar";
  let progress = 0;
  let direction = 1;
  let run = null;
  let frame = 0;
  let loadTicket = 0;
  let renderer = null;
  let scene = null;

  if (window.self !== window.top || location.hash === "#embed") document.documentElement.classList.add("embedded");
  if (window.timeMachineTextures?.mark) document.documentElement.style.setProperty("--mark", 'url("' + window.timeMachineTextures.mark + '")');
  for (const treatment of treatments) {
    bar.add(new Option(treatment.name, treatment.id));
    content.add(new Option(treatment.name, treatment.id));
  }
  get("hidden").checked = params.get("hide") === "1";
  const startLayers = (params.get("layers") || "").split(",");
  for (const layer of layers) layer.checked = startLayers.includes(layer.value);
  const savedSpeed = params.get("speed");
  if (["0.25", "0.5", "1"].includes(savedSpeed)) get("speed").value = savedSpeed;

  function options() {
    return Object.fromEntries(layers.map(layer => [layer.value, layer.checked]));
  }

  function persist() {
    const url = new URL(location.href);
    const preset = treatments[current].id;
    const entries = {
      v: current + 1,
      layout: layout === "top" ? layout : "",
      hide: get("hidden").checked ? "1" : "",
      bar: bar.value !== preset ? bar.value : "",
      page: content.value !== preset ? content.value : "",
      speed: get("speed").value !== "1" ? get("speed").value : "",
      layers: layers.filter(layer => layer.checked).map(layer => layer.value).join(",")
    };
    for (const [key, value] of Object.entries(entries)) {
      if (value) url.searchParams.set(key, value);
      else url.searchParams.delete(key);
    }
    try { window.history.replaceState(null, "", url); } catch {}
  }

  function moveHighlight(scroll = false) {
    const selected = items[current];
    highlight.style.width = selected.offsetWidth + "px";
    highlight.style.transform = "translateX(" + selected.offsetLeft + "px)";
    if (scroll) picker.scrollLeft = selected.offsetLeft - (picker.clientWidth - selected.offsetWidth) / 2;
  }

  function selectPreset(index, shouldPlay) {
    const selected = treatments[index];
    current = index;
    bar.value = content.value = selected.id;
    updateTreatment();
    if (shouldPlay) moveHighlight(true);
    if (shouldPlay) {
      persist();
      play(direction, true);
    }
  }

  function duration() {
    return Math.max(effect(bar.value).duration, effect(content.value).duration);
  }

  function updateTreatment() {
    const page = effect(content.value);
    const rail = effect(bar.value);
    const mixed = bar.value !== content.value;
    if (!mixed) current = treatments.indexOf(page);
    items.forEach((item, i) => {
      const active = !mixed && i === current;
      item.toggleAttribute("data-active", active);
      if (active) item.setAttribute("aria-current", "true");
      else item.removeAttribute("aria-current");
    });
    highlight.hidden = mixed;
    moveHighlight();
    get("effect-name").textContent = mixed ? "Custom mix" : page.name;
    get("description").textContent = mixed ? rail.name + " on the tab bar. " + page.note : page.note;
    get("duration").textContent = duration() + " ms";
  }

  function draw() {
    if (!renderer || !scene) return;
    const canvas = get("scene");
    const measured = canvas.getBoundingClientRect();
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const width = Math.max(1, Math.round(measured.width * dpr));
    const height = Math.max(1, Math.round(measured.height * dpr));
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    const extras = options();
    renderer.draw(progress, bar.value, content.value, reduced.matches, extras);
    const pct = Math.round(progress * 100);
    const label = progress <= 0 ? "Live" : progress >= 1 ? "Time Machine" : pct + "%";
    scrub.value = Math.round(progress * 1000);
    scrub.setAttribute("aria-valuetext", label);
    get("position").value = label;
    const readout = get("readout");
    readout.hidden = !(extras.timestamp || extras.clock) || progress <= 0 || progress >= 1;
    if (!readout.hidden) {
      get("clock").hidden = !extras.clock;
      get("clock").style.transform = reduced.matches ? "none" : "rotate(" + (-progress * 315) + "deg)";
      get("timestamp").hidden = !extras.timestamp;
      const end = scene.historyTime;
      const start = scene.liveTime;
      const time = reduced.matches ? end : Math.round(start + (end - start) * progress);
      const date = new Date(time * 1000);
      const digits = n => String(n).padStart(2, "0");
      get("timestamp").textContent = digits(date.getHours()) + ":" + digits(date.getMinutes()) + ":" + digits(date.getSeconds());
      readout.style.opacity = String(Math.min(1, progress * 12, (1 - progress) * 12));
    }
  }

  function stop() {
    if (frame) cancelAnimationFrame(frame);
    frame = 0;
    run = null;
  }

  function tick(now) {
    if (!run) return;
    const t = Math.min(1, Math.max(0, (now - run.start) / run.duration));
    const blend = run.dilate ? 1 - (1 - t) ** 2.5 : t;
    progress = run.from + (run.to - run.from) * blend;
    if (t >= 1) {
      progress = run.to;
      stop();
    } else {
      frame = requestAnimationFrame(tick);
    }
    draw();
  }

  function play(next, replay = false) {
    stop();
    direction = next;
    if (!renderer) return;
    const target = next > 0 ? 1 : 0;
    if (replay || Math.abs(progress - target) < 0.0001) progress = 1 - target;
    const time = (reduced.matches ? 120 : duration()) / Number(get("speed").value);
    run = {
      from: progress, to: target, start: performance.now(),
      duration: Math.max(30, Math.abs(target - progress) * time),
      dilate: options().dilation && !reduced.matches
    };
    draw();
    frame = requestAnimationFrame(tick);
  }

  function loadImage(key) {
    if (!imageCache.has(key)) {
      const image = new Image();
      image.src = window.timeMachineTextures?.[key] || "scenes/" + key + ".webp";
      imageCache.set(key, image.decode().then(() => image).catch(error => {
        imageCache.delete(key);
        throw error;
      }));
    }
    return imageCache.get(key);
  }

  function sharedArchive(live, history, geometry) {
    const archive = document.createElement("canvas");
    const width = archive.width = history.naturalWidth;
    const height = archive.height = history.naturalHeight;
    const ctx = archive.getContext("2d");
    ctx.drawImage(history, 0, 0);
    const target = geometry.target;
    const x = target.x * width;
    const y = target.y * height;
    const w = target.w * width;
    const h = target.h * height;
    const fromX = layout === "sidebar" ? (geometry.hidden ? 0 : geometry.bar) * width : 0;
    const fromY = layout === "top" ? (geometry.hidden ? 48 / 790 : geometry.bar) * height : 0;
    ctx.shadowColor = "#15202b66";
    ctx.shadowBlur = w * .04;
    ctx.shadowOffsetY = w * .015;
    ctx.fillStyle = "#fffcf3";
    ctx.beginPath();
    ctx.roundRect(x, y, w, h, Math.min(w, h) * .09);
    ctx.fill();
    ctx.shadowColor = "transparent";
    ctx.clip();
    ctx.drawImage(live, fromX, fromY, width - fromX, height - fromY, x, y, w, h);
    return archive;
  }

  async function changeScene() {
    stop();
    const ticket = ++loadTicket;
    const hidden = get("hidden").checked;
    const name = (hidden ? "hidden-" : "docked-") + layout;
    get("sidebar").setAttribute("aria-pressed", String(layout === "sidebar"));
    get("top").setAttribute("aria-pressed", String(layout === "top"));
    stage.setAttribute("aria-busy", "true");
    const message = get("loading");
    message.hidden = false;
    message.textContent = "Loading browser scene…";
    try {
      const [live, history, ...memories] = await Promise.all([name + "-live", name + "-history", "memory-1", "memory-2"].map(loadImage));
      if (ticket !== loadTicket) return;
      renderer?.dispose();
      renderer = null;
      const old = get("scene");
      const canvas = old.cloneNode(false);
      old.replaceWith(canvas);
      stage.style.aspectRatio = live.naturalWidth + " / " + live.naturalHeight;
      scene = { ...window.timeMachineSceneGeometry[name], layout, hidden, memories, memoryPagesOnly: true };
      scene.sharedHistory = sharedArchive(live, history, scene);
      const selected = new Date(2026, 11, 5, 15, 13).getTime() / 1000;
      scene.liveTime = Math.floor(Date.now() / 1000);
      scene.historyTime = Math.min(selected, scene.liveTime - 60);
      renderer = window.createTimeMachineRenderer(canvas, live, history, scene);
      message.hidden = true;
      draw();
    } catch (error) {
      if (ticket !== loadTicket) return;
      message.textContent = "Couldn’t load this scene. Choose a layout to retry.";
      console.error(error);
    } finally {
      if (ticket === loadTicket) stage.setAttribute("aria-busy", "false");
    }
  }

  items.forEach((item, i) => {
    item.title = treatments[i].name;
    item.addEventListener("click", () => selectPreset(i, true));
  });
  picker.querySelector(".proto-picker-replay").addEventListener("click", () => play(direction, true));
  get("enter").addEventListener("click", () => play(1));
  get("exit").addEventListener("click", () => play(-1));
  for (const id of ["sidebar", "top"]) {
    get(id).addEventListener("click", () => { layout = id; persist(); changeScene(); });
  }
  get("hidden").addEventListener("change", () => { persist(); changeScene(); });
  for (const field of [bar, content]) field.addEventListener("change", () => {
    updateTreatment();
    persist();
    play(direction, true);
  });
  for (const layer of layers) layer.addEventListener("change", () => { persist(); play(direction, true); });
  get("speed").addEventListener("change", () => { persist(); play(direction, true); });
  scrub.addEventListener("input", () => { stop(); progress = Number(scrub.value) / 1000; draw(); });
  document.addEventListener("keydown", event => {
    if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey || event.target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(event.target.tagName)) return;
    const digit = Number(event.key);
    if (Number.isInteger(digit) && digit >= 1 && digit <= treatments.length) selectPreset(digit - 1, true);
    else if (event.key === "ArrowRight") selectPreset((current + 1) % treatments.length, true);
    else if (event.key === "ArrowLeft") selectPreset((current + treatments.length - 1) % treatments.length, true);
    else if (event.key.toLowerCase() === "r") play(direction, true);
    else if (event.code === "Space" && event.target.tagName !== "BUTTON") play(run ? -direction : progress >= 1 ? -1 : 1);
    else return;
    event.preventDefault();
  });
  new ResizeObserver(() => { moveHighlight(); draw(); }).observe(stage);
  reduced.addEventListener("change", draw);
  selectPreset(current, false);
  if (effect(params.get("bar"))) bar.value = params.get("bar");
  if (effect(params.get("page"))) content.value = params.get("page");
  updateTreatment();
  changeScene();
  requestAnimationFrame(() => requestAnimationFrame(() => picker.setAttribute("data-ready", "")));
})();
