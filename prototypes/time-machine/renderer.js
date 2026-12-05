(() => {
  "use strict";

  const effects = ["relay", "extrusion", "wave", "rewind", "dither", "shared", "unspool", "imprint", "lift", "parallax", "lens", "afterimage", "window-lens"];
  const vertexSource = `
    attribute vec2 aPosition;
    varying vec2 vUV;
    void main() {
      vUV = vec2(aPosition.x * .5 + .5, .5 - aPosition.y * .5);
      gl_Position = vec4(aPosition, 0., 1.);
    }
  `;
  const fragmentSource = `
    precision highp float;
    uniform sampler2D uLive;
    uniform sampler2D uHistory;
    uniform sampler2D uMemory0;
    uniform sampler2D uMemory1;
    uniform vec2 uMemory0Size;
    uniform vec2 uMemory1Size;
    uniform bool uMemoryPagesOnly;
    uniform vec4 uTarget;
    uniform vec4 uExtras;
    uniform vec2 uLiveSize;
    uniform vec2 uHistorySize;
    uniform vec2 uSize;
    uniform float uTime;
    uniform float uBar;
    uniform bool uTop;
    uniform bool uHidden;
    uniform int uBarEffect;
    uniform int uContentEffect;
    varying vec2 vUV;

    float ease(float x) {
      return smoothstep(0., 1., x);
    }

    vec2 cropped(vec2 pos, vec4 bounds, vec2 imageSize) {
      vec2 inset = .5 * uSize / imageSize;
      vec2 lower = bounds.xy + inset;
      vec2 upper = max(lower, bounds.zw - inset);
      return clamp(pos, lower, upper) / uSize;
    }

    vec4 liveAt(vec2 pos, vec4 bounds) {
      return texture2D(uLive, cropped(pos, bounds, uLiveSize));
    }

    vec4 historyAt(vec2 pos, vec4 bounds) {
      return texture2D(uHistory, cropped(pos, bounds, uHistorySize));
    }

    float bayer2(vec2 ij) {
      vec2 bit = mod(ij, 2.);
      return 2. * bit.x + 3. * bit.y - 4. * bit.x * bit.y;
    }

    float bayer8(vec2 ij) {
      return (16. * bayer2(ij) + 4. * bayer2(floor(ij / 2.))
            + bayer2(floor(ij / 4.)) + .5) / 64.;
    }

    float insideBox(vec2 pos, vec4 box, float soft) {
      vec2 d = max(box.xy - pos, pos - box.zw);
      return 1. - smoothstep(-soft, soft, max(d.x, d.y));
    }

    vec4 sourceAt(int i, vec2 pos, vec4 bounds, bool rail) {
      if (i == 0) return liveAt(pos, bounds);
      if (i == 3) return historyAt(pos, bounds);
      if (uMemoryPagesOnly && rail) return mix(liveAt(pos, bounds), historyAt(pos, bounds), float(i) / 3.);
      vec2 q = uMemoryPagesOnly ? (pos - bounds.xy) * uSize / (bounds.zw - bounds.xy) : pos;
      vec4 area = uMemoryPagesOnly ? vec4(vec2(0.), uSize) : bounds;
      if (i == 1) return texture2D(uMemory0, cropped(q, area, uMemory0Size));
      return texture2D(uMemory1, cropped(q, area, uMemory1Size));
    }

    vec4 transition(vec2 pos, vec4 bounds, bool rail, int effect, float scale, float raw) {
      vec2 size = max(vec2(1.), bounds.zw - bounds.xy);
      vec2 local = (pos - bounds.xy) / size;
      vec2 center = (bounds.xy + bounds.zw) * .5;
      vec2 normal = uTop ? vec2(0., 1.) : vec2(1., 0.);
      vec2 along = normal.yx;
      float progress = ease(raw);
      float axis = dot(local, normal);
      float span = dot(size, normal);
      float travel = dot(local, along);
      float strength = 4. * progress * (1. - progress);

      if (effect == 0) {
        float pitch = rail ? (uTop ? 102. : 37.) * scale : max(30. * scale, size.y / 7.);
        float track = rail ? dot(pos - bounds.xy, along) : pos.y - bounds.y;
        float length = rail ? dot(size, along) : size.y;
        float order = floor(track / pitch) / max(1., ceil(length / pitch) - 1.);
        float t = ease((raw - .3 * order) / .7);
        vec2 direction = rail ? normal * 23. * scale : vec2(22., 5.) * scale;
        float coverage = rail ? t : ease((t * 1.68 - .68 * local.x) / 1.);
        vec4 outPage = liveAt(pos + direction * t * t, bounds);
        vec4 inPage = historyAt(pos - direction * (1. - t) * (1. - t), bounds);
        return mix(outPage, inPage, coverage);
      }

      if (effect == 1) {
        float retreat = smoothstep(0., .49, raw);
        float advance = smoothstep(.49, 1., raw);
        vec4 result = historyAt(center + (pos - center) / mix(1.05, 1., advance), bounds);
        for (int i = 2; i >= 0; i--) {
          float tier = float(i);
          float spread = retreat * (1. - advance);
          float zoom = 1. - (.18 - .055 * tier) * spread;
          vec2 offset = size * vec2(-.071 + .052 * tier, .035 - .022 * tier) * spread;
          vec2 q = center + (pos - center - offset) / zoom;
          float opacity = 1. - smoothstep(.44 + .12 * tier, .67 + .145 * tier, raw);
          vec4 box = vec4(center + (bounds.xy - center) * zoom + offset,
                          center + (bounds.zw - center) * zoom + offset);
          float shadow = insideBox(pos - vec2(3., 8.) * scale * spread, box, 12. * scale);
          result.rgb *= 1. - .24 * opacity * spread * shadow;
          vec4 plane = sourceAt(i, q, bounds, rail);
          plane.rgb *= 1. - tier * .039 * spread;
          result = mix(result, plane, opacity * insideBox(pos, box, .65));
        }
        return result;
      }

      if (effect == 2) {
        float radius = clamp(span * .18, 16. * scale, 62. * scale);
        float tilt = (travel - .5) * (rail ? 9. : 22.) * scale;
        float front = mix(-2. * radius, span + 2. * radius, progress);
        float distance = axis * span - front + tilt;
        float width = distance / radius;
        float weight = exp(-3. * width * width);
        float bend = weight * width * 13. * scale;
        vec2 q = pos + normal * bend
               + along * (sin(travel * 13. + width * 1.7) * weight * .95 * scale);
        vec2 split = normal * weight * .68 * scale;
        float a = 1. - smoothstep(-radius * .32, radius * .32, distance);
        vec4 col = mix(liveAt(q, bounds), historyAt(q, bounds), a);
        col.r = mix(liveAt(q + split, bounds).r, historyAt(q + split, bounds).r, a);
        col.b = mix(liveAt(q - split, bounds).b, historyAt(q - split, bounds).b, a);
        float rim = exp(-abs(width - .38) * 19.) * .12;
        col.rgb = mix(col.rgb * (1. - weight * .045), vec3(col.a), rim);
        return col;
      }

      if (effect == 3) {
        float reel = ease(raw) * 3.;
        int frame = int(min(2., floor(reel)));
        float t = ease(reel - float(frame));
        vec2 lift = vec2(0., min(size.y * .37, (rail ? 56. : 115.) * scale));
        vec4 outgoing = sourceAt(frame, pos + lift * t * .66, bounds, rail);
        vec4 incoming = sourceAt(frame + 1, pos - lift * (1. - t), bounds, rail);
        vec4 trail = sourceAt(frame, pos + lift * (t + .29), bounds, rail);
        trail.rgb *= vec3(.95, .975, 1.);
        return mix(mix(outgoing, incoming, t), trail, .18 * sin(t * 3.14159));
      }

      if (effect == 5) {
        vec4 dest = rail ? vec4(bounds.xy + .075 * size, bounds.zw - .075 * size) : uTarget * uSize.xyxy;
        vec4 box = mix(bounds, dest, progress);
        vec2 q = bounds.xy + (pos - box.xy) * size / max(vec2(1.), box.zw - box.xy);
        float soft = max(1., 9. * scale * strength);
        float shadow = insideBox(pos - vec2(2., 5.) * scale, box, soft);
        vec4 back = historyAt(pos + normal * 7. * scale * (1. - progress), bounds);
        back.rgb *= 1. - .20 * strength * shadow;
        float alpha = insideBox(pos, box, .65) * (1. - smoothstep(rail ? .1 : .92, 1., progress));
        return mix(back, liveAt(q, bounds), alpha);
      }

      if (effect == 6) {
        float first = .47 * smoothstep(0., .46, raw);
        float second = .53 * smoothstep(.19, .77, raw);
        float front = first + second;
        float x = local.x;
        bool firstPanel = x < first;
        float leaf = firstPanel ? x / max(.0001, first) : (x - first) / max(.0001, second);
        float opening = firstPanel ? first / .47 : second / .53;
        float crease = (1. - opening) * sin(clamp(leaf, 0., 1.) * 3.14159);
        vec2 q = bounds.xy + size * vec2(leaf - .12 * crease, .5 + (local.y - .5) * (1. + .17 * crease));
        vec4 memory = sourceAt(firstPanel ? 1 : 2, q, bounds, rail);
        memory.rgb *= 1. - .24 * crease - .12 * strength * exp(-abs(leaf) * 28.);
        float archive = smoothstep(.56 + .11 * x, .84 + .14 * x, raw);
        vec4 unfolded = mix(memory, historyAt(pos, bounds), archive);
        vec4 present = liveAt(pos - vec2(front * size.x, 0.), bounds);
        float dist = (x - front) * size.x;
        present.rgb *= 1. - .18 * strength * exp(-max(0., dist) / (15. * scale));
        return mix(unfolded, present, smoothstep(-.7, .7, dist));
      }

      if (effect == 7) {
        float fade = smoothstep(.21, .91, raw);
        vec4 print = liveAt(center + (pos - center) / (1. + progress * .029), bounds);
        float grey = dot(print.rgb, vec3(.2126, .7152, .0722));
        print.rgb = mix(print.rgb, vec3(grey), .86 * smoothstep(0., .48, raw));
        vec4 back = historyAt(center + (pos - center) / (1. - .017 * (1. - progress)), bounds);
        return mix(print, back, fade);
      }

      if (effect == 8) {
        vec2 raised = (rail ? -normal * 11. : vec2(-6., -20.)) * scale * progress;
        float zoom = 1. - .055 * sin(progress * 2.6);
        vec4 box = vec4(center + (bounds.xy - center) * zoom + raised,
                        center + (bounds.zw - center) * zoom + raised);
        vec2 q = center + (pos - center - raised) / zoom;
        float alpha = 1. - smoothstep(.13, .96, raw);
        vec4 back = historyAt(pos, bounds);
        float shadow = insideBox(pos - vec2(3., 13.) * scale * progress, box, 16. * scale);
        back.rgb *= 1. - .25 * strength * shadow;
        return mix(back, liveAt(q, bounds), alpha * insideBox(pos, box, .7));
      }

      if (effect == 9) {
        float edge = mix(-2., span + 2., progress);
        float distance = (rail ? axis : 1. - axis) * span - edge;
        vec2 push = normal * (rail ? 1. : -1.);
        vec2 behind = center + (pos - center) * (1. + progress * .018)
                    + push * progress * min(span * .12, 59. * scale);
        vec2 entering = pos + push * (1. - progress) * span;
        vec4 back = liveAt(behind, bounds);
        back.rgb *= 1. - .18 * strength * exp(-max(0., distance) / max(4., 22. * scale));
        return mix(historyAt(entering, bounds), back, smoothstep(-.8, .8, distance));
      }

      if (effect == 10) {
        vec2 route = rail ? along : vec2(1., 0.);
        vec2 crosswise = route.yx;
        float at = dot(local, route);
        float radius = min(min(size.x, size.y) * (rail ? .68 : .40), (rail ? 85. : 143.) * scale);
        float across = dot(size, crosswise);
        float distanceToEnd = dot(size, route);
        vec2 lens = bounds.xy + route * mix(-radius, distanceToEnd + radius, progress)
                  + crosswise * across * (.48 + .105 * sin(6.28318 * progress));
        vec2 radial = pos - lens;
        float r = length(radial) / max(1., radius);
        float cap = max(0., 1. - r * r);
        float bulge = .33 * cap * cap;
        vec2 q = pos - radial * bulge;
        float a = ease((progress * 1.5 - at * .5) + cap * .12 * strength);
        vec2 split = radial * .019 * cap;
        vec4 image = mix(liveAt(q, bounds), historyAt(q, bounds), a);
        image.r = mix(liveAt(q + split, bounds).r, historyAt(q + split, bounds).r, a);
        image.b = mix(liveAt(q - split, bounds).b, historyAt(q - split, bounds).b, a);
        float rim = exp(-abs(r - .985) * radius / 1.25) * .22 * strength;
        image.rgb = mix(image.rgb, vec3(image.a), rim);
        return image;
      }

      if (effect == 11) {
        vec2 drift = vec2(rail ? 14. : 32., rail ? 1.5 : -4.) * scale;
        vec4 core = mix(liveAt(pos + drift * progress * .26, bounds),
                        historyAt(pos - drift * (1. - progress) * .26, bounds), progress);
        vec4 nearEcho = mix(liveAt(pos + drift * .57, bounds),
                            historyAt(pos - drift * .57, bounds), progress);
        vec4 farEcho = mix(liveAt(pos + drift * 1.27, bounds),
                           historyAt(pos - drift * 1.27, bounds), progress);
        nearEcho.rgb *= vec3(.965, 1., 1.);
        farEcho.rgb *= vec3(1., .94, .965);
        return mix(mix(core, nearEcho, .31 * strength), farEcho, .16 * strength);
      }

      float cell = rail ? 1.6 : 2.;
      float rank = bayer8(floor((pos - bounds.xy) / cell));
      float wave = rail ? travel : .76 * local.x + .24 * local.y;
      float coverage = progress * 1.34 - wave * .34;
      return mix(liveAt(pos, bounds), historyAt(pos, bounds),
                 smoothstep(rank - .012, rank + .012, coverage));
    }

    vec4 windowBlend(vec2 pos, float progress) {
      vec4 frame = vec4(vec2(0.), uSize);
      return mix(liveAt(pos, frame), historyAt(pos, frame), progress);
    }

    vec4 windowLens(vec2 pos) {
      float t = ease(uTime);
      float phase = sin(uTime * 3.14159);
      float shortest = min(uSize.x, uSize.y);
      float shoulder = clamp(shortest * .032, 10., 26.);
      float radius = min(shortest * .35, clamp(shortest * .064, 12., 44.));
      vec2 halfSize = uSize * mix(.475, .5, t);
      vec2 v = pos - uSize * .5;
      vec2 q = abs(v) - halfSize + radius;
      vec2 corner = max(q, 0.);
      float arc = length(corner);
      float distance = arc + min(max(q.x, q.y), 0.) - radius;
      vec2 normal = sign(v) * (arc > .001 ? corner / max(arc, .001)
                               : (q.x > q.y ? vec2(1., 0.) : vec2(0., 1.)));
      float z = distance / shoulder;
      float glass = exp(-3.8 * z * z) * phase;
      if (glass < .001) return windowBlend(pos, t);
      float bend = glass * shoulder * .135;
      if (uExtras.y > .5) {
        float lag = dot(abs(normal), uSize * .025) / shoulder;
        for (int i = 1; i <= 3; i++) {
          float tier = float(i);
          float prior = z + lag * .12 * tier;
          bend += .24 * phase * exp(-7. * prior * prior) / tier;
        }
      }
      vec2 warped = pos - normal * bend;
      vec4 col = windowBlend(warped, t);
      if (uExtras.x > .5 || uExtras.z > .5) {
        vec2 fringe = normal * glass * (uExtras.x > .5 ? 1.65 : .88);
        vec4 outer = windowBlend(warped + fringe, t);
        vec4 inner = windowBlend(warped - fringe, t);
        if (uExtras.x > .5) col.rb = vec2(outer.r, inner.b);
        if (uExtras.z > .5) col = mix(col, (outer + inner) * .5, .34 * glass);
      }
      float light = .52 + .48 * dot(normal, vec2(-.64, -.77));
      float glint = exp(-abs(distance + .12 * shoulder) / 1.7) * .055 * phase * light;
      col.rgb = mix(col.rgb * (1. - .015 * glass), vec3(col.a), glint);
      return col;
    }

    void main() {
      vec2 pos = vUV * uSize;
      if (uBarEffect == 12 || uContentEffect == 12) {
        gl_FragColor = windowLens(pos);
        return;
      }
      float scale = clamp(min(uSize.x / 1170., uSize.y / 739.), .38, 1.8);
      vec2 boundary = uTop ? vec2(uSize.x, uSize.y * uBar) : vec2(uSize.x * uBar, uSize.y);
      vec4 rail = vec4(0., 0., boundary);
      vec4 page = vec4(uTop ? vec2(0., boundary.y) : vec2(boundary.x, 0.), uSize);
      bool inRail = uTop ? pos.y < boundary.y : pos.x < boundary.x;
      if (inRail && uHidden) {
        float inset = 6. * scale;
        rail.xy += inset;
        rail.zw -= inset;
        float radius = 9. * scale;
        vec2 q = abs(pos - (rail.xy + rail.zw) * .5) - (rail.zw - rail.xy) * .5 + radius;
        float distance = length(max(q, 0.)) + min(max(q.x, q.y), 0.) - radius;
        if (distance > 0.) {
          gl_FragColor = mix(texture2D(uLive, vUV), texture2D(uHistory, vUV), ease(uTime));
          return;
        }
      }
      float edge = min(min(pos.x, pos.y), min(uSize.x - pos.x, uSize.y - pos.y));
      if (uExtras.w > .5 && (inRail || edge < 7. * scale)) {
        gl_FragColor = mix(texture2D(uLive, vUV), texture2D(uHistory, vUV), ease(uTime));
        return;
      }
      vec4 area = inRail ? rail : page;
      int kind = inRail ? uBarEffect : uContentEffect;
      float phase = sin(uTime * 3.14159);
      vec4 color = transition(pos, area, inRail, kind, scale, uTime);
      if (uExtras.y > .5) {
        vec2 direction = uTop ? vec2(0., 1.) : vec2(1., 0.);
        if (kind == 1 || kind == 5 || kind == 7 || kind == 8) {
          direction = vec2(-.81, -.58);
        } else if (kind == 3) {
          direction = vec2(0., -1.);
        } else if (kind == 6 || kind == 11) {
          direction = vec2(1., 0.);
        } else if (kind == 9 && !inRail) {
          direction *= -1.;
        }
        for (int i = 3; i >= 1; i--) {
          float step = float(i);
          vec2 q = clamp(pos + direction * (step * 3.2 * scale * phase), area.xy, area.zw);
          vec4 echo = transition(q, area, inRail, kind, scale, max(0., uTime - .047 * step));
          color = mix(color, echo, .16 * phase / (step * step * .55 + .45));
        }
      }
      if (uExtras.x + uExtras.z > .5) {
        vec2 offset = vec2(uExtras.x > .5 ? 1.85 : 1.2, uExtras.z * 1.45) * scale * phase;
        vec4 a = transition(clamp(pos - offset, area.xy, area.zw), area, inRail, kind, scale, uTime);
        vec4 b = transition(clamp(pos + offset, area.xy, area.zw), area, inRail, kind, scale, uTime);
        if (uExtras.x > .5) color.rb = vec2(a.r, b.b);
        if (uExtras.z > .5) color = mix(color, (a + b) * .5, .54 * phase);
      }
      gl_FragColor = color;
    }
  `;

  function shader(gl, type, source) {
    const compiled = gl.createShader(type);
    gl.shaderSource(compiled, source);
    gl.compileShader(compiled);
    if (!gl.getShaderParameter(compiled, gl.COMPILE_STATUS)) {
      const message = gl.getShaderInfoLog(compiled);
      gl.deleteShader(compiled);
      throw new Error(message);
    }
    return compiled;
  }

  function imageSize(image) {
    return [image.naturalWidth || image.videoWidth || image.width,
            image.naturalHeight || image.videoHeight || image.height];
  }

  function upload(gl, image, unit) {
    const texture = gl.createTexture();
    gl.activeTexture(gl.TEXTURE0 + unit);
    gl.bindTexture(gl.TEXTURE_2D, texture);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, image);
    return texture;
  }

  function webgl(live, history, scene) {
    const surface = document.createElement("canvas");
    const gl = surface.getContext("webgl", {
      alpha: true, premultipliedAlpha: true, antialias: false, depth: false, stencil: false,
    });
    if (!gl) return null;
    const lose = gl.getExtension("WEBGL_lose_context");
    try {
      const program = gl.createProgram();
      const vert = shader(gl, gl.VERTEX_SHADER, vertexSource);
      const frag = shader(gl, gl.FRAGMENT_SHADER, fragmentSource);
      gl.attachShader(program, vert);
      gl.attachShader(program, frag);
      gl.linkProgram(program);
      gl.deleteShader(vert);
      gl.deleteShader(frag);
      if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
        throw new Error(gl.getProgramInfoLog(program));
      }
      gl.useProgram(program);
      const buffer = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1,-1, 3,-1, -1,3]), gl.STATIC_DRAW);
      const position = gl.getAttribLocation(program, "aPosition");
      gl.enableVertexAttribArray(position);
      gl.vertexAttribPointer(position, 2, gl.FLOAT, false, 0, 0);
      gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
      const [memory0, memory1] = scene.memories;
      const textures = [live, history, memory0, memory1].map((image, unit) => upload(gl, image, unit));
      if (scene.sharedHistory) textures.push(upload(gl, scene.sharedHistory, 4));
      let sharedArchive = false;
      if (gl.getError() !== gl.NO_ERROR) throw new Error("Image upload failed");
      const uniform = name => gl.getUniformLocation(program, name);
      gl.uniform1i(uniform("uLive"), 0);
      gl.uniform1i(uniform("uHistory"), 1);
      gl.uniform1i(uniform("uMemory0"), 2);
      gl.uniform1i(uniform("uMemory1"), 3);
      gl.uniform2f(uniform("uMemory0Size"), ...imageSize(memory0));
      gl.uniform2f(uniform("uMemory1Size"), ...imageSize(memory1));
      gl.uniform1i(uniform("uMemoryPagesOnly"), scene.memoryPagesOnly);
      gl.uniform4f(uniform("uTarget"), ...scene.target);
      gl.uniform2f(uniform("uLiveSize"), ...imageSize(live));
      gl.uniform2f(uniform("uHistorySize"), ...imageSize(history));
      gl.uniform1f(uniform("uBar"), scene.bar);
      gl.uniform1i(uniform("uTop"), scene.top);
      gl.uniform1i(uniform("uHidden"), scene.hidden);
      const extras = uniform("uExtras");
      const size = uniform("uSize");
      const time = uniform("uTime");
      const barEffect = uniform("uBarEffect");
      const contentEffect = uniform("uContentEffect");
      return {
        surface,
        paint(width, height, cssWidth, cssHeight, value, bar, page, choices) {
          if (gl.isContextLost()) return false;
          if (surface.width !== width) surface.width = width;
          if (surface.height !== height) surface.height = height;
          gl.viewport(0, 0, gl.drawingBufferWidth, gl.drawingBufferHeight);
          const useShared = page === 5 && textures.length === 5;
          if (useShared !== sharedArchive) {
            gl.activeTexture(gl.TEXTURE1);
            gl.bindTexture(gl.TEXTURE_2D, textures[useShared ? 4 : 1]);
            sharedArchive = useShared;
          }
          gl.uniform2f(size, cssWidth, cssHeight);
          gl.uniform1f(time, value);
          gl.uniform4f(extras, +!!choices.chromatic, +!!choices.trails, +!!choices.focus, +!!choices.stationary);
          gl.uniform1i(barEffect, bar);
          gl.uniform1i(contentEffect, page);
          gl.drawArrays(gl.TRIANGLES, 0, 3);
          return true;
        },
        dispose() {
          textures.forEach(texture => gl.deleteTexture(texture));
          gl.deleteBuffer(buffer);
          gl.deleteProgram(program);
          lose?.loseContext();
        },
      };
    } catch {
      lose?.loseContext();
      return null;
    }
  }

  const clamp = (value, low = 0, high = 1) => Math.max(low, Math.min(high, value));
  const mix = (a, b, t) => a + (b - a) * t;
  function ease(value) {
    const t = clamp(value);
    return t * t * (3 - 2 * t);
  }

  function canvasWindowLens(live, archive) {
    const planes = [];
    function plane(index, width, height) {
      const surface = planes[index] || (planes[index] = document.createElement("canvas"));
      if (surface.width !== width) surface.width = width;
      if (surface.height !== height) surface.height = height;
      return surface.getContext("2d");
    }

    function contour(path, x, y, w, h, radius) {
      if (path.roundRect) path.roundRect(x, y, w, h, radius);
      else {
        const r = Math.min(radius, w / 2, h / 2);
        path.moveTo(x + r, y);
        path.arcTo(x + w, y, x + w, y + h, r);
        path.arcTo(x + w, y + h, x, y + h, r);
        path.arcTo(x, y + h, x, y, r);
        path.arcTo(x, y, x + w, y, r);
        path.closePath();
      }
    }

    return (ctx, width, height, p, extras) => {
      const t = ease(p), phase = Math.sin(p * Math.PI);
      const bw = ctx.canvas.width, bh = ctx.canvas.height;
      const picture = plane(0, bw, bh);
      picture.clearRect(0, 0, bw, bh);
      picture.drawImage(live, 0, 0, bw, bh);
      picture.globalAlpha = t;
      picture.drawImage(archive, 0, 0, bw, bh);
      picture.globalAlpha = 1;
      ctx.drawImage(picture.canvas, 0, 0, width, height);

      const inks = ["#00ff00", "#ff0000", "#0000ff"];
      if (extras.chromatic) {
        for (let i = 0; i < 3; i++) {
          const component = plane(i + 1, bw, bh);
          component.globalCompositeOperation = "copy";
          component.drawImage(picture.canvas, 0, 0);
          component.globalCompositeOperation = "multiply";
          component.fillStyle = inks[i];
          component.fillRect(0, 0, bw, bh);
          component.globalCompositeOperation = "destination-in";
          component.drawImage(picture.canvas, 0, 0);
        }
      }
      const shortest = Math.min(width, height);
      const shoulder = clamp(shortest * .032, 10, 26);
      const radius = Math.min(shortest * .35, clamp(shortest * .064, 12, 44));
      const ix = width * .025 * (1 - t), iy = height * .025 * (1 - t);
      const xs = [0, ix + radius, width - ix - radius, width];
      const ys = [0, iy + radius, height - iy - radius, height];
      function ringEdge(path, d) {
        const w = width - 2 * ix + 2 * d, h = height - 2 * iy + 2 * d;
        if (w > 0 && h > 0) contour(path, ix - d, iy - d, w, h, Math.max(0, radius + d));
      }
      const bands = 14;
      for (let band = 0; band < bands; band++) {
        const inner = shoulder * (2.6 * band / bands - 1.3);
        const outer = inner + shoulder * 2.6 / bands;
        const d = (inner + outer) / 2;
        const z = d / shoulder;
        const glass = Math.exp(-3.8 * z * z) * phase;
        if (glass < .001) continue;
        const shape = new Path2D();
        ringEdge(shape, outer);
        ringEdge(shape, inner);
        ctx.save();
        ctx.clip(shape, "evenodd");
        for (let row = 0; row < 3; row++) {
          for (let col = 0; col < 3; col++) {
            if (row === 1 && col === 1) continue;
            const length = Math.hypot(col - 1, row - 1);
            const nx = (col - 1) / length, ny = (row - 1) / length;
            let bend = glass * shoulder * .135;
            if (extras.trails) {
              const lag = (Math.abs(nx) * width + Math.abs(ny) * height) * .025 / shoulder;
              for (let i = 1; i <= 3; i++) bend += .24 * phase * Math.exp(-7 * (z + lag * .12 * i) ** 2) / i;
            }
            ctx.save();
            ctx.beginPath();
            ctx.rect(xs[col], ys[row], xs[col + 1] - xs[col], ys[row + 1] - ys[row]);
            ctx.clip();
            if (extras.chromatic) {
              const split = 1.65 * glass;
              for (let i = 0; i < 3; i++) {
                const offset = bend + [0, -split, split][i];
                ctx.globalCompositeOperation = i ? "lighter" : "source-over";
                ctx.drawImage(planes[i + 1], nx * offset, ny * offset, width, height);
              }
              ctx.globalCompositeOperation = "source-over";
            } else {
              ctx.drawImage(picture.canvas, nx * bend, ny * bend, width, height);
            }
            if (extras.focus) {
              ctx.globalAlpha = .19 * glass;
              ctx.drawImage(picture.canvas, nx * (bend + .88), ny * (bend + .88), width, height);
              ctx.globalAlpha = 1;
            }
            ctx.fillStyle = `rgba(0,0,0,${.015 * glass})`;
            ctx.fillRect(xs[col], ys[row], xs[col + 1] - xs[col], ys[row + 1] - ys[row]);
            const light = .52 + .48 * (-.64 * nx - .77 * ny);
            const glint = Math.exp(-Math.abs(d + .12 * shoulder) / 1.7) * .055 * phase * light;
            ctx.fillStyle = `rgba(255,255,255,${glint})`;
            ctx.fillRect(xs[col], ys[row], xs[col + 1] - xs[col], ys[row + 1] - ys[row]);
            ctx.restore();
          }
        }
        ctx.restore();
      }
    };
  }

  function canvasFallback(live, history, scene) {
    const windowLens = canvasWindowLens(live, history);
    const mask = document.createElement("canvas");
    const tile = document.createElement("canvas");
    tile.width = tile.height = 16;
    const tileContext = tile.getContext("2d");
    const layer = mask.getContext("2d");
    const channel = document.createElement("canvas");
    const tinted = channel.getContext("2d");
    const echoes = [];
    let previousRank = -1;

    function orderedMask(rank) {
      if (rank === previousRank) return;
      previousRank = rank;
      tileContext.clearRect(0, 0, 16, 16);
      const bayer = (x, y) => 2 * (x & 1) + 3 * (y & 1) - 4 * (x & y & 1);
      for (let y = 0; y < 8; y++) {
        for (let x = 0; x < 8; x++) {
          const order = 16 * bayer(x, y) + 4 * bayer(x >> 1, y >> 1) + bayer(x >> 2, y >> 2);
          if (order < rank) tileContext.fillRect(2 * x, 2 * y, 2, 2);
        }
      }
    }

    return function paint(ctx, width, height, t, bar, content, extras) {
      if (bar === 12 || content === 12) {
        windowLens(ctx, width, height, t, extras);
        return;
      }
      const progress = ease(t);
      const pulse = Math.sin(Math.PI * t);
      const scale = clamp(Math.min(width / 1170, height / 739), .38, 1.8);
      const full = live;
      const archive = content === 5 && scene.sharedHistory ? scene.sharedHistory : history;
      const [barWidth, barHeight] = scene.top ? [width, height * scene.bar] : [width * scene.bar, height];
      if (extras.trails) {
        for (let i = 0; i < 3; i++) {
          const surface = echoes[i] || (echoes[i] = document.createElement("canvas"));
          if (surface.width !== Math.ceil(width)) surface.width = Math.ceil(width);
          if (surface.height !== Math.ceil(height)) surface.height = Math.ceil(height);
          const frame = surface.getContext("2d");
          frame.setTransform(surface.width / width, 0, 0, surface.height / height, 0, 0);
          frame.clearRect(0, 0, width, height);
          paint(frame, width, height, Math.max(0, t - .047 * (i + 1)), bar, content, {stationary: extras.stationary});
        }
      }
      ctx.drawImage(full, 0, 0, width, height);
      ctx.globalAlpha = progress;
      ctx.drawImage(archive, 0, 0, width, height);
      ctx.globalAlpha = 1;

      function area(x, y, w, h, rail, kind) {
        if (rail && extras.stationary) return;
        ctx.save();
        if (extras.stationary) {
          const edge = 7 * scale;
          ctx.beginPath();
          ctx.rect(edge, edge, width - 2 * edge, height - 2 * edge);
          ctx.clip();
        }
        if (rail && scene.hidden) {
          const inset = 6 * scale;
          x += inset;
          y += inset;
          w -= 2 * inset;
          h -= 2 * inset;
        }
        if (w <= 0 || h <= 0) {
          ctx.restore();
          return;
        }
        ctx.beginPath();
        if (rail && scene.hidden && ctx.roundRect) ctx.roundRect(x, y, w, h, 9 * scale);
        else ctx.rect(x, y, w, h);
        ctx.clip();
        const sources = [full, ...scene.memories, archive];

        function face(image, dx = x, dy = y, dw = w, dh = h, alpha = 1, pageOnly = false) {
          if (alpha <= 0 || dw <= 0 || dh <= 0) return;
          const [iw, ih] = imageSize(image);
          ctx.globalAlpha = clamp(alpha);
          if (pageOnly) ctx.drawImage(image, dx, dy, dw, dh);
          else ctx.drawImage(image, x / width * iw, y / height * ih, w / width * iw,
                             h / height * ih, dx, dy, dw, dh);
          ctx.globalAlpha = 1;
        }

        function memory(i, dx, dy, dw, dh, alpha) {
          const auxiliary = i === 1 || i === 2;
          const pageOnly = auxiliary && scene.memoryPagesOnly;
          const image = pageOnly && rail ? (i === 1 ? full : archive) : sources[i];
          face(image, dx, dy, dw, dh, alpha, pageOnly && !rail);
        }

        function clip(left, top, clipWidth, clipHeight, draw) {
          ctx.save();
          ctx.beginPath();
          ctx.rect(left, top, clipWidth, clipHeight);
          ctx.clip();
          draw();
          ctx.restore();
        }

        face(full);
        if (extras.focus && "filter" in ctx) ctx.filter = `blur(${1.35 * pulse * scale}px)`;

        if (kind === 0) {
          const horizontal = rail && scene.top;
          const length = horizontal ? w : h;
          const pitch = rail ? (horizontal ? 102 : 37) * scale : h / 7;
          const count = Math.max(1, Math.ceil(length / pitch));
          for (let i = 0; i < count; i++) {
            const z = ease((t - .3 * i / Math.max(1, count - 1)) / .7);
            clip(x + (horizontal ? i * pitch : 0), y + (horizontal ? 0 : i * pitch),
                 horizontal ? pitch : w, horizontal ? h : pitch, () => {
              const shift = 21 * scale * (1 - z) ** 2;
              face(archive, x + (horizontal ? 0 : shift), y + (horizontal ? shift : 0), w, h, z);
            });
          }
        } else if (kind === 1) {
          const retreat = ease(t / .49);
          const advance = ease((t - .49) / .51);
          const spread = retreat * (1 - advance);
          const bgScale = mix(1.05, 1, advance);
          face(archive, x + w * (1 - bgScale) / 2, y + h * (1 - bgScale) / 2, w * bgScale, h * bgScale);
          for (let i = 2; i >= 0; i--) {
            const zoom = 1 - (.18 - .055 * i) * spread;
            const px = x + w * ((1 - zoom) / 2 + (-.071 + .052 * i) * spread);
            const py = y + h * ((1 - zoom) / 2 + (.035 - .022 * i) * spread);
            const opacity = 1 - ease((t - .44 - .12 * i) / (.23 + .025 * i));
            ctx.shadowColor = `rgba(0,0,0,${.27 * spread})`;
            ctx.shadowBlur = 12 * scale * spread;
            ctx.shadowOffsetY = 6 * scale * spread;
            memory(i, px, py, w * zoom, h * zoom, opacity);
          }
          ctx.shadowColor = "transparent";
        } else if (kind === 6) {
          const first = w * .47 * ease(t / .46);
          const second = w * .53 * ease((t - .19) / .58);
          const front = first + second;
          for (const [i, left, leafWidth, maxWidth] of [[1, x, first, w * .47], [2, x + first, second, w * .53]]) {
            if (leafWidth <= 0) continue;
            clip(left, y, leafWidth, h, () => {
              const folded = 1 - leafWidth / maxWidth;
              const zoom = 1 + .105 * folded;
              memory(i, left, y + h * (1 - zoom) / 2, leafWidth, h * zoom, 1);
              const shade = ctx.createLinearGradient(left, 0, left + leafWidth, 0);
              shade.addColorStop(0, `rgba(0,0,0,${.12 * pulse})`);
              shade.addColorStop(.42, `rgba(0,0,0,${.22 * folded})`);
              shade.addColorStop(1, "transparent");
              ctx.fillStyle = shade;
              ctx.fillRect(left, y, leafWidth, h);
              const center = (left + leafWidth / 2 - x) / w;
              face(archive, x, y, w, h, ease((t - .56 - .11 * center) / (.28 + .03 * center)));
            });
          }
          ctx.shadowColor = `rgba(0,0,0,${.22 * pulse})`;
          ctx.shadowBlur = 12 * scale;
          ctx.shadowOffsetX = -3 * scale;
          face(full, x + front, y);
          ctx.shadowColor = "transparent";
        } else if (kind === 2) {
          const vertical = scene.top;
          const span = vertical ? h : w;
          const edge = span * progress;
          clip(x, y, vertical ? w : edge, vertical ? edge : h, () => face(archive));
          const lens = Math.min(span * .23, 64 * scale);
          for (let i = 0; i < 12; i++) {
            const start = edge + (i / 12 - .5) * lens;
            const d = (i + .5) / 12;
            const shift = Math.sin(2 * Math.PI * d) * 3.5 * scale * pulse;
            clip(x + (vertical ? 0 : start), y + (vertical ? start : 0),
                 vertical ? w : lens / 12, vertical ? lens / 12 : h, () => {
              face(full, x + (vertical ? 0 : shift), y + (vertical ? shift : 0));
              face(archive, x + (vertical ? 0 : shift), y + (vertical ? shift : 0), w, h, 1 - ease(d));
            });
          }
        } else if (kind === 3) {
          const reel = progress * 3;
          const i = Math.min(2, Math.floor(reel));
          const z = ease(reel - i);
          const travel = Math.min(.37 * h, (rail ? 56 : 115) * scale);
          memory(i, x, y - z * travel * .66, w, h, 1);
          memory(i + 1, x, y + (1 - z) * travel, w, h, z);
          memory(i, x, y - (z + .29) * travel, w, h, .16 * Math.sin(Math.PI * z));
        } else if (kind === 4) {
          const mw = Math.max(1, Math.ceil(w));
          const mh = Math.max(1, Math.ceil(h));
          if (mask.width !== mw) mask.width = mw;
          if (mask.height !== mh) mask.height = mh;
          const [iw, ih] = imageSize(archive);
          layer.clearRect(0, 0, mw, mh);
          layer.drawImage(archive, x / width * iw, y / height * ih, w / width * iw, h / height * ih, 0, 0, mw, mh);
          orderedMask(Math.round(64 * progress));
          layer.globalCompositeOperation = "destination-in";
          layer.fillStyle = layer.createPattern(tile, "repeat");
          layer.fillRect(0, 0, mw, mh);
          layer.globalCompositeOperation = "source-over";
          ctx.drawImage(mask, x, y, w, h);
        } else if (kind === 5) {
          const [left, top, right, bottom] = scene.target;
          const dest = rail ? [x + w * .075, y + h * .075, w * .85, h * .85]
                            : [left * width, top * height, (right - left) * width, (bottom - top) * height];
          face(archive);
          ctx.shadowColor = `rgba(0, 0, 0, ${.25 * pulse})`;
          ctx.shadowBlur = 9 * scale;
          ctx.shadowOffsetY = 4 * scale;
          face(full, mix(x, dest[0], progress), mix(y, dest[1], progress),
               mix(w, dest[2], progress), mix(h, dest[3], progress),
               1 - ease((progress - (rail ? .1 : .92)) / (rail ? .9 : .08)));
          ctx.shadowColor = "transparent";
        } else if (kind === 7) {
          const zoom = 1 + .029 * progress;
          if ("filter" in ctx) ctx.filter = `grayscale(${.86 * ease(t / .48)})`;
          face(full, x - w * (zoom - 1) / 2, y - h * (zoom - 1) / 2, w * zoom, h * zoom);
          ctx.filter = "none";
          face(archive, x, y, w, h, ease((t - .21) / .7));
        } else if (kind === 9) {
          const length = scene.top ? h : w;
          const sign = rail ? 1 : -1;
          const dx = scene.top ? 0 : sign;
          const dy = scene.top ? sign : 0;
          face(full, x - dx * .10 * length * progress, y - dy * .10 * length * progress);
          ctx.shadowColor = `rgba(0,0,0,${.21 * pulse})`;
          ctx.shadowBlur = 18 * scale;
          const shift = (1 - progress) * length;
          face(archive, x - dx * shift, y - dy * shift);
          ctx.shadowColor = "transparent";
        } else if (kind === 10) {
          const vertical = rail && !scene.top;
          const radius = Math.min(Math.min(w, h) * (rail ? .68 : .4), (rail ? 85 : 143) * scale);
          const along = mix(-radius, (vertical ? h : w) + radius, progress);
          const crossing = .48 + .105 * Math.sin(2 * Math.PI * progress);
          const lx = x + (vertical ? w * crossing : along);
          const ly = y + (vertical ? along : h * crossing);
          face(archive, x, y, w, h, progress);
          for (let i = 0; i < 9; i++) {
            ctx.save();
            ctx.beginPath();
            ctx.arc(lx, ly, radius * (1 - i / 9), 0, 2 * Math.PI);
            ctx.clip();
            const zoom = 1 + .30 * (1 - (1 - (i + .5) / 9) ** 2) ** 2;
            face(full, lx + (x - lx) * zoom, ly + (y - ly) * zoom, w * zoom, h * zoom);
            face(archive, lx + (x - lx) * zoom, ly + (y - ly) * zoom, w * zoom, h * zoom, progress);
            ctx.restore();
          }
          ctx.beginPath();
          ctx.arc(lx, ly, radius, 0, 2 * Math.PI);
          ctx.strokeStyle = `rgba(255,255,255,${.22 * pulse})`;
          ctx.stroke();
        } else if (kind === 11) {
          const drift = (rail ? 14 : 32) * scale;
          face(archive, x, y, w, h, progress);
          face(full, x - drift * .57, y, w, h, .31 * pulse * (1 - progress));
          face(archive, x + drift * .57, y, w, h, .31 * pulse * progress);
          face(full, x - drift * 1.27, y, w, h, .16 * pulse * (1 - progress));
          face(archive, x + drift * 1.27, y, w, h, .16 * pulse * progress);
        } else {
          face(archive);
          const zoom = 1 - .055 * Math.sin(progress * 2.6);
          ctx.shadowColor = `rgba(0,0,0,${.28 * pulse})`;
          ctx.shadowBlur = 14 * scale;
          ctx.shadowOffsetY = 9 * scale;
          face(full, x + w * (1 - zoom) / 2 - 6 * scale * progress,
               y + h * (1 - zoom) / 2 - 19 * scale * progress, w * zoom, h * zoom, 1 - ease((t - .13) / .83));
          ctx.shadowColor = "transparent";
        }
        if (extras.trails) {
          let dx = scene.top ? 0 : 1, dy = scene.top ? 1 : 0;
          if ([1, 5, 7, 8].includes(kind)) [dx, dy] = [-.81, -.58];
          else if (kind === 3) [dx, dy] = [0, -1];
          else if (kind === 6 || kind === 11) [dx, dy] = [1, 0];
          else if (kind === 9 && !rail) { dx *= -1; dy *= -1; }
          for (let i = 3; i >= 1; i--) {
            const drift = i * 3.2 * scale * pulse;
            face(echoes[i - 1], x - dx * drift, y - dy * drift, w, h, .16 * pulse / (.55 * i * i + .45));
          }
        }
        if (extras.chromatic) {
          const mw = Math.max(1, Math.ceil(w)), mh = Math.max(1, Math.ceil(h));
          if (mask.width !== mw) mask.width = mw;
          if (mask.height !== mh) mask.height = mh;
          if (channel.width !== mw) channel.width = mw;
          if (channel.height !== mh) channel.height = mh;
          const rx = ctx.canvas.width / width, ry = ctx.canvas.height / height;
          layer.globalCompositeOperation = "copy";
          layer.drawImage(ctx.canvas, x * rx, y * ry, w * rx, h * ry, 0, 0, mw, mh);
          layer.globalCompositeOperation = "source-over";
          ctx.filter = "none";
          const shift = Math.min(2.1 * scale * pulse, w / 4);
          for (const [ink, offset] of [["#00ff00", 0], ["#ff0000", -shift], ["#0000ff", shift]]) {
            tinted.globalCompositeOperation = "copy";
            tinted.drawImage(mask, 0, 0);
            tinted.globalCompositeOperation = "multiply";
            tinted.fillStyle = ink;
            tinted.fillRect(0, 0, mw, mh);
            ctx.globalCompositeOperation = offset ? "lighter" : "source-over";
            ctx.drawImage(channel, x - shift + offset, y, w + 2 * shift, h);
          }
        }
        ctx.restore();
      }

      area(0, 0, barWidth, barHeight, true, bar);
      area(scene.top ? 0 : barWidth, scene.top ? barHeight : 0,
           scene.top ? width : width - barWidth, scene.top ? height - barHeight : height, false, content);
    };
  }

  window.createTimeMachineRenderer = function createTimeMachineRenderer(canvas, liveImage, historyImage, scene = {}) {
    const top = scene.layout === "top";
    const target = scene.target || { x: top ? .20 : .35, y: .40, w: .18, h: .115 };
    const left = clamp(target.x);
    const upper = clamp(target.y);
    const geometry = {
      top,
      hidden: Boolean(scene.hidden),
      bar: clamp(scene.bar ?? (top ? .12 : .19), .01, .95),
      target: [left, upper, clamp(left + target.w, left + .0001, 1), clamp(upper + target.h, upper + .0001, 1)],
      memories: [scene.memories?.[0] || liveImage, scene.memories?.[1] || historyImage],
      memoryPagesOnly: Boolean(scene.memoryPagesOnly),
      sharedHistory: scene.sharedHistory || null,
    };
    const ctx = canvas.getContext("2d");
    let gpu = null;
    if (ctx) {
      try { gpu = webgl(liveImage, historyImage, geometry); } catch {}
    }
    const fallback = ctx ? canvasFallback(liveImage, historyImage, geometry) : null;
    let disposed = false;
    return {
      get backend() { return gpu ? "webgl" : "canvas2d"; },
      draw(progress = 0, barEffect = "window-lens", contentEffect = "window-lens", reducedMotion = false, extras = {}) {
        if (disposed || !ctx || !canvas.width || !canvas.height) return;
        const p = Number.isFinite(progress) ? clamp(progress) : 0;
        const width = canvas.width;
        const height = canvas.height;
        const cw = canvas.clientWidth || width;
        const ch = canvas.clientHeight || height;
        const whole = barEffect === "window-lens" || contentEffect === "window-lens";
        const bar = whole ? 12 : Math.max(0, effects.indexOf(barEffect));
        const page = whole ? 12 : Math.max(0, effects.indexOf(contentEffect));
        const archive = page === 5 && geometry.sharedHistory ? geometry.sharedHistory : historyImage;
        ctx.save();
        ctx.setTransform(1, 0, 0, 1, 0, 0);
        ctx.clearRect(0, 0, width, height);
        if (p === 0 || p === 1) {
          ctx.drawImage(p === 0 ? liveImage : archive, 0, 0, width, height);
        } else if (reducedMotion) {
          ctx.drawImage(liveImage, 0, 0, width, height);
          ctx.globalAlpha = ease(p);
          ctx.drawImage(archive, 0, 0, width, height);
        } else if (gpu && gpu.paint(width, height, cw, ch, p, bar, page, extras)) {
          ctx.drawImage(gpu.surface, 0, 0, width, height);
        } else {
          if (gpu) { gpu.dispose(); gpu = null; }
          ctx.scale(width / cw, height / ch);
          fallback(ctx, cw, ch, p, bar, page, extras);
        }
        ctx.restore();
      },
      dispose() {
        disposed = true;
        if (gpu) gpu.dispose();
        gpu = null;
      },
    };
  };
})();
